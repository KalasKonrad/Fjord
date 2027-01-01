// ── fjord-player · mpv.rs ────────────────────────────────────────────────────
//   PlayerConfig    hwdec, sync, tscale, audio device, cache, HDR passthrough, subtitle appearance
//                   (sub_scale/sub_pos always applied; ass override/colour/background only when
//                   non-default), ytdl / ytdl_format (trailers only), dither_off (test aid),
//                   audio_stream (a music server's stream: sound only, always cached, next one
//                   prefetched) …
//   PollResult      Running | Finished | TrackChanged (gapless, same instance) | Failed(code)
//   redact_api_key  ApiKey=/api_key= values (any case, every one) → REDACTED, for every logged
//                   URL and forwarded mpv log line
//   StatsData       mpv values for the stats overlay; video_* = the decoded source (video-params),
//                   video_out_primaries/gamma/sig_peak = what goes to the display
//                   (video-target-params — after tone-mapping), video_out_pix_fmt/w/h = after
//                   the --vf chain (video-out-params), drawn_w/h = the size the video is drawn at
//                   (osd-dimensions minus the black bars — what the upscaler scales to); filled by
//                   apply from reported properties (unit-tested), per-file values cleared by
//                   clear_file
//   SourceHdrMetadata  per-file HDR10 metadata for hdr.rs (Option<f64> luma/CLL/FALL —
//                   None = unavailable, not 0)
//   OBSERVED        every property mpv reports to us (observe_property) instead of being asked —
//                   a get_property waits for mpv's core (300–400 ms at a song change) and
//                   fjord-app calls the player from its render thread; lists come as JSON
//                   (libmpv2's node iteration frees mpv-owned memory — unused)
//   STATS_OBSERVED  the stats overlay's extra properties, observed only while it's open
//   Observed        playback state: position, duration, pause, buffering, cache seconds,
//                   passthrough, the start-up snapshot's core-idle/seeking/avsync, frame counts,
//                   vsync-ratio (only while mpv's display sync is active), volume;
//                   buffer_end_fraction, received() (read to its end: time for the next file)
//   VideoInfo       decoder, size, frame rates, pixel format, gamma/primaries + HDR10 values;
//                   hdr_metadata(), dimensions() (fps 0.0 = unknown)
//   parse_track_list / parse_chapter_list  mpv's JSON lists (unit-tested); TrackInfo carries
//                   codec-profile, default, visual-impaired and the audio channels for the labels
//   Player          libmpv2 wrapper:
//                   new(config) builds the core only (+ observes OBSERVED); load(url) issues the
//                     loadfile once a render context is attached (vo=libmpv's init without one
//                     fails for good); addresses reach mpv only through command() (a list of
//                     arguments — never as text in mpv's command language)
//                   reported state (Reported, updated by poll — never waits): observed(),
//                     video_info() (only once the format arrived after this file's VideoReconfig
//                     — mpv sends it right after the event; VIDEO_INFO_GRACE), tracks(),
//                     chapters(), stream_title() (audio_stream only); startup_snapshot, log_decoder_info and get_volume read it too
//                   direct (one-off, may wait): is_paused, get_drop_counts (teardown),
//                     get_position / get_duration (right after Fjord's own command)
//                   stats() / watch_stats(on): the stats overlay's StatsData from reported values
//                     (STATS_OBSERVED observed only while it's open, under STATS_WATCH_ID)
//                   file_loaded_at, has_seen_video_reconfig (diagnostic), apply_hdr_output
//                   PlayerConfig.scale / fsr_shaders: Settings' Upscaler — `scale` at start; FSR 1
//                     (apply_fsr) once the video's gamma is known (the PQ copy for HDR), async
//                   begin_retire / retire_done (+ RETIRE_CAP): shut down without waiting — an
//                     async `stop`, then idle (or the cap) says the render context can be freed
//                     without mpv tearing the video down while the caller waits
//                   set_display_fps / display_fps: the display's refresh rate for mpv
//                     (display-fps-override, async) — mpv can't learn it under vo=libmpv, and the
//                     display-sync modes stay off without it
//                   tracks: set_track_preferences (before load), set_sub_track /
//                     set_audio_track / set_video_track, apply_auto_vf,
//                     audio_failure / retry_audio_output (a sound output another program holds:
//                     mpv only logs it and never tries again — Reported::log, AudioRetry),
//                     adjust_sub_delay / adjust_audio_delay, set_sub_style (live, same
//                     conditional rules as PlayerConfig; a box level of 0 restores mpv's style)
//   sub_back_color  the subtitle box's opacity % → mpv color (unit-tested)
//                   chapters: chapter_step
//                   transport: toggle_pause / set_paused, seek_forward / seek_backward / seek_to, stop,
//                     raw_handle_ptr
//                   volume: adjust_volume, get_volume / set_volume (absolute — the skip-fade ramp),
//                     toggle_mute / set_mute; set_volume / set_mute are async (set_async —
//                     mpv_set_property_async, safe on the render thread; they run every tick
//                     of a skip fade). set_mute is the passthrough fallback (volume changes skip
//                     passthrough audio)
//                   append_gapless / cancel_pending (skips an entry mpv already made active)
//                   poll: PropertyChange → Reported; StartFile/EndFile clear its per-file values;
//                     SetPropertyReply ignored (failures arrive as error events);
//                     EndFile → TrackChanged only for EOF; an abnormal end drops a pending
//                     append; END_FILE error codes (-13…-20) → Failed(code); Event::LogMessage
//                     (mpv's own log at warn+) → tracing
//   TrackInfo       audio / video / subtitle track; external_filename for external subs
//   MpvRenderCtx    OpenGL render context — drop before Player; render(fbo, w, h, flip,
//                   internal_format, depth) (depth = MPV_RENDER_PARAM_DEPTH, 0 = 8), report_swap,
//                   set_update_callback
// ─────────────────────────────────────────────────────────────────────────────
use anyhow::{Result, ensure};
use libmpv2::{
    Format, Mpv,
    events::{Event, PropertyData},
    mpv_end_file_reason,
};
use std::ffi::{CStr, CString, c_void};
use tracing::{debug, error, info, warn};

use libmpv2_sys as sys;

// ── PlayerConfig ──────────────────────────────────────────────────────────────

/// All user-configurable mpv settings.  `vo` is always forced to "libmpv"
/// internally; the render context takes care of GPU output.
#[derive(Clone, Debug)]
pub struct PlayerConfig {
    pub video_sync: String,
    pub opengl_early_flush: bool,
    pub video_latency_hacks: bool,
    /// `dither-depth=no` (2026-10-08, a test aid): mpv's default dithering
    /// (`auto`, "fruit") hides 8-bit steps, so 8- vs 10-bit output can only
    /// be compared with it off.
    pub dither_off: bool,
    pub interpolation: bool,
    pub tscale: String,
    /// mpv's `scale` (the upscaler; empty = mpv's default, lanczos).
    pub scale: String,
    /// The FSR 1 shader files (SDR, PQ) when Settings' Upscaler is FSR: applied once mpv reports
    /// the video's gamma (`apply_fsr` in poll) — the PQ copy for HDR files.
    pub fsr_shaders: Option<(String, String)>,
    pub tone_mapping: String,
    pub target_colorspace_hint: bool,
    pub hwdec: String,
    pub vf: String,
    pub deinterlace: String,
    pub audio_spdif_formats: String,
    pub audio_device: String,
    // Passthrough-only device ("" = use audio_device). Resolved by the caller
    // (start_playback) into audio_device before Player::new — never read here.
    pub audio_device_passthrough: String,
    // mpv --audio-channels ("auto-safe" = mpv default, not set explicitly).
    pub audio_channels: String,
    // Network cache — see DeviceConfig's own doc comment in fjord-app for the
    // full story on why these are two separate mpv options, not one. 0 means
    // "don't set the option, use mpv's own default" for either field.
    pub cache_secs: u32,
    pub cache_max_mb: u32,
    pub start_position_secs: Option<f64>,
    // ── Subtitle appearance ──────────────────────────────────────────────────
    // sub-scale/sub-pos apply to ASS-styled subtitles too under mpv's own
    // default sub-ass-override (="scale"), so these are always applied —
    // 1.0/100 are mpv's own defaults, so that's a genuine no-op, not a
    // behavior change for anyone who hasn't touched these settings.
    pub sub_scale: f64,
    pub sub_pos: i64,
    // false forces sub-ass-override=force so sub_color/sub_background_pct below
    // also apply to ASS-styled subtitles (mpv's own default leaves ASS
    // styling alone for those two). true (default) never touches the option.
    pub sub_respect_ass_styling: bool,
    // Raw mpv color string (e.g. "#FFFF00"), already resolved from a display
    // name by the caller — empty means "don't touch sub-color at all".
    pub sub_color: String,
    // A box behind subtitle text: its opacity in % (25 Light, 50 Medium, 75 Dark, 100 Solid);
    // 0 = no box (mpv's own outline-and-shadow).
    pub sub_background_pct: u32,
    // The address is a web page (a YouTube trailer): yt-dlp finds the video in it. Off for everything
    // else: mpv hands yt-dlp any address it can't play, and a media server's has the token in it.
    pub ytdl: bool,
    // mpv `ytdl-format` — a yt-dlp format-selector string, only meaningful with `ytdl`. `None` =
    // don't set the property at all, leaving yt-dlp's own default selection.
    pub ytdl_format: Option<String>,
    // A music server's live stream (Music Assistant): sound only, the next song opened as soon as
    // this one is received (`Observed::received`), the title the stream carries reported
    // (`Player::stream_title`), and never asked for again after an error — the server would start it
    // over from the beginning.
    pub audio_stream: bool,
}

impl Default for PlayerConfig {
    fn default() -> Self {
        Self {
            video_sync: "display-vdrop".into(),
            opengl_early_flush: false,
            video_latency_hacks: false,
            dither_off: false,
            interpolation: false,
            tscale: "oversample".into(),
            scale: String::new(),
            fsr_shaders: None,
            tone_mapping: "auto".into(),
            target_colorspace_hint: false,
            hwdec: "auto".into(),
            vf: "".into(),
            deinterlace: "no".into(),
            audio_spdif_formats: String::new(),
            audio_device: String::new(),
            audio_device_passthrough: String::new(),
            audio_channels: String::new(),
            cache_secs: 0,
            cache_max_mb: 0,
            start_position_secs: None,
            sub_scale: 1.0,
            sub_pos: 100,
            sub_respect_ass_styling: true,
            sub_color: String::new(),
            sub_background_pct: 0,
            ytdl: false,
            ytdl_format: None,
            audio_stream: false,
        }
    }
}

// ── PollResult ────────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
pub enum PollResult {
    Running,
    Finished,
    /// The current file ended but a gapless-appended entry took over —
    /// playback continues in the SAME mpv instance (no teardown).
    TrackChanged,
    /// The file failed to open or play (mpv's END_FILE with an error code,
    /// e.g. -17 unknown format, -16 nothing to play, -13 loading failed).
    /// Unlike `Finished` it never counts as a natural end — the caller
    /// retries or closes the player with a message.
    Failed(i32),
}

/// Replace the Jellyfin token's query value (`ApiKey=`, or the legacy `api_key=`; any letter case —
/// Jellyfin reads query names case-insensitively) with `REDACTED`, every occurrence, so stream URLs
/// and mpv log lines can be logged without writing the token to the log file. A value runs to the
/// next `&` or the end of the text.
pub fn redact_api_key(text: &str) -> String {
    const NAMES: [&str; 2] = ["api_key=", "apikey="];
    // ASCII lowercasing keeps every byte offset, so positions found in `lower` index `text`.
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while let Some((start, name_len)) = NAMES
        .iter()
        .filter_map(|n| lower[pos..].find(n).map(|i| (pos + i, n.len())))
        .min()
    {
        let val_start = start + name_len;
        let val_end = text[val_start..]
            .find('&')
            .map_or(text.len(), |i| val_start + i);
        out.push_str(&text[pos..val_start]);
        out.push_str("REDACTED");
        pos = val_end;
    }
    out.push_str(&text[pos..]);
    out
}

// ── StatsData ─────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default)]
pub struct StatsData {
    // video input (decoder output)
    pub video_codec: String,
    pub width: i64,
    pub height: i64,
    pub fps: f64,
    pub video_pix_fmt: String,   // video-params/pixelformat
    pub video_primaries: String, // video-params/primaries  (bt.709, bt.2020, …)
    pub video_gamma: String,     // video-params/gamma      (srgb, bt.1886, pq, hlg, …)
    pub video_sig_peak: f64,     // video-params/sig-peak   (1.0 = SDR, 10 = 1000 nit HDR)
    // Video output after the --vf chain (confirms e.g. the NVIDIA stride-fix
    // vf=format=... took effect); video_primaries/video_gamma above are the decoded
    // source's video-params.
    pub video_out_pix_fmt: String, // video-out-params/pixelformat
    pub video_out_w: i64,
    pub video_out_h: i64,
    // The size the video is drawn at: osd-dimensions (the render target Fjord gives mpv) minus
    // its black bars. Not video-out-params — that's still the source's size, so a 1080p film on
    // a 4K mode read as "1:1" (2026-11-12). 0 before the first frame.
    pub drawn_w: i64,
    pub drawn_h: i64,
    // Read from video-target-params — "the target properties that VO outputs to" (mpv
    // manual), i.e. what's actually sent to the display. video-out-params is only after
    // the --vf chain and never reflects the VO's tone-mapping/HDR passthrough. (So any
    // CLR IN/OUT conclusion drawn before this switch was from data that couldn't show a
    // difference.)
    pub video_out_primaries: String, // video-target-params/primaries
    pub video_out_gamma: String,     // video-target-params/gamma
    pub video_out_sig_peak: f64,     // video-target-params/sig-peak
    // hardware decode
    pub hwdec_current: String,
    // audio input
    pub audio_codec: String,
    pub audio_codec_name: String, // audio-codec-name (short: "truehd", "eac3", …)
    pub audio_channels: String,   // audio-params/channels  ("stereo", "5.1", "7.1", …)
    pub audio_samplerate: i64,    // audio-params/samplerate
    // audio output
    pub current_ao: String,         // current-ao  ("pipewire", "alsa", …)
    pub audio_out_format: String,   // audio-out-params/format ("f32", "iec61937-…" for passthrough)
    pub audio_out_channels: String, // audio-out-params/channels
    pub audio_out_samplerate: i64,  // audio-out-params/samplerate
    // display
    pub display_fps: f64, // display-fps
    // display sync
    pub video_sync_mode: String, // "video-sync" property (audio / display-resample / …)
    // timing / performance
    pub vsync_ratio: f64,
    pub interpolation: bool, // "interpolation" (set only with a display video sync)
    pub tscale: String,      // "tscale"
    pub scale: String,       // "scale" (the upscaler)
    pub glsl_shaders: String, // "glsl-shaders" (FSR 1 when chosen)
    pub avsync: f64,
    pub audio_speed_correction: f64, // audio-speed-correction  (~0 with passthrough; drift = sync stress)
    pub video_speed_correction: f64, // video-speed-correction  (vsync=audio compensation)
    pub dropped_frames: i64,         // frame-drop-count         (VO-level drops)
    pub decoder_dropped: i64,        // decoder-frame-drop-count (pipeline/decoder drops)
    pub mistimed_frames: i64,        // mistimed-frame-count     (wrong display timing)
    pub video_bitrate: f64,
    pub audio_bitrate: f64,
    pub cache_state: i64,
    // demuxer-cache-duration: seconds of video currently held in the
    // forward demuxer cache — mpv's own manual warns this guess "is very
    // unreliable, and often the property will not be available at all,
    // even if data is buffered" (reads 0.0 via the fallback in that case);
    // shown alongside cache_state since cache-buffering-state (the % most
    // players show) is specifically "% until the player will unpause" —
    // governed by cache-pause-wait (1s by default), not how full the real
    // configured buffer (cache-secs/demuxer-max-bytes) actually is, so it
    // reads ~100% almost immediately during normal healthy playback.
    pub cache_duration_secs: f64,
    // Raw parts the computed fields come from: osd-dimensions w, h, ml, mr, mt, mb; display-fps
    // and estimated-display-fps.
    osd: [i64; 6],
    display_fps_set: f64,
    display_fps_est: f64,
}

impl StatsData {
    /// One reported property (OBSERVED's shared ones and STATS_OBSERVED's) into its field.
    fn apply(&mut self, name: &str, change: &PropertyData) {
        let s = || match change {
            PropertyData::Str(s) => s.to_string(),
            _ => String::new(),
        };
        let i = || match change {
            PropertyData::Int64(v) => *v,
            _ => 0,
        };
        let f = || match change {
            PropertyData::Double(v) => *v,
            _ => 0.0,
        };
        match name {
            "video-codec" => self.video_codec = s(),
            "width" => self.width = i(),
            "height" => self.height = i(),
            "estimated-vf-fps" => self.fps = f(),
            "video-params/pixelformat" => self.video_pix_fmt = s(),
            "video-params/primaries" => self.video_primaries = s(),
            "video-params/gamma" => self.video_gamma = s(),
            "video-params/sig-peak" => self.video_sig_peak = f(),
            "video-out-params/pixelformat" => self.video_out_pix_fmt = s(),
            "video-out-params/w" => self.video_out_w = i(),
            "video-out-params/h" => self.video_out_h = i(),
            "hwdec-current" => self.hwdec_current = s(),
            "audio-codec" => self.audio_codec = s(),
            "audio-codec-name" => self.audio_codec_name = s(),
            "audio-params/channels" => self.audio_channels = s(),
            "audio-params/samplerate" => self.audio_samplerate = i(),
            "current-ao" => self.current_ao = s(),
            "audio-out-params/format" => self.audio_out_format = s(),
            "audio-out-params/channels" => self.audio_out_channels = s(),
            "audio-out-params/samplerate" => self.audio_out_samplerate = i(),
            "display-fps" => self.display_fps_set = f(),
            "estimated-display-fps" => self.display_fps_est = f(),
            "video-sync" => self.video_sync_mode = s(),
            "vsync-ratio" => self.vsync_ratio = f(),
            "interpolation" => self.interpolation = matches!(change, PropertyData::Flag(true)),
            "tscale" => self.tscale = s(),
            "scale" => self.scale = s(),
            "glsl-shaders" => self.glsl_shaders = s(),
            "avsync" => self.avsync = f(),
            "audio-speed-correction" => self.audio_speed_correction = f(),
            "video-speed-correction" => self.video_speed_correction = f(),
            "frame-drop-count" => self.dropped_frames = i(),
            "decoder-frame-drop-count" => self.decoder_dropped = i(),
            "mistimed-frame-count" => self.mistimed_frames = i(),
            "video-bitrate" => self.video_bitrate = f(),
            "audio-bitrate" => self.audio_bitrate = f(),
            "cache-buffering-state" => self.cache_state = i(),
            "demuxer-cache-duration" => self.cache_duration_secs = f(),
            _ => {
                let Some(k) = name.strip_prefix("osd-dimensions/") else {
                    return;
                };
                let Some(n) = ["w", "h", "ml", "mr", "mt", "mb"]
                    .iter()
                    .position(|x| *x == k)
                else {
                    return;
                };
                self.osd[n] = i();
            }
        }
        let [w, h, ml, mr, mt, mb] = self.osd;
        self.drawn_w = (w - ml - mr).max(0);
        self.drawn_h = (h - mt - mb).max(0);
        self.display_fps = if self.display_fps_set > 0.0 {
            self.display_fps_set
        } else {
            self.display_fps_est
        };
    }

    /// A file starts or ends: its values no longer apply. The player's settings (sync, scalers,
    /// shaders, interpolation, audio output, display rate) and the window size stay.
    fn clear_file(&mut self) {
        *self = StatsData {
            video_sync_mode: std::mem::take(&mut self.video_sync_mode),
            interpolation: self.interpolation,
            tscale: std::mem::take(&mut self.tscale),
            scale: std::mem::take(&mut self.scale),
            glsl_shaders: std::mem::take(&mut self.glsl_shaders),
            current_ao: std::mem::take(&mut self.current_ao),
            display_fps: self.display_fps,
            display_fps_set: self.display_fps_set,
            display_fps_est: self.display_fps_est,
            osd: self.osd,
            drawn_w: self.drawn_w,
            drawn_h: self.drawn_h,
            ..StatsData::default()
        };
    }
}

// ── SourceHdrMetadata ───────────────────────────────────────────────────────
// One-shot input for the HDR negotiation worker (fjord-app's hdr.rs), read once after
// VideoReconfig — separate from the overlay's StatsData. Option<f64>, so "not
// reported" stays distinguishable from a real 0 luma/CLL value.

#[derive(Clone, Debug, Default)]
pub struct SourceHdrMetadata {
    pub gamma: String, // video-params/gamma      ("pq", "bt.1886", "hlg", "srgb", …)
    pub primaries: String, // video-params/primaries  ("bt.2020", "bt.709", …)
    pub min_luma: Option<f64>, // video-params/min-luma (cd/m²) — real per-file HDR10 SEI value
    pub max_luma: Option<f64>, // video-params/max-luma (cd/m²)
    pub max_cll: Option<f64>, // video-params/max-cll  (cd/m²)
    pub max_fall: Option<f64>, // video-params/max-fall (cd/m²)
}

// ── Observed ──────────────────────────────────────────────────────────────────

/// mpv's playback state as of the last `Player::poll`, kept current from observed-property
/// change events. Reading it never waits for mpv's core — a `get_property` does, for as long
/// as the core is busy (300–400 ms on the HTPC while it reopens the audio output at a song
/// change), and fjord-app reads these from the thread that also renders the video, which
/// libmpv's render.h says must not wait for the core.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Observed {
    pub time_pos: f64,
    pub duration: f64,
    pub paused: bool,
    pub paused_for_cache: bool,
    /// cache-buffering-state, 0–100.
    pub buffering_pct: i64,
    /// demuxer-cache-duration: seconds buffered ahead.
    pub cache_secs: f64,
    /// demuxer-cache-idle: not reading — the cache is full, or everything is in it.
    pub cache_idle: bool,
    /// audio-out-params/format is iec61937: bitstream (SPDIF/HDMI) passthrough.
    pub passthrough: bool,
    /// The start-up snapshot's: not actually playing, seeking, A/V sync (None = not known).
    pub core_idle: bool,
    pub seeking: bool,
    pub avsync: Option<f64>,
    /// frame-drop-count / decoder-frame-drop-count for this file.
    pub frame_drops: i64,
    pub decoder_drops: i64,
    /// mistimed-frame-count / vo-delayed-frame-count (display sync modes only; 0 until reported).
    pub mistimed_frames: i64,
    pub delayed_frames: i64,
    /// vsync-ratio: mpv reports it only while its display sync is active (None = not this file;
    /// libmpv2 sends nothing when it becomes unavailable, so it stays until the file ends).
    pub vsync_ratio: Option<f64>,
    /// 0–130; None until mpv reported it.
    pub volume: Option<f64>,
}

/// (property, format) pairs `Player::new` observes; `Player::apply_change` sorts their changes
/// into `Observed`, `VideoInfo` and the track/chapter lists. The lists arrive as JSON (mpv
/// prints a list property that way when it's observed as a string) — libmpv2's own node
/// iteration frees mpv-owned memory, so it's not used.
const OBSERVED: &[(&str, Format)] = &[
    ("time-pos", Format::Double),
    ("duration", Format::Double),
    ("pause", Format::Flag),
    ("paused-for-cache", Format::Flag),
    ("cache-buffering-state", Format::Int64),
    ("demuxer-cache-duration", Format::Double),
    ("demuxer-cache-idle", Format::Flag),
    ("audio-out-params/format", Format::String),
    ("core-idle", Format::Flag),
    ("seeking", Format::Flag),
    ("avsync", Format::Double),
    ("frame-drop-count", Format::Int64),
    ("decoder-frame-drop-count", Format::Int64),
    ("mistimed-frame-count", Format::Int64),
    ("vo-delayed-frame-count", Format::Int64),
    ("vsync-ratio", Format::Double),
    ("volume", Format::Double),
    ("width", Format::Int64),
    ("height", Format::Int64),
    ("estimated-vf-fps", Format::Double),
    ("container-fps", Format::Double),
    ("hwdec-current", Format::String),
    ("video-codec", Format::String),
    ("video-sync", Format::String),
    ("video-params/pixelformat", Format::String),
    ("video-params/gamma", Format::String),
    ("video-params/primaries", Format::String),
    ("video-params/min-luma", Format::Double),
    ("video-params/max-luma", Format::Double),
    ("video-params/max-cll", Format::Double),
    ("video-params/max-fall", Format::Double),
    ("track-list", Format::String),
    ("chapter-list", Format::String),
];

/// What the stats overlay needs beyond OBSERVED — observed only while it's open
/// (`Player::watch_stats`), all under STATS_WATCH_ID so one unobserve drops them. Until
/// 2026-11-12 the overlay asked mpv for each of these every 512 ms (get_property — waiting for
/// the core on the thread that draws the video): 46–90 ms late frames and drops while it was
/// open. Not here: video-target-params (the CLR OUT row) — never available under vo=libmpv.
const STATS_OBSERVED: &[(&str, Format)] = &[
    ("video-params/sig-peak", Format::Double),
    ("video-out-params/pixelformat", Format::String),
    ("video-out-params/w", Format::Int64),
    ("video-out-params/h", Format::Int64),
    ("osd-dimensions/w", Format::Int64),
    ("osd-dimensions/h", Format::Int64),
    ("osd-dimensions/ml", Format::Int64),
    ("osd-dimensions/mr", Format::Int64),
    ("osd-dimensions/mt", Format::Int64),
    ("osd-dimensions/mb", Format::Int64),
    ("audio-codec", Format::String),
    ("audio-codec-name", Format::String),
    ("audio-params/channels", Format::String),
    ("audio-params/samplerate", Format::Int64),
    ("current-ao", Format::String),
    ("audio-out-params/channels", Format::String),
    ("audio-out-params/samplerate", Format::Int64),
    ("display-fps", Format::Double),
    ("estimated-display-fps", Format::Double),
    ("interpolation", Format::Flag),
    ("tscale", Format::String),
    ("scale", Format::String),
    ("glsl-shaders", Format::String),
    ("audio-speed-correction", Format::Double),
    ("video-speed-correction", Format::Double),
    ("video-bitrate", Format::Double),
    ("audio-bitrate", Format::Double),
];

/// The observe id STATS_OBSERVED shares (OBSERVED's are 1…n).
const STATS_WATCH_ID: u64 = 1000;

/// The observe id of "metadata", only watched for `PlayerConfig::audio_stream`.
const METADATA_WATCH_ID: u64 = 1001;

/// `Observed::received`: with less than this left, an idle demuxer has read everything — otherwise it
/// has only filled its cache (which must be allowed to hold more than this).
const RECEIVED_SECS: f64 = 15.0;

/// How long after VideoReconfig `Player::video_info` waits for the video's format to be
/// reported (mpv sends it right after the event; this only covers a file that never does).
const VIDEO_INFO_GRACE: std::time::Duration = std::time::Duration::from_secs(1);

impl Observed {
    fn apply(&mut self, name: &str, change: &PropertyData) {
        match (name, change) {
            ("time-pos", PropertyData::Double(v)) => self.time_pos = *v,
            ("duration", PropertyData::Double(v)) => self.duration = *v,
            ("pause", PropertyData::Flag(b)) => self.paused = *b,
            ("paused-for-cache", PropertyData::Flag(b)) => self.paused_for_cache = *b,
            ("cache-buffering-state", PropertyData::Int64(v)) => self.buffering_pct = *v,
            ("demuxer-cache-duration", PropertyData::Double(v)) => self.cache_secs = *v,
            ("demuxer-cache-idle", PropertyData::Flag(b)) => self.cache_idle = *b,
            ("audio-out-params/format", PropertyData::Str(s)) => {
                self.passthrough = s.starts_with("iec61937")
            }
            ("core-idle", PropertyData::Flag(b)) => self.core_idle = *b,
            ("seeking", PropertyData::Flag(b)) => self.seeking = *b,
            ("avsync", PropertyData::Double(v)) => self.avsync = Some(*v),
            ("frame-drop-count", PropertyData::Int64(v)) => self.frame_drops = *v,
            ("decoder-frame-drop-count", PropertyData::Int64(v)) => self.decoder_drops = *v,
            ("mistimed-frame-count", PropertyData::Int64(v)) => self.mistimed_frames = *v,
            ("vo-delayed-frame-count", PropertyData::Int64(v)) => self.delayed_frames = *v,
            ("vsync-ratio", PropertyData::Double(v)) => self.vsync_ratio = Some(*v),
            ("volume", PropertyData::Double(v)) => self.volume = Some(*v),
            _ => {}
        }
    }

    /// A file starts or ends: its values no longer apply. Needed because libmpv2 turns a
    /// property becoming unavailable (time-pos at the end of a file) into no event at all.
    /// `paused`, `passthrough` and `volume` belong to the player, not the file — kept.
    fn clear_file(&mut self) {
        *self = Observed {
            paused: self.paused,
            passthrough: self.passthrough,
            volume: self.volume,
            ..Observed::default()
        };
    }

    /// The file is read to its end and close to it: time to hand over the next one.
    pub fn received(&self) -> bool {
        self.cache_idle && self.time_pos > 0.0 && self.cache_secs < RECEIVED_SECS
    }

    /// How far the buffer reaches, as a fraction of the duration (the seek bar's buffered part).
    pub fn buffer_end_fraction(&self) -> f32 {
        if self.duration <= 0.0 {
            return 0.0;
        }
        ((self.time_pos + self.cache_secs) / self.duration).min(1.0) as f32
    }
}

// ── VideoInfo ─────────────────────────────────────────────────────────────────

/// The playing video's format as mpv reported it (observed, like `Observed`): decoder, size,
/// frame rate and the HDR10 metadata. Empty/None until reported; see `Player::video_info`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct VideoInfo {
    pub width: i64,
    pub height: i64,
    pub estimated_fps: f64,
    pub container_fps: f64,
    pub hwdec_current: String,
    pub codec: String,
    pub video_sync: String,
    pub pixelformat: String,
    pub gamma: String,
    pub primaries: String,
    pub min_luma: Option<f64>,
    pub max_luma: Option<f64>,
    pub max_cll: Option<f64>,
    pub max_fall: Option<f64>,
}

impl VideoInfo {
    fn apply(&mut self, name: &str, change: &PropertyData) {
        let s = |c: &PropertyData| match c {
            PropertyData::Str(s) => Some(s.to_string()),
            _ => None,
        };
        let f = |c: &PropertyData| match c {
            PropertyData::Double(v) => Some(*v),
            _ => None,
        };
        match (name, change) {
            ("width", PropertyData::Int64(v)) => self.width = *v,
            ("height", PropertyData::Int64(v)) => self.height = *v,
            ("estimated-vf-fps", c) => self.estimated_fps = f(c).unwrap_or(self.estimated_fps),
            ("container-fps", c) => self.container_fps = f(c).unwrap_or(self.container_fps),
            ("hwdec-current", c) => self.hwdec_current = s(c).unwrap_or_default(),
            ("video-codec", c) => self.codec = s(c).unwrap_or_default(),
            ("video-sync", c) => self.video_sync = s(c).unwrap_or_default(),
            ("video-params/pixelformat", c) => self.pixelformat = s(c).unwrap_or_default(),
            ("video-params/gamma", c) => self.gamma = s(c).unwrap_or_default(),
            ("video-params/primaries", c) => self.primaries = s(c).unwrap_or_default(),
            ("video-params/min-luma", c) => self.min_luma = f(c),
            ("video-params/max-luma", c) => self.max_luma = f(c),
            ("video-params/max-cll", c) => self.max_cll = f(c),
            ("video-params/max-fall", c) => self.max_fall = f(c),
            _ => {}
        }
    }

    /// For the Wayland colour-management worker (hdr.rs) and display sync.
    pub fn hdr_metadata(&self) -> SourceHdrMetadata {
        SourceHdrMetadata {
            gamma: self.gamma.clone(),
            primaries: self.primaries.clone(),
            min_luma: self.min_luma,
            max_luma: self.max_luma,
            max_cll: self.max_cll,
            max_fall: self.max_fall,
        }
    }

    /// Width, height and frame rate for display sync's mode choice. The rate is mpv's estimate
    /// once frames flow, else the container's declared rate; 0.0 = not known yet, and callers
    /// must not act on it (an "unusual" 0 once switched a 4K film to 1080p59.94).
    pub fn dimensions(&self) -> (i64, i64, f64) {
        let fps = if self.estimated_fps > 0.0 {
            self.estimated_fps
        } else {
            self.container_fps
        };
        (self.width, self.height, fps)
    }
}

/// mpv's track-list (JSON, see OBSERVED) → TrackInfo; anything unreadable → no tracks.
fn parse_track_list(json: &str) -> Vec<TrackInfo> {
    #[derive(serde::Deserialize, Default)]
    #[serde(default, rename_all = "kebab-case")]
    struct Track {
        id: i64,
        #[serde(rename = "type")]
        kind: String,
        title: String,
        lang: String,
        selected: bool,
        codec: String,
        codec_profile: String,
        external_filename: String,
        forced: bool,
        hearing_impaired: bool,
        visual_impaired: bool,
        default: bool,
        demux_channel_count: i64,
        demux_channels: String,
    }
    match serde_json::from_str::<Vec<Track>>(json) {
        Ok(tracks) => tracks
            .into_iter()
            .map(|t| TrackInfo {
                id: t.id,
                track_type: t.kind,
                title: t.title,
                lang: t.lang,
                selected: t.selected,
                codec: t.codec,
                codec_profile: t.codec_profile,
                external_filename: t.external_filename,
                forced: t.forced,
                hearing_impaired: t.hearing_impaired,
                visual_impaired: t.visual_impaired,
                default: t.default,
                channel_count: t.demux_channel_count,
                channels: t.demux_channels,
            })
            .collect(),
        Err(e) => {
            warn!("mpv track-list unreadable: {e}");
            Vec::new()
        }
    }
}

/// The title a web radio-like stream carries: what plays now, else the stream's own name.
fn parse_stream_title(json: &str) -> Option<String> {
    let tags: serde_json::Map<String, serde_json::Value> = serde_json::from_str(json).ok()?;
    let tag = |name: &str| {
        tags.iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .filter_map(|(_, value)| value.as_str())
            .map(str::trim)
            .find(|value| !value.is_empty())
            .map(str::to_string)
    };
    tag("icy-title").or_else(|| tag("icy-name"))
}

/// mpv's chapter-list (JSON) → (start seconds, title).
fn parse_chapter_list(json: &str) -> Vec<(f64, String)> {
    #[derive(serde::Deserialize, Default)]
    #[serde(default)]
    struct Chapter {
        title: String,
        time: f64,
    }
    match serde_json::from_str::<Vec<Chapter>>(json) {
        Ok(chapters) => chapters.into_iter().map(|c| (c.time, c.title)).collect(),
        Err(e) => {
            warn!("mpv chapter-list unreadable: {e}");
            Vec::new()
        }
    }
}

// ── Player ────────────────────────────────────────────────────────────────────

pub struct Player {
    // Number of gapless-appended playlist entries not yet consumed by EndFile.
    pending_appends: u32,
    mpv: Mpv,
    vf_auto: bool,
    // Set true the first time this instance's mpv core fires VideoReconfig.
    // Diagnostic for the audio-only-forever bug below, and now also the
    // signal has_seen_video_reconfig() exposes to wire_mpv_timer's own
    // (separate, still-present) 5s no-VideoReconfig warning.
    saw_video_reconfig: bool,
    // When this instance's mpv core fired its first FileLoaded — i.e. the file
    // is actually open and time-pos/duration/chapters/tracks are real. Before
    // that, time-pos reads 0 (get_position's fallback), which the app must not
    // treat as a real position.
    file_loaded_at: Option<std::time::Instant>,
    // Pre-formatted "[hwdec=..., vf=..., ...]" + resume position, captured at
    // construction so `load()` can log its "mpv player started" line without keeping the
    // whole PlayerConfig.
    startup_log_suffix: String,
    resume_secs: Option<f64>,
    // Everything mpv reported through observed properties (its own field, so poll can update
    // it while the event still borrows `mpv`).
    reported: Reported,
    // STATS_OBSERVED is being observed (the stats overlay is open) — watch_stats.
    stats_watched: bool,
    // The display refresh rate last given to mpv (set_display_fps; 0.0 = never).
    display_fps: f64,
    // When begin_retire asked mpv to stop (None = in use).
    retire_started: Option<std::time::Instant>,
    // FSR 1 shader files (SDR, PQ) still to apply once the gamma is known (PlayerConfig).
    fsr_pending: Option<(String, String)>,
}

#[derive(Default)]
struct Reported {
    observed: Observed,
    video: VideoInfo,
    stats: StatsData,
    tracks: Vec<TrackInfo>,
    chapters: Vec<(f64, String)>,
    // This file's first VideoReconfig — video_info waits for the format after it.
    video_reconfig_at: Option<std::time::Instant>,
    audio_failure: Option<AudioFailure>,
    // The output opened during this `poll`: mpv hands its log lines over after the changed properties,
    // so a failure read after it is the attempt before (passthrough refused, ordinary sound opened).
    audio_opened_now: bool,
    // The audio track last seen selected: mpv drops it when the sound couldn't be opened.
    audio_track: Option<i64>,
    // What the stream says it plays (audio_stream only).
    stream_title: Option<String>,
}

/// The sound output couldn't be opened — another program has it, or it's gone. Reported until it
/// opens; mpv doesn't try again by itself (`Player::retry_audio_output`).
#[derive(Clone, Copy, Debug)]
pub struct AudioFailure {
    /// When `step` was reached.
    pub at: std::time::Instant,
    /// "Device or resource busy": another program is using it.
    pub busy: bool,
    pub retries: u32,
    pub step: AudioRetry,
}

/// Where a failed sound output stands. Off and on again are two steps, apart in time: the picture
/// can only start while the track is off (mpv starts both together), and once it plays, a try that
/// fails doesn't stop it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioRetry {
    /// mpv reported a failure. With passthrough (mpv 0.42) it now stands still, for good.
    Failed,
    /// The audio track is off, the picture plays.
    Off,
    /// The track is on again; mpv hasn't said how it went.
    Trying,
}

impl Reported {
    /// One line of mpv's own log. A sound output that couldn't be opened is only reported there:
    /// first the reason (prefix "ao/alsa"), then the failure (prefix "ao").
    fn log(&mut self, prefix: &str, text: &str) {
        if !prefix.starts_with("ao") {
            return;
        }
        let busy = text.contains("resource busy");
        let failed = text.starts_with("Failed to initialize audio driver");
        if (!busy && !failed) || self.audio_opened_now {
            return;
        }
        let f = self.audio_failure.get_or_insert(AudioFailure {
            at: std::time::Instant::now(),
            busy,
            retries: 0,
            step: AudioRetry::Failed,
        });
        if f.step != AudioRetry::Failed {
            (f.step, f.at, f.busy) = (AudioRetry::Failed, std::time::Instant::now(), false);
        }
        f.busy |= busy;
    }

    fn apply(&mut self, name: &str, change: &PropertyData) {
        match (name, change) {
            ("track-list", PropertyData::Str(json)) => {
                self.tracks = parse_track_list(json);
                let mut audio = self.tracks.iter().filter(|t| t.track_type == "audio");
                if let Some(t) = audio.find(|t| t.selected) {
                    self.audio_track = Some(t.id);
                }
            }
            ("chapter-list", PropertyData::Str(json)) => self.chapters = parse_chapter_list(json),
            ("metadata", PropertyData::Str(json)) => self.stream_title = parse_stream_title(json),
            _ => {
                if name == "audio-out-params/format" {
                    // Sent only once an output is open.
                    self.audio_opened_now = true;
                    if let Some(f) = self.audio_failure.take() {
                        info!("the sound output is open, {} retries", f.retries);
                    }
                }
                self.observed.apply(name, change);
                self.video.apply(name, change);
                self.stats.apply(name, change);
            }
        }
    }

    /// A file starts or ends: its reported values no longer apply (see Observed::clear_file).
    fn clear_file(&mut self) {
        self.observed.clear_file();
        self.stats.clear_file();
        let video_sync = std::mem::take(&mut self.video.video_sync);
        self.video = VideoInfo {
            video_sync,
            ..VideoInfo::default()
        };
        self.tracks.clear();
        self.chapters.clear();
        self.video_reconfig_at = None;
        self.audio_failure = None;
        self.audio_track = None;
        self.stream_title = None;
    }
}

// "Unlimited" for PlayerConfig.cache_max_mb (Settings' 0 sentinel) — a fixed,
// large-enough-to-never-realistically-bind ceiling so cache_secs is the only
// real constraint, rather than mpv's own much smaller 150 MiB stock default.
const UNLIMITED_CACHE_MB: u32 = 65536;

/// The longest a retiring player waits for mpv's idle before it's freed anyway.
pub const RETIRE_CAP: std::time::Duration = std::time::Duration::from_secs(2);

impl Player {
    /// Initialise mpv with `vo=libmpv` (render-API mode). Deliberately does
    /// NOT load anything yet — call `load(url)` once a render context has
    /// been attached (see `load()`'s own doc comment for the full reasoning).
    pub fn new(config: &PlayerConfig) -> Result<Self> {
        let mut mpv = Mpv::with_initializer(|init| {
            // vo=libmpv: mpv never creates its own window; all rendering goes
            // through mpv_render_context_render() called by the host.
            init.set_option("vo", "libmpv")?;
            // Suppress mpv's own OSD — we render controls and seek position in Slint.
            init.set_option("osd-level", "0")?;
            if config.video_sync != "audio" && !config.video_sync.is_empty() {
                init.set_option("video-sync", config.video_sync.as_str())?;
            }
            // Interpolation needs a display video sync: with `audio` mpv only warns and ignores it.
            if config.interpolation && config.video_sync.starts_with("display-") {
                init.set_option("interpolation", "yes")?;
                if !config.tscale.is_empty() {
                    init.set_option("tscale", config.tscale.as_str())?;
                }
            }
            if !config.scale.is_empty() {
                init.set_option("scale", config.scale.as_str())?;
            }
            if config.opengl_early_flush {
                init.set_option("opengl-early-flush", "yes")?;
            }
            if config.video_latency_hacks {
                init.set_option("video-latency-hacks", "yes")?;
            }
            if config.dither_off {
                init.set_option("dither-depth", "no")?;
            }
            if config.tone_mapping != "auto" && !config.tone_mapping.is_empty() {
                init.set_option("tone-mapping", config.tone_mapping.as_str())?;
            }
            // Always explicit "yes"/"no", never mpv's own default "auto": with "auto" mpv may
            // still attempt passthrough on its own, so the OFF toggle (and the chosen
            // tone-mapping curve) wouldn't apply.
            init.set_option(
                "target-colorspace-hint",
                if config.target_colorspace_hint {
                    "yes"
                } else {
                    "no"
                },
            )?;
            init.set_option("hwdec", config.hwdec.as_str())?;
            if !config.vf.is_empty() && config.vf != "auto" {
                init.set_option("vf", config.vf.as_str())?;
            }
            if config.deinterlace != "no" && !config.deinterlace.is_empty() {
                init.set_option("deinterlace", config.deinterlace.as_str())?;
            }
            if !config.audio_spdif_formats.is_empty() {
                init.set_option("audio-spdif", config.audio_spdif_formats.as_str())?;
            }
            if !config.audio_device.is_empty() {
                init.set_option("audio-device", config.audio_device.as_str())?;
            }
            if !config.audio_channels.is_empty() && config.audio_channels != "auto-safe" {
                init.set_option("audio-channels", config.audio_channels.as_str())?;
            }
            // cache-secs is a CEILING: mpv's default is ~3.6M s, so demuxer-max-bytes below is
            // what binds in practice (mpv manual: readahead "will usually be limited by
            // --demuxer-max-bytes"). The two are separate Settings rows.
            if config.cache_secs > 0 {
                init.set_option("cache-secs", format!("{}", config.cache_secs).as_str())?;
            }
            // demuxer-max-bytes: the real readahead byte ceiling (mpv default 150 MiB) — what
            // decides how long an outage is absorbed at a given bitrate. 0 = the row's
            // "Unlimited": a fixed, never-hit ceiling (not mpv's 150 MiB, the smallest value on
            // the row), so cache_secs alone governs.
            let cache_max_mb = if config.cache_max_mb > 0 {
                config.cache_max_mb
            } else {
                UNLIMITED_CACHE_MB
            };
            init.set_option("demuxer-max-bytes", format!("{}MiB", cache_max_mb).as_str())?;
            // Explicit ffmpeg HTTP reconnect options (stream-lavf-o) instead of
            // mpv/ffmpeg's undocumented defaults, which stopped reconnecting after a 503 + failed
            // seek although the server was back ~17 s later. Fjord only plays http(s) URLs, so
            // they always apply — but not to a music server's live stream (audio_stream).
            init.set_option("ytdl", if config.ytdl { "yes" } else { "no" })?;
            if config.audio_stream {
                init.set_option("vid", "no")?;
                init.set_option("prefetch-playlist", "yes")?;
                // mpv's default for everything from the network, said out loud: without it a local
                // test sound is read 1 s ahead, and `received` takes that pause for the song's end.
                init.set_option("cache", "yes")?;
            } else {
                init.set_option(
                    "stream-lavf-o",
                    "reconnect=1,reconnect_streamed=1,reconnect_delay_max=30",
                )?;
            }
            if let Some(pos) = config.start_position_secs
                && pos > 0.0
            {
                init.set_option("start", format!("{:.3}", pos).as_str())?;
            }
            // Subtitle appearance — scale/pos are safe to always set (1.0/100
            // are mpv's own defaults). ass-override/color/background are only
            // set when non-default, since even a "looks like default" value
            // engages mpv's override machinery for ASS-styled subtitles.
            init.set_option("sub-scale", format!("{:.2}", config.sub_scale).as_str())?;
            init.set_option("sub-pos", format!("{}", config.sub_pos).as_str())?;
            if !config.sub_respect_ass_styling {
                init.set_option("sub-ass-override", "force")?;
            }
            if !config.sub_color.is_empty() {
                init.set_option("sub-color", config.sub_color.as_str())?;
            }
            if let Some(color) = sub_back_color(config.sub_background_pct) {
                init.set_option("sub-back-color", color.as_str())?;
                init.set_option("sub-border-style", "background-box")?;
            }
            if let Some(fmt) = &config.ytdl_format {
                init.set_option("ytdl-format", fmt.as_str())?;
            }
            Ok(())
        })
        .map_err(|e| anyhow::anyhow!("mpv init failed: {}", e))?;

        for (id, (name, format)) in (1..).zip(OBSERVED) {
            mpv.event_context_mut()
                .observe_property(name, *format, id)
                .map_err(|e| anyhow::anyhow!("observe {name}: {e}"))?;
        }
        if config.audio_stream {
            mpv.event_context_mut()
                .observe_property("metadata", Format::String, METADATA_WATCH_ID)
                .map_err(|e| anyhow::anyhow!("observe metadata: {e}"))?;
        }

        // Forward mpv's OWN internal log at warn and above (hwdec/vo/decoder failures that
        // never become an Event) — the "why" behind e.g. a video that never initialized.
        // mpv filters below warn itself, whatever Fjord's log level. See poll()'s
        // Event::LogMessage arm.
        let min_level = std::ffi::CString::new("warn").unwrap();
        let rc = unsafe { sys::mpv_request_log_messages(mpv.ctx.as_ptr(), min_level.as_ptr()) };
        if rc < 0 {
            warn!("mpv_request_log_messages failed: {}", rc);
        }

        // Deliberately does NOT call playlist_load_files here — see load()'s
        // own doc comment for why the actual loadfile is deferred to a
        // separate call the caller makes only once Fjord's own render
        // context has been created and attached to this mpv core.
        let startup_log_suffix = format!(
            "[hwdec={}, vf={:?}, video-sync={}, opengl-early-flush={}, video-latency-hacks={}, dither-depth={}, audio-device={:?}, audio-channels={}, ytdl-format={:?}]",
            config.hwdec,
            config.vf,
            config.video_sync,
            config.opengl_early_flush,
            config.video_latency_hacks,
            if config.dither_off { "no" } else { "auto" },
            config.audio_device,
            config.audio_channels,
            config.ytdl_format,
        );
        Ok(Player {
            pending_appends: 0,
            mpv,
            vf_auto: config.vf == "auto",
            saw_video_reconfig: false,
            file_loaded_at: None,
            startup_log_suffix,
            resume_secs: config.start_position_secs,
            reported: Reported::default(),
            stats_watched: false,
            display_fps: 0.0,
            retire_started: None,
            fsr_pending: config.fsr_shaders.clone(),
        })
    }

    /// Issues the actual `loadfile` for `url`. Called by the caller, once Fjord's
    /// `mpv_render_context` exists and is attached — from fjord-app's
    /// `wire_rendering_notifier` (`BeforeRendering`), the only call site.
    ///
    /// Why: `vo=libmpv` initializes video output as soon as the first frame needs it,
    /// which can be before Slint's GL thread has run `BeforeRendering` and created the
    /// context. Without a context that VO init fails ("No render context set.") and is
    /// never retried — audio plays, the screen stays black for that mpv instance. Loading
    /// only after `MpvRenderCtx::new()` succeeded, on that same GL thread, makes the order
    /// a guarantee instead of a race.
    pub fn load(&self, url: &str) -> Result<()> {
        self.command(&["loadfile", url, "replace"])?;

        if let Some(pos) = self.resume_secs {
            info!(
                "resuming from {:.0}s ({:.0}m {:.0}s)",
                pos,
                pos / 60.0,
                pos % 60.0
            );
        }
        info!(
            "mpv player started: {} {}",
            redact_api_key(url),
            self.startup_log_suffix
        );
        Ok(())
    }

    /// A command with its arguments exactly as they are — for anything that comes from a server.
    /// libmpv2's own `command` and `playlist_load_files` join them into one line of mpv's command
    /// language, where a `"` or `;` in an address starts another command (`run` starts programs).
    fn command(&self, args: &[&str]) -> Result<()> {
        let owned = args
            .iter()
            .map(|a| CString::new(*a))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut list: Vec<_> = owned.iter().map(|a| a.as_ptr()).collect();
        list.push(std::ptr::null());
        // SAFETY: the handle is valid for as long as `self`; `list` ends with a null and points into
        // `owned`, which outlives the call.
        let rc = unsafe { sys::mpv_command(self.mpv.ctx.as_ptr(), list.as_mut_ptr()) };
        anyhow::ensure!(
            rc >= 0,
            "{} failed: mpv error {rc}",
            args.first().unwrap_or(&"")
        );
        Ok(())
    }

    /// Queue the next file into mpv's internal playlist. mpv's gapless-audio
    /// (default `weak`) then transitions seamlessly when the current file ends;
    /// poll() reports `TrackChanged` instead of `Finished`.
    pub fn append_gapless(&mut self, url: &str) -> anyhow::Result<()> {
        self.command(&["loadfile", url, "append"])?;
        self.pending_appends += 1;
        Ok(())
    }

    /// Drop the queued gapless entry (the upcoming order changed — shuffle,
    /// repeat, queue edits). Entry 0 is the playing file; pending ones follow.
    pub fn cancel_pending(&mut self) {
        if self.pending_appends > 0 {
            // mpv's demux/decode thread may already have advanced into the appended entry
            // (shuffle/repeat toggled as a track ends): if playlist-pos isn't 0, entry 1 is
            // already playing — removing it would cut off live audio. Nothing to cancel then; the
            // next poll() sees a normal EndFile/TrackChanged.
            let already_active = self.mpv.get_property::<i64>("playlist-pos").unwrap_or(0) != 0;
            if !already_active {
                let _ = self.mpv.command("playlist-remove", &["1"]);
            }
            self.pending_appends -= 1;
        }
    }

    /// Raw mpv handle for `MpvRenderCtx::new`.  Valid for the lifetime of this
    /// `Player` — do not store it beyond that.
    pub fn raw_handle_ptr(&self) -> *mut sys::mpv_handle {
        self.mpv.ctx.as_ptr()
    }

    /// Drain all pending mpv events without blocking.  Call every frame from a
    /// Slint timer.  Returns `Finished` when the file ends or mpv shuts down.
    pub fn poll(&mut self) -> PollResult {
        self.reported.audio_opened_now = false;
        loop {
            match self.mpv.event_context_mut().wait_event(0.0) {
                Some(Ok(Event::Shutdown)) => {
                    info!("mpv: shutdown");
                    return PollResult::Finished;
                }
                Some(Ok(Event::PropertyChange { name, change, .. })) => {
                    self.reported.apply(name, &change);
                    self.apply_fsr();
                }
                // set_volume/set_mute's async replies — failures arrive as Err below.
                Some(Ok(Event::SetPropertyReply(_))) => {}
                Some(Ok(Event::StartFile)) => {
                    self.reported.clear_file();
                    debug!("mpv event: StartFile");
                }
                Some(Ok(Event::EndFile(reason))) => {
                    self.reported.clear_file();
                    if self.pending_appends > 0 {
                        self.pending_appends -= 1;
                        if reason == mpv_end_file_reason::Eof {
                            // Current file ended cleanly and a gapless-appended
                            // entry follows — mpv keeps playing without a gap.
                            info!("mpv: end-of-file ({:?}) — gapless transition", reason);
                            return PollResult::TrackChanged;
                        }
                        // The file ended abnormally with an append still queued: mpv may never have started
                        // it, so don't report a transition (a phantom "now playing" with no audio) — drop the
                        // queued entry.
                        warn!(
                            "mpv: end-of-file ({:?}) with a pending gapless append — discarding it",
                            reason
                        );
                        let _ = self.mpv.command("playlist-remove", &["1"]);
                    }
                    info!("mpv: end-of-file ({:?})", reason);
                    return PollResult::Finished;
                }
                Some(Ok(Event::VideoReconfig)) => {
                    self.saw_video_reconfig = true;
                    self.reported
                        .video_reconfig_at
                        .get_or_insert_with(std::time::Instant::now);
                    debug!("mpv event: VideoReconfig");
                }
                Some(Ok(Event::FileLoaded)) => {
                    if self.file_loaded_at.is_none() {
                        self.file_loaded_at = Some(std::time::Instant::now());
                    }
                    debug!("mpv event: FileLoaded");
                }
                // mpv's own internal log (requested at "warn" in Player::new) — hwdec init failures,
                // vo errors.
                Some(Ok(Event::LogMessage {
                    prefix,
                    level,
                    text,
                    ..
                })) => {
                    self.reported.log(prefix, text);
                    let retrying = self.reported.audio_failure.is_some_and(|f| f.retries > 2);
                    // mpv can quote the stream URL (ApiKey=…) in its messages.
                    let msg =
                        redact_api_key(&format!("mpv[{}] {}: {}", prefix, level, text.trim_end()));
                    match level {
                        // The same lines again with every retry.
                        _ if retrying && prefix.starts_with("ao") => debug!("{}", msg),
                        "fatal" | "error" => error!("{}", msg),
                        // ffmpeg repeats this for every frame of some Dolby Vision
                        // files (836 lines in one HTPC session) — harmless, and it
                        // buried every other warning in fjord.log.
                        _ if text.contains("Multiple Dolby Vision RPUs") => debug!("{}", msg),
                        _ => warn!("{}", msg),
                    }
                }
                Some(Ok(ev)) => {
                    debug!("mpv event: {:?}", ev);
                }
                // A file that fails to open/play ends with an END_FILE carrying an mpv error code,
                // which libmpv2 returns as Err(Raw(code)), not Ok(EndFile) (libmpv2 events.rs).
                // Ignoring it left a black player forever. Only mpv's END_FILE codes (-13
                // LOADING_FAILED … -20 GENERIC) count; other errors stay transient.
                Some(Err(libmpv2::Error::Raw(code))) if (-20..=-13).contains(&code) => {
                    if self.pending_appends > 0 {
                        // Same as an abnormal EndFile above (CR11-11): don't
                        // let a queued gapless entry surface as a phantom track.
                        self.pending_appends -= 1;
                        let _ = self.mpv.command("playlist-remove", &["1"]);
                    }
                    warn!("mpv: file failed to open/play (mpv error {code})");
                    return PollResult::Failed(code);
                }
                // Transient error events (e.g. property errors) must not tear down
                // playback — only Shutdown/EndFile end it (CR10-15).
                Some(Err(e)) => {
                    warn!("mpv error event (ignored): {:?}", e);
                }
                None => return PollResult::Running,
            }
        }
    }

    /// Playback state as of the last `poll` — never waits for mpv's core (see `Observed`). For
    /// the per-tick reads; right after a command of its own (a seek, a pause) a caller that
    /// needs the new value at once uses the direct getters instead.
    pub fn observed(&self) -> Observed {
        self.reported.observed
    }

    /// The video's format once mpv has reported it after this file's VideoReconfig (it sends
    /// the event first and the format right after — acting at the bare event read an empty
    /// gamma, i.e. SDR); after VIDEO_INFO_GRACE whatever arrived. None before that.
    pub fn video_info(&self) -> Option<VideoInfo> {
        let r = &self.reported;
        let at = r.video_reconfig_at?;
        (!r.video.gamma.is_empty() || at.elapsed() >= VIDEO_INFO_GRACE).then(|| r.video.clone())
    }

    /// All tracks as mpv last reported them (empty until it has parsed the file).
    pub fn tracks(&self) -> Vec<TrackInfo> {
        self.reported.tracks.clone()
    }

    /// (start seconds, title) per chapter, as mpv last reported them.
    pub fn chapters(&self) -> Vec<(f64, String)> {
        self.reported.chapters.clone()
    }

    /// What the stream itself says it plays (only with `PlayerConfig::audio_stream`).
    pub fn stream_title(&self) -> Option<&str> {
        self.reported.stream_title.as_deref()
    }

    /// Settings' Upscaler = FSR: once mpv reports the video's gamma, load the matching shader copy
    /// (FSR_PQ 1 for PQ/HDR) — asynchronously, mpv reloads its shaders itself. Once per player.
    fn apply_fsr(&mut self) {
        if self.fsr_pending.is_none() || self.reported.video.gamma.is_empty() {
            return;
        }
        let Some((sdr, pq)) = self.fsr_pending.take() else {
            return;
        };
        let hdr = self.reported.video.gamma == "pq";
        info!("upscaler: FSR 1 ({})", if hdr { "HDR copy" } else { "SDR" });
        self.set_async_str("glsl-shaders", if hdr { &pq } else { &sdr });
    }

    /// `set_async` for a string value (MPV_FORMAT_STRING takes a `char*` by pointer).
    fn set_async_str(&self, name: &str, value: &str) {
        let Ok(value_c) = std::ffi::CString::new(value) else {
            return;
        };
        self.set_async(name, sys::mpv_format_MPV_FORMAT_STRING, value_c.as_ptr());
    }

    /// Queue a property change and return at once — unlike set_property, it never waits for
    /// mpv's core, so it's safe on the render thread (client.h). A failure comes back later as
    /// an error event (poll logs it).
    fn set_async<T>(&self, name: &str, format: sys::mpv_format, mut value: T) {
        let Ok(name_c) = std::ffi::CString::new(name) else {
            return;
        };
        // SAFETY: the handle is valid for as long as `self`; mpv copies the value before
        // returning (mpv_set_property_async), so a pointer to the local is enough.
        let rc = unsafe {
            sys::mpv_set_property_async(
                self.mpv.ctx.as_ptr(),
                0,
                name_c.as_ptr(),
                format,
                (&mut value as *mut T).cast::<c_void>(),
            )
        };
        if rc < 0 {
            warn!("set {name} (async) failed: {rc}");
        }
    }

    /// The stats overlay's values as last reported — never waits for mpv's core. Fresh only
    /// while `watch_stats(true)`: the overlay's own properties are observed only then (the
    /// shared ones — sizes, frame counts, sync — always).
    pub fn stats(&self) -> StatsData {
        self.reported.stats.clone()
    }

    /// Observe what the stats overlay needs beyond OBSERVED while it's open, and stop when it
    /// closes (one unobserve: they share STATS_WATCH_ID). mpv re-reads several of them every
    /// frame, so not always. Cheap to call every tick: only a change does anything.
    pub fn watch_stats(&mut self, on: bool) {
        if on == self.stats_watched {
            return;
        }
        self.stats_watched = on;
        let events = self.mpv.event_context_mut();
        if on {
            for (name, format) in STATS_OBSERVED {
                if let Err(e) = events.observe_property(name, *format, STATS_WATCH_ID) {
                    warn!("stats: observe {name}: {e}");
                }
            }
        } else {
            match events.unobserve_property(STATS_WATCH_ID) {
                // mpv returns how many properties it removed; libmpv2 calls any non-zero an error.
                Ok(()) | Err(libmpv2::Error::Raw(0..)) => {}
                Err(e) => warn!("stats: unobserve: {e}"),
            }
        }
        debug!(
            "stats: overlay values {}",
            if on { "observed" } else { "no longer observed" }
        );
    }

    /// Returns (frame-drop-count, decoder-frame-drop-count). Two IPC reads.
    /// Used for stop-time logging and periodic in-session log lines.
    pub fn get_drop_counts(&self) -> (i64, i64) {
        let dropped = self
            .mpv
            .get_property::<i64>("frame-drop-count")
            .unwrap_or(0);
        let decoder_dropped = self
            .mpv
            .get_property::<i64>("decoder-frame-drop-count")
            .unwrap_or(0);
        (dropped, decoder_dropped)
    }

    /// True once this instance's mpv core has fired at least one VideoReconfig
    /// event — used to detect a video item whose video track is selected but
    /// never actually initializes (see `saw_video_reconfig`'s doc comment).
    pub fn has_seen_video_reconfig(&self) -> bool {
        self.saw_video_reconfig
    }

    /// When mpv finished opening the first file for this instance (its first
    /// FileLoaded event), or `None` while it's still opening. Position,
    /// duration, chapters and tracks are only meaningful after this.
    pub fn file_loaded_at(&self) -> Option<std::time::Instant> {
        self.file_loaded_at
    }

    /// Track preferences for the NEXT file, set before it loads: mpv then enables the
    /// right subtitle/audio tracks from the first byte. Switching a track after reading
    /// starts makes mpv drop and re-read its read-ahead (a ~1 s stop mid-film, slower
    /// start-ups on high-bitrate 4K). `slang`/`alang`: language codes in priority order
    /// (2- and 3-letter codes match each other); `subs` false = no subtitles.
    pub fn set_track_preferences(&self, slang: &[String], alang: &[String], subs: bool) {
        for (prop, value) in [("slang", slang.join(",")), ("alang", alang.join(","))] {
            if let Err(e) = self.mpv.set_property(prop, value.as_str()) {
                warn!("set_track_preferences: {prop}={value:?} failed: {e}");
            }
        }
        if let Err(e) = self
            .mpv
            .set_property("sid", if subs { "auto" } else { "no" })
        {
            warn!("set_track_preferences: sid failed: {e}");
        }
        debug!("track preferences: slang={slang:?} alang={alang:?} subs={subs}");
    }

    /// The active decoder line, from what mpv reported (never waits for the core).
    pub fn log_decoder_info(&self) {
        let v = &self.reported.video;
        let (w, h, fps) = v.dimensions();
        info!(
            "active decoder: hwdec-current={:?}, codec={}, {}x{} {:.2}fps, video-sync={}",
            v.hwdec_current, v.codec, w, h, fps, v.video_sync,
        );
    }

    /// If vf=auto was requested, detect the active decoder + input pixel format
    /// and apply the appropriate tight-packed format filter at runtime.
    /// Called ~2 s after playback starts once the decoder is confirmed active.
    pub fn apply_auto_vf(&self) {
        if !self.vf_auto {
            return;
        }

        // Reported values (VideoInfo) — the decision never waits for the core. The `vf set`
        // itself stays a direct command: an async reply's error can't be told apart from a
        // file that failed to open (poll's END_FILE codes).
        let hwdec = self.reported.video.hwdec_current.clone();
        let pix_fmt = self.reported.video.pixelformat.clone();

        if !hwdec.contains("nvdec") {
            info!("auto vf: no filter needed (hwdec={})", hwdec);
            return;
        }

        // Apply the real stride fix (yuv420p/yuv420p10le, by bit depth) for any nvdec mode:
        // nv12/p010 would be NVDEC's own output format again, i.e. no fix at all.
        let is_high_bit = pix_fmt.contains("p010")
            || pix_fmt.contains("10le")
            || pix_fmt.contains("10be")
            || pix_fmt.contains("16");

        let fmt = if is_high_bit {
            "format=yuv420p10le"
        } else {
            "format=yuv420p"
        };

        match self.mpv.command("vf", &["set", fmt]) {
            Ok(_) => info!(
                "auto vf: applied {} (hwdec={}, input={})",
                fmt, hwdec, pix_fmt
            ),
            Err(e) => warn!("auto vf: failed to apply {}: {:#}", fmt, e),
        }
    }

    pub fn toggle_pause(&self) {
        let paused: bool = self.mpv.get_property("pause").unwrap_or(false);
        if paused {
            self.mpv.unpause().ok();
        } else {
            self.mpv.pause().ok();
        }
    }
    /// Set the pause state unconditionally (no read-then-write race).
    pub fn set_paused(&self, paused: bool) {
        if let Err(e) = self.mpv.set_property("pause", paused) {
            warn!("set_paused({}) failed: {}", paused, e);
        }
    }
    pub fn is_paused(&self) -> bool {
        self.mpv.get_property("pause").unwrap_or(false)
    }
    pub fn seek_forward(&self, secs: f64) {
        self.mpv.seek_forward(secs).ok();
    }
    pub fn seek_backward(&self, secs: f64) {
        self.mpv.seek_backward(secs).ok();
    }
    pub fn stop(&self) {
        self.mpv.command("quit", &[]).ok();
    }

    /// Start shutting this player down without waiting: an asynchronous `stop`, so mpv's core
    /// tears down the decoder and the video output on its own threads. Freeing the render
    /// context while the video still runs makes mpv do that teardown while the caller waits —
    /// 200+ ms on the UI thread at every switch (HTPC, 2026-11-09). Poll `retire_done`, then
    /// drop the render context, then the player.
    pub fn begin_retire(&mut self) {
        self.retire_started = Some(std::time::Instant::now());
        let mut args = [c"stop".as_ptr(), std::ptr::null()];
        // SAFETY: the handle is valid for as long as `self`; mpv copies the arguments before
        // mpv_command_async returns.
        let rc = unsafe { sys::mpv_command_async(self.mpv.ctx.as_ptr(), 0, args.as_mut_ptr()) };
        if rc < 0 {
            warn!("stop (async) failed: {rc}");
        }
    }

    /// After `begin_retire`: true once mpv went idle (it announces idle only after its video
    /// chain and output are gone, so freeing the render context no longer waits) or RETIRE_CAP
    /// passed (e.g. nothing was loaded, so no idle comes). Drains this player's events.
    pub fn retire_done(&mut self) -> bool {
        let Some(started) = self.retire_started else {
            return false;
        };
        while let Some(event) = self.mpv.event_context_mut().wait_event(0.0) {
            match event {
                Ok(Event::Deprecated(e)) if e.event_id == sys::mpv_event_id_MPV_EVENT_IDLE => {
                    return true;
                }
                Ok(Event::Shutdown) => return true,
                _ => {}
            }
        }
        started.elapsed() >= RETIRE_CAP
    }

    /// Adjust volume by `delta` and return the resulting level (0–130).
    pub fn adjust_volume(&self, delta: f64) -> f64 {
        let s = format!("{}", delta);
        if let Err(e) = self.mpv.command("add", &["volume", &s]) {
            warn!("adjust_volume {} failed: {}", delta, e);
        }
        let vol = self.mpv.get_property::<f64>("volume").unwrap_or(100.0);
        debug!("volume adjusted by {} → {:.0}", delta, vol);
        vol
    }

    /// Read the current volume level (0–130) — a snapshot point for a caller
    /// that needs to ramp away from and back to it (the skip-fade audio
    /// effect's own `set_volume` calls), not for display (that path already
    /// goes through `adjust_volume`'s own return value).
    pub fn get_volume(&self) -> f64 {
        self.reported.observed.volume.unwrap_or(100.0)
    }

    /// Set volume to an absolute level (0–130) — distinct from
    /// `adjust_volume`'s relative `add`, since a per-tick ramp needs to set
    /// an exact interpolated value each tick rather than nudge by a delta.
    /// Has no audible effect on SPDIF passthrough audio, for the same
    /// reason `adjust_volume` is already skipped there elsewhere in this
    /// app: touching sample values on a raw compressed bitstream would
    /// corrupt the encoded frames, so mpv's own volume filter doesn't apply.
    ///
    /// Async: the skip fade calls it every tick, around a seek that keeps mpv's core busy.
    pub fn set_volume(&self, vol: f64) {
        self.set_async("volume", sys::mpv_format_MPV_FORMAT_DOUBLE, vol);
    }

    /// Set mute to an absolute state — distinct from `toggle_mute` (flips
    /// based on current state), since a caller driving a deterministic
    /// on/off window (the skip-fade audio effect's passthrough fallback,
    /// where volume can't be ramped at all — see `set_volume`'s own doc
    /// comment) needs the exact state it asks for regardless of whatever
    /// the user last set manually.
    /// Async, like set_volume.
    pub fn set_mute(&self, muted: bool) {
        self.set_async(
            "mute",
            sys::mpv_format_MPV_FORMAT_FLAG,
            std::os::raw::c_int::from(muted),
        );
    }

    /// Tell mpv the display's refresh rate (display-fps-override). Under vo=libmpv mpv can't
    /// find it out itself (vo_libmpv answers no VOCTRL_GET_DISPLAY_FPS), and without it the
    /// display-sync modes (video-sync=display-*) never switch on: vsync-ratio stays unreported
    /// and frames are timed by the audio clock, which drifts against the display's. mpv picks a
    /// change up at its next frame. Async, like set_volume (the tick calls it).
    pub fn set_display_fps(&mut self, hz: f64) {
        self.display_fps = hz;
        self.set_async(
            "display-fps-override",
            sys::mpv_format_MPV_FORMAT_DOUBLE,
            hz,
        );
    }

    /// The rate last given to set_display_fps (0.0 = never).
    pub fn display_fps(&self) -> f64 {
        self.display_fps
    }

    pub fn set_video_track(&self, id: i64) {
        if let Err(e) = self.mpv.set_property("vid", id) {
            warn!("set_video_track {} failed: {}", id, e);
        }
    }

    pub fn toggle_mute(&self) {
        let muted = self.mpv.get_property::<bool>("mute").unwrap_or(false);
        if let Err(e) = self.mpv.set_property("mute", !muted) {
            warn!("toggle_mute failed: {}", e);
        } else {
            debug!("mute → {}", !muted);
        }
    }

    pub fn get_position(&self) -> f64 {
        self.mpv.get_property::<f64>("time-pos").unwrap_or(0.0)
    }
    pub fn get_duration(&self) -> f64 {
        self.mpv.get_property::<f64>("duration").unwrap_or(0.0)
    }
    /// One-line snapshot of mpv's playback state for diagnosing start-up hiccups:
    /// position, core-idle (not actually playing), seeking, paused-for-cache, A/V sync,
    /// seconds demuxed ahead, dropped frames so far — from what mpv reported (Observed).
    pub fn startup_snapshot(&self) -> String {
        let o = &self.reported.observed;
        let yn = |b: bool| if b { "yes" } else { "no" };
        format!(
            "pos={:.3} core-idle={} seeking={} paused-for-cache={} avsync={} cache-ahead={:.3}s drops={}/{}",
            o.time_pos,
            yn(o.core_idle),
            yn(o.seeking),
            yn(o.paused_for_cache),
            o.avsync
                .map_or_else(|| "-".to_string(), |v| format!("{v:.3}")),
            o.cache_secs,
            o.frame_drops,
            o.decoder_drops,
        )
    }
    pub fn seek_to(&self, secs: f64) {
        if let Err(e) = self.mpv.set_property("time-pos", secs) {
            warn!("seek_to {:.1}s failed: {}", secs, e);
        }
    }

    /// Apply subtitle appearance to the running instance — the live-update
    /// counterpart to PlayerConfig's construction-time application, so a
    /// Settings change takes effect immediately instead of waiting for the
    /// next file. Same conditional-apply rules as `Player::new`'s initializer.
    pub fn set_sub_style(
        &self,
        scale: f64,
        pos: i64,
        respect_ass_styling: bool,
        color: &str,
        background_pct: u32,
    ) {
        if let Err(e) = self.mpv.set_property("sub-scale", scale) {
            warn!("set_sub_style: sub-scale failed: {}", e);
        }
        if let Err(e) = self.mpv.set_property("sub-pos", pos) {
            warn!("set_sub_style: sub-pos failed: {}", e);
        }
        if !respect_ass_styling && let Err(e) = self.mpv.set_property("sub-ass-override", "force") {
            warn!("set_sub_style: sub-ass-override failed: {}", e);
        }
        if !color.is_empty()
            && let Err(e) = self.mpv.set_property("sub-color", color)
        {
            warn!("set_sub_style: sub-color failed: {}", e);
        }
        // Off goes back to mpv's default style live (before, turning the box off left it up
        // until the next video).
        let border = match sub_back_color(background_pct) {
            Some(back) => {
                if let Err(e) = self.mpv.set_property("sub-back-color", back.as_str()) {
                    warn!("set_sub_style: sub-back-color failed: {}", e);
                }
                "background-box"
            }
            None => "outline-and-shadow",
        };
        if let Err(e) = self.mpv.set_property("sub-border-style", border) {
            warn!("set_sub_style: sub-border-style failed: {}", e);
        }
    }

    /// HDR Stage 4: make mpv emit real PQ/BT.2020 values instead of its
    /// `--target-trc=auto`/`--target-prim=auto` defaults, which tone-map HDR/wide-gamut
    /// sources to gamma-2.2/BT.709. Called once per item, only after Stage 3's Wayland
    /// negotiation for THIS item is confirmed `Active` (wire_mpv_timer) — PQ values on a
    /// surface the compositor still treats as sRGB would look badly wrong.
    ///
    /// `target-peak` stays `auto`: through the render API mpv can't learn the display's
    /// peak; the compositor knows it (Stage 3 tells it the file's mastering luminance /
    /// CLL / FALL), so mpv encodes the source faithfully and the compositor adapts.
    ///
    /// Live-settable: target-trc/-prim are gl_video_conf options re-read at the start of
    /// every gl_video_render_frame() (mpv video/out/gpu/video.c), so it applies from the
    /// next frame. No revert needed — every item gets a fresh mpv core (`Player::new`).
    pub fn apply_hdr_output(&self) {
        if let Err(e) = self.mpv.set_property("target-trc", "pq") {
            warn!("apply_hdr_output: target-trc failed: {}", e);
        }
        if let Err(e) = self.mpv.set_property("target-prim", "bt.2020") {
            warn!("apply_hdr_output: target-prim failed: {}", e);
        }
    }

    pub fn set_sub_track(&self, id: i64) {
        if let Err(e) = self.mpv.set_property("sid", id) {
            warn!("set_sub_track {} failed: {}", id, e);
        }
    }
    pub fn set_audio_track(&self, id: i64) {
        if let Err(e) = self.mpv.set_property("aid", id) {
            warn!("set_audio_track {} failed: {}", id, e);
        }
    }

    /// The sound output couldn't be opened and still isn't (None = fine, or not tried yet).
    pub fn audio_failure(&self) -> Option<AudioFailure> {
        self.reported.audio_failure
    }

    /// The next step of trying a failed sound output again: the audio track off, then on (see
    /// `AudioRetry`). Only with a picture: a file without any selected track ends.
    pub fn retry_audio_output(&mut self) {
        let track = self.reported.audio_track;
        let Some(f) = self.reported.audio_failure.as_mut() else {
            return;
        };
        let aid = match f.step {
            AudioRetry::Failed => {
                f.step = AudioRetry::Off;
                "no".to_string()
            }
            AudioRetry::Off => {
                f.step = AudioRetry::Trying;
                f.retries += 1;
                track.map_or("auto".into(), |id| id.to_string())
            }
            AudioRetry::Trying => return,
        };
        f.at = std::time::Instant::now();
        self.set_async_str("aid", &aid);
    }

    /// Step to the next (delta=1) or previous (delta=-1) chapter.
    pub fn chapter_step(&self, delta: i64) {
        let s = delta.to_string();
        if let Err(e) = self.mpv.command("add", &["chapter", &s]) {
            warn!("chapter_step {} failed: {}", delta, e);
        }
    }

    /// Nudge subtitle delay by `delta_ms` milliseconds and return the new value in seconds.
    pub fn adjust_sub_delay(&self, delta_ms: i64) -> f64 {
        let s = format!("{}", delta_ms as f64 / 1000.0);
        if let Err(e) = self.mpv.command("add", &["sub-delay", &s]) {
            warn!("adjust_sub_delay {} ms failed: {}", delta_ms, e);
        }
        self.mpv.get_property::<f64>("sub-delay").unwrap_or(0.0)
    }

    /// Nudge audio delay by `delta_ms` milliseconds and return the new value in seconds.
    pub fn adjust_audio_delay(&self, delta_ms: i64) -> f64 {
        let s = format!("{}", delta_ms as f64 / 1000.0);
        if let Err(e) = self.mpv.command("add", &["audio-delay", &s]) {
            warn!("adjust_audio_delay {} ms failed: {}", delta_ms, e);
        }
        self.mpv.get_property::<f64>("audio-delay").unwrap_or(0.0)
    }
}

// ── TrackInfo ─────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Default)]
pub struct TrackInfo {
    pub id: i64,
    pub track_type: String,
    pub title: String,
    pub lang: String,
    pub selected: bool,
    pub codec: String,
    /// mpv's codec-profile, e.g. "DTS-HD MA" for a dts track ("" when none).
    pub codec_profile: String,
    pub external_filename: String,
    pub forced: bool,
    pub hearing_impaired: bool,
    /// Audio description (mpv's visual-impaired flag).
    pub visual_impaired: bool,
    /// The file marks it as the default track.
    pub default: bool,
    /// Audio: demux-channel-count (0 = unknown) and demux-channels' layout ("5.1(side)").
    pub channel_count: i64,
    pub channels: String,
}

// ── MpvRenderCtx ─────────────────────────────────────────────────────────────

/// Wraps `mpv_render_context` for OpenGL rendering via the mpv render API.
///
/// Drop ordering: always drop `MpvRenderCtx` **before** dropping `Player`.
/// mpv docs: `mpv_render_context_free` must be called before `mpv_terminate_destroy`.
pub struct MpvRenderCtx {
    ctx: *mut sys::mpv_render_context,
    // Heap-allocated closure called by mpv when a new frame is ready.
    // Freed in Drop after mpv_render_context_free stops the callbacks.
    cb_data: *mut Box<dyn Fn() + Send + 'static>,
}

// We only ever use MpvRenderCtx on the main thread, but the cb_data pointer
// must be Send because the update callback is called from mpv's thread.
unsafe impl Send for MpvRenderCtx {}

impl MpvRenderCtx {
    /// Create the OpenGL render context.
    ///
    /// # Safety
    /// Must be called with the GL context **current** — i.e. from inside a
    /// Slint `BeforeRendering` notifier callback.  `handle` must be the raw
    /// pointer obtained from `Player::raw_handle_ptr()` and remain valid for
    /// the lifetime of the returned `MpvRenderCtx`.
    pub unsafe fn new(
        handle: *mut sys::mpv_handle,
        get_proc: &dyn Fn(&CStr) -> *const c_void,
    ) -> Result<Self> {
        // C trampoline: mpv calls this to resolve OpenGL function pointers.
        // `ctx` points to the `get_proc` reference on the stack — safe because
        // `mpv_render_context_create` is synchronous (all lookups happen before
        // it returns).
        unsafe extern "C" fn gpa(
            ctx: *mut c_void,
            name: *const std::os::raw::c_char,
        ) -> *mut c_void {
            // SAFETY: `ctx` is the `get_proc` reference passed below; `name` is a C string from mpv.
            unsafe {
                let f = &*(ctx as *const &dyn Fn(&CStr) -> *const c_void);
                f(CStr::from_ptr(name)) as *mut c_void
            }
        }

        let mut init_params = sys::mpv_opengl_init_params {
            get_proc_address: Some(gpa),
            get_proc_address_ctx: &get_proc as *const _ as *mut c_void,
        };

        let api_type = b"opengl\0";
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_API_TYPE,
                data: api_type.as_ptr() as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_INIT_PARAMS,
                data: &mut init_params as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: 0,
                data: std::ptr::null_mut(),
            },
        ];

        let mut ctx: *mut sys::mpv_render_context = std::ptr::null_mut();
        // SAFETY: GL context current and `handle` valid (this fn's contract);
        // `params` and `get_proc` outlive the synchronous call.
        let rc = unsafe { sys::mpv_render_context_create(&mut ctx, handle, params.as_mut_ptr()) };
        ensure!(rc == 0, "mpv_render_context_create failed (code {})", rc);
        ensure!(!ctx.is_null(), "mpv_render_context_create returned null");

        Ok(Self {
            ctx,
            cb_data: std::ptr::null_mut(),
        })
    }

    /// Render the current video frame into the given OpenGL FBO.
    /// `flip`: `true` for OpenGL's bottom-left origin.
    /// `internal_format`: the GL internal format the FBO's texture was allocated with
    /// (e.g. `gl::RGB10_A2 as i32`), or 0 if unknown — a hint mpv uses, so pass the real
    /// one (fjord-app's create_fbo can widen the FBO).
    /// `depth`: bits per component of what the frame finally lands in
    /// (MPV_RENDER_PARAM_DEPTH — mpv dithers to it); 0 leaves it out, which mpv takes as 8.
    pub fn render(
        &self,
        fbo: i32,
        w: i32,
        h: i32,
        flip: bool,
        internal_format: i32,
        depth: i32,
    ) -> Result<()> {
        let flip_i: i32 = flip as i32;
        let mut fbo_params = sys::mpv_opengl_fbo {
            fbo,
            w,
            h,
            internal_format,
        };
        let end = sys::mpv_render_param {
            type_: 0,
            data: std::ptr::null_mut(),
        };
        let mut params = [
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_OPENGL_FBO,
                data: &mut fbo_params as *mut _ as *mut c_void,
            },
            sys::mpv_render_param {
                type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_FLIP_Y,
                data: &flip_i as *const _ as *mut c_void,
            },
            if depth > 0 {
                sys::mpv_render_param {
                    type_: sys::mpv_render_param_type_MPV_RENDER_PARAM_DEPTH,
                    data: &depth as *const _ as *mut c_void,
                }
            } else {
                end
            },
            end,
        ];
        let rc = unsafe { sys::mpv_render_context_render(self.ctx, params.as_mut_ptr()) };
        ensure!(rc == 0, "mpv_render_context_render failed (code {})", rc);
        Ok(())
    }

    /// Inform mpv that the frame has been presented (vsync feedback).
    pub fn report_swap(&self) {
        unsafe {
            sys::mpv_render_context_report_swap(self.ctx);
        }
    }

    /// Set a callback invoked by mpv (from its internal thread) when a new
    /// video frame is ready to be rendered.  The callback must not call any
    /// mpv API — use `slint::invoke_from_event_loop` to queue work.
    pub fn set_update_callback<F: Fn() + Send + 'static>(&mut self, cb: F) {
        unsafe extern "C" fn trampoline(ctx: *mut c_void) {
            // SAFETY: `ctx` is the boxed callback set below, alive until it is replaced or dropped.
            unsafe {
                if ctx.is_null() {
                    return;
                }
                let f = &*(ctx as *const Box<dyn Fn() + Send + 'static>);
                f();
            }
        }

        // Drop existing callback first.
        // Safety (CR10-21): mpv invokes the update callback while holding the
        // render context's update_lock — the same mutex set_update_callback
        // takes (mpv render.c). So once the NULL-callback call returns, no
        // callback is in flight and none can start; freeing cb_data is safe.
        if !self.cb_data.is_null() {
            unsafe {
                sys::mpv_render_context_set_update_callback(self.ctx, None, std::ptr::null_mut());
                drop(Box::from_raw(self.cb_data));
            }
            self.cb_data = std::ptr::null_mut();
        }

        let boxed: Box<Box<dyn Fn() + Send + 'static>> = Box::new(Box::new(cb));
        self.cb_data = Box::into_raw(boxed);
        unsafe {
            sys::mpv_render_context_set_update_callback(
                self.ctx,
                Some(trampoline),
                self.cb_data as *mut c_void,
            );
        }
    }
}

impl Drop for MpvRenderCtx {
    fn drop(&mut self) {
        unsafe {
            // Clear callback so mpv stops touching cb_data, then free ctx.
            // Safety (CR10-21): the update callback runs under the same
            // update_lock this call takes, so after it returns no callback is
            // in flight — cb_data can be freed without a race.
            sys::mpv_render_context_set_update_callback(self.ctx, None, std::ptr::null_mut());
            sys::mpv_render_context_free(self.ctx);
            // cb_data is now safe to free.
            if !self.cb_data.is_null() {
                drop(Box::from_raw(self.cb_data));
            }
        }
    }
}

/// The subtitle box's color for an opacity in % — black, mpv's `#AARRGGBB`; `None` = no box.
/// 75 % is `#C0000000`, the one fixed box before the levels existed.
pub fn sub_back_color(pct: u32) -> Option<String> {
    (pct > 0).then(|| format!("#{:02X}000000", (pct * 256 / 100).min(255)))
}

#[cfg(test)]
mod tests {
    use super::{
        AudioRetry, Observed, Player, PlayerConfig, PollResult, PropertyData, Reported, StatsData,
        VideoInfo, parse_chapter_list, parse_stream_title, parse_track_list, redact_api_key,
        sub_back_color,
    };
    use std::time::{Duration, Instant};

    /// mpv 0.42's own lines when another program has the output.
    const BUSY: (&str, &str) = ("ao/alsa", "Playback open error: Device or resource busy\n");
    const NOT_OPENED: (&str, &str) = ("ao", "Failed to initialize audio driver 'alsa'\n");

    /// An address comes from a server: nothing in it may become a command of mpv's (`run` starts
    /// programs).
    #[test]
    fn an_address_is_never_a_command() {
        let config = PlayerConfig {
            audio_device: "null".into(),
            ..Default::default()
        };
        let mut p = Player::new(&config).unwrap();
        let volume = |p: &Player| p.mpv.get_property::<f64>("volume").unwrap();
        for url in [
            "http://127.0.0.1:1/a\" ; set volume 11 ; loadfile \"http://127.0.0.1:1/b",
            "http://127.0.0.1:1/a ; set volume 12 ; loadfile http://127.0.0.1:1/b",
        ] {
            let _ = p.load(url);
            assert_eq!(volume(&p), 100.0, "opened: {url}");
            let _ = p.append_gapless(url);
            assert_eq!(volume(&p), 100.0, "queued: {url}");
        }
    }

    /// mpv's own default would start yt-dlp with every address that doesn't open, token and all.
    #[test]
    fn only_a_trailer_goes_through_yt_dlp() {
        for ytdl in [false, true] {
            let config = PlayerConfig {
                audio_device: "null".into(),
                ytdl,
                ..Default::default()
            };
            let p = Player::new(&config).unwrap();
            assert_eq!(p.mpv.get_property::<bool>("ytdl").unwrap(), ytdl);
        }
    }

    #[test]
    fn a_sound_output_that_didnt_open_is_read_from_mpvs_log() {
        let mut r = Reported::default();
        r.log("ao/alsa", "Underrun\n");
        r.log("vd", "Failed to initialize audio driver 'alsa'\n");
        assert!(r.audio_failure.is_none());

        r.log(BUSY.0, BUSY.1);
        r.log(NOT_OPENED.0, NOT_OPENED.1);
        assert!(r.audio_failure.is_some_and(|f| f.busy && f.retries == 0));
        r.apply("audio-out-params/format", &PropertyData::Str("spdif-eac3"));
        assert!(r.audio_failure.is_none());

        // Passthrough refused, ordinary sound open at once: the log lines come last.
        r.log(NOT_OPENED.0, NOT_OPENED.1);
        assert!(r.audio_failure.is_none());

        // The next poll: this one is new.
        r.audio_opened_now = false;
        r.log(NOT_OPENED.0, NOT_OPENED.1);
        assert!(r.audio_failure.is_some_and(|f| !f.busy));
        r.clear_file();
        assert!(r.audio_failure.is_none());
    }

    #[test]
    fn the_audio_track_is_remembered_when_mpv_drops_it() {
        let mut r = Reported::default();
        let list = |selected: bool| {
            format!(
                r#"[{{"id":1,"type":"audio","selected":false}},{{"id":2,"type":"audio","selected":{selected}}}]"#
            )
        };
        r.apply("track-list", &PropertyData::Str(&list(true)));
        r.apply("track-list", &PropertyData::Str(&list(false)));
        assert_eq!(r.audio_track, Some(2));
        r.clear_file();
        assert_eq!(r.audio_track, None);
    }

    fn poll_until(p: &mut Player, secs: u64, what: &str, mut ok: impl FnMut(&Player) -> bool) {
        let t = Instant::now();
        while !ok(p) {
            assert!(t.elapsed() < Duration::from_secs(secs), "never: {what}");
            p.poll();
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// With the real mpv (no window, no sound hardware): the picture plays on although the sound
    /// output doesn't open. Also notices when a new mpv words its log lines differently.
    #[test]
    fn the_picture_plays_on_when_the_sound_output_doesnt_open() {
        let mut p = Player::new(&PlayerConfig {
            audio_device: "alsa/no-such-device".into(),
            hwdec: "no".into(),
            ..Default::default()
        })
        .unwrap();
        p.mpv.set_property("vo", "null").unwrap();
        p.load("av://lavfi:testsrc=size=64x64:rate=25:duration=30[out0];sine=duration=30[out1]")
            .unwrap();
        poll_until(&mut p, 20, "a failure", |p| p.audio_failure().is_some());
        let at = |p: &Player, step| p.audio_failure().is_some_and(|f| f.step == step);
        for n in 1..=3 {
            poll_until(&mut p, 20, "a failed try", |p| at(p, AudioRetry::Failed));
            p.retry_audio_output();
            assert!(at(&p, AudioRetry::Off));
            let from = p.observed().time_pos;
            poll_until(&mut p, 20, "the picture moving", |p| {
                p.observed().time_pos > from + 0.2
            });
            p.retry_audio_output();
            assert!(p.audio_failure().is_some_and(|f| f.retries == n));
        }
    }

    /// With the real mpv: a stream says when it's received to the end, and the next one follows it.
    #[test]
    fn a_received_stream_is_followed_by_the_next() {
        let mut p = Player::new(&PlayerConfig {
            audio_stream: true,
            cache_secs: 60,
            ..Default::default()
        })
        .unwrap();
        p.mpv.set_property("ao", "null").unwrap();
        p.set_paused(true);
        p.load("av://lavfi:sine=duration=2").unwrap();
        poll_until(&mut p, 20, "the file", |p| p.file_loaded_at().is_some());
        p.set_paused(false);
        poll_until(&mut p, 20, "the end of the stream", |p| {
            p.observed().received()
        });
        assert!(p.observed().time_pos < 2.0);
        p.append_gapless("av://lavfi:sine=duration=1").unwrap();
        let t = Instant::now();
        let mut results = Vec::new();
        while results.last() != Some(&PollResult::Finished) {
            assert!(t.elapsed() < Duration::from_secs(20), "{results:?}");
            match p.poll() {
                PollResult::Running => std::thread::sleep(Duration::from_millis(10)),
                other => results.push(other),
            }
        }
        assert_eq!(results, [PollResult::TrackChanged, PollResult::Finished]);
    }

    #[test]
    fn a_full_cache_is_not_the_end() {
        let at = |cache_idle, cache_secs| Observed {
            time_pos: 5.0,
            cache_idle,
            cache_secs,
            ..Default::default()
        };
        assert!(at(true, 8.0).received());
        assert!(!at(true, 60.0).received());
        assert!(!at(false, 8.0).received());
    }

    #[test]
    fn a_streams_title_is_found() {
        let title = |json: &str| parse_stream_title(json);
        assert_eq!(
            title(r#"{"icy-name":"A station","icy-title":"An artist - A song"}"#).as_deref(),
            Some("An artist - A song")
        );
        assert_eq!(
            title(r#"{"ICY-NAME":"A song","icy-title":" "}"#).as_deref(),
            Some("A song")
        );
        assert_eq!(title(r#"{"encoder":"x"}"#), None);
        assert_eq!(title(""), None);
    }

    #[test]
    fn lists_parse_from_mpvs_json() {
        // Shapes as libmpv prints them (checked against mpv with a generated mkv).
        let tracks = parse_track_list(
            r#"[{"id":1,"type":"video","selected":true,"codec":"hevc","forced":false},
                {"id":2,"type":"audio","lang":"swe","title":"Svenska","selected":false,"codec":"dts","codec-profile":"DTS-HD MA","default":true,"demux-channel-count":8,"demux-channels":"7.1"},
                {"id":1,"type":"sub","lang":"eng","external":true,"external-filename":"/x.srt","forced":true,"hearing-impaired":true}]"#,
        );
        assert_eq!(tracks.len(), 3);
        assert_eq!(
            (tracks[0].track_type.as_str(), tracks[0].selected),
            ("video", true)
        );
        assert_eq!(
            (tracks[1].lang.as_str(), tracks[1].title.as_str()),
            ("swe", "Svenska")
        );
        assert!(tracks[2].forced && tracks[2].hearing_impaired);
        assert_eq!(tracks[1].codec_profile, "DTS-HD MA");
        assert!(tracks[1].default && !tracks[0].default);
        assert_eq!(
            (tracks[1].channel_count, tracks[1].channels.as_str()),
            (8, "7.1")
        );
        assert_eq!(tracks[2].external_filename, "/x.srt");
        assert!(parse_track_list("not json").is_empty());
        assert_eq!(
            parse_chapter_list(
                r#"[{"title":"Intro","time":0.000000},{"title":"Main","time":1.500000}]"#
            ),
            vec![(0.0, "Intro".to_string()), (1.5, "Main".to_string())]
        );
    }

    #[test]
    fn video_info_from_reported_values() {
        let mut v = VideoInfo::default();
        v.apply("width", &PropertyData::Int64(3840));
        v.apply("height", &PropertyData::Int64(2160));
        v.apply("container-fps", &PropertyData::Double(23.976));
        assert_eq!(v.dimensions(), (3840, 2160, 23.976));
        v.apply("estimated-vf-fps", &PropertyData::Double(24.0));
        assert_eq!(v.dimensions().2, 24.0);
        v.apply("video-params/gamma", &PropertyData::Str("pq"));
        v.apply("video-params/primaries", &PropertyData::Str("bt.2020"));
        v.apply("video-params/max-cll", &PropertyData::Double(1000.0));
        let m = v.hdr_metadata();
        assert_eq!((m.gamma.as_str(), m.primaries.as_str()), ("pq", "bt.2020"));
        assert_eq!((m.max_cll, m.max_luma), (Some(1000.0), None));
    }

    #[test]
    fn stats_follow_change_events_and_keep_the_player_settings_per_file() {
        let mut s = StatsData::default();
        s.apply("width", &PropertyData::Int64(1920));
        // osd-dimensions: a 3840x2160 target with no bars → drawn 3840 wide.
        for (k, v) in [
            ("w", 3840),
            ("h", 2160),
            ("ml", 0),
            ("mr", 0),
            ("mt", 0),
            ("mb", 0),
        ] {
            s.apply(&format!("osd-dimensions/{k}"), &PropertyData::Int64(v));
        }
        assert_eq!((s.drawn_w, s.drawn_h), (3840, 2160));
        // A 4:3 video pillarboxed in it.
        s.apply("osd-dimensions/ml", &PropertyData::Int64(480));
        s.apply("osd-dimensions/mr", &PropertyData::Int64(480));
        assert_eq!(s.drawn_w, 2880);
        // display-fps unknown → mpv's estimate.
        s.apply("estimated-display-fps", &PropertyData::Double(59.94));
        assert_eq!(s.display_fps, 59.94);
        s.apply("display-fps", &PropertyData::Double(23.976));
        assert_eq!(s.display_fps, 23.976);
        s.apply("interpolation", &PropertyData::Flag(true));
        s.apply("glsl-shaders", &PropertyData::Str("/cache/fsr.glsl"));
        s.apply("frame-drop-count", &PropertyData::Int64(3));
        s.apply("no-such-property", &PropertyData::Int64(7));
        s.clear_file();
        assert_eq!((s.width, s.dropped_frames), (0, 0), "the file's values go");
        assert!(
            s.interpolation && s.glsl_shaders == "/cache/fsr.glsl",
            "settings stay"
        );
        assert_eq!(
            (s.drawn_w, s.display_fps),
            (2880, 23.976),
            "so do the window and display"
        );
    }

    #[test]
    fn observed_follows_change_events_and_clears_per_file() {
        let mut o = Observed::default();
        o.apply("time-pos", &PropertyData::Double(12.5));
        o.apply("duration", &PropertyData::Double(100.0));
        o.apply("pause", &PropertyData::Flag(true));
        o.apply("paused-for-cache", &PropertyData::Flag(true));
        o.apply("cache-buffering-state", &PropertyData::Int64(40));
        o.apply("demuxer-cache-duration", &PropertyData::Double(37.5));
        o.apply("audio-out-params/format", &PropertyData::Str("iec61937"));
        o.apply("time-pos", &PropertyData::Str("ignored: wrong format"));
        o.apply("volume", &PropertyData::Double(80.0));
        assert_eq!(o.volume, Some(80.0));
        o.volume = None;
        assert_eq!(
            o,
            Observed {
                time_pos: 12.5,
                duration: 100.0,
                paused: true,
                paused_for_cache: true,
                buffering_pct: 40,
                cache_secs: 37.5,
                passthrough: true,
                ..Observed::default()
            }
        );
        assert_eq!(o.buffer_end_fraction(), 0.5);
        o.clear_file();
        assert_eq!(
            o,
            Observed {
                paused: true,
                passthrough: true,
                ..Observed::default()
            }
        );
        assert_eq!(o.buffer_end_fraction(), 0.0);
    }

    #[test]
    fn subtitle_box_levels() {
        assert_eq!(sub_back_color(0), None);
        assert_eq!(sub_back_color(25).as_deref(), Some("#40000000"));
        assert_eq!(sub_back_color(50).as_deref(), Some("#80000000"));
        assert_eq!(sub_back_color(75).as_deref(), Some("#C0000000"));
        assert_eq!(sub_back_color(100).as_deref(), Some("#FF000000"));
    }

    #[test]
    fn redacts_the_token_wherever_it_sits() {
        // WebSocket URL: key in the middle, more query after it.
        assert_eq!(
            redact_api_key("ws://host/socket?api_key=abc123&deviceId=dev"),
            "ws://host/socket?api_key=REDACTED&deviceId=dev"
        );
        // Stream URL: key at the end; an error message quoting a URL.
        assert_eq!(
            redact_api_key(
                "Unable to connect to http://h/Videos/1/stream?static=true&api_key=abc123"
            ),
            "Unable to connect to http://h/Videos/1/stream?static=true&api_key=REDACTED"
        );
        assert_eq!(redact_api_key("no secrets here"), "no secrets here");
        // The current form (any case), and every occurrence in one mpv line.
        assert_eq!(
            redact_api_key("http://h/Videos/1/stream?static=true&ApiKey=abc123"),
            "http://h/Videos/1/stream?static=true&ApiKey=REDACTED"
        );
        assert_eq!(
            redact_api_key("a ?apikey=x&b=1 then ?API_KEY=y"),
            "a ?apikey=REDACTED&b=1 then ?API_KEY=REDACTED"
        );
    }
}
