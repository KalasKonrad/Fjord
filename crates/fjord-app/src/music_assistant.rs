// ── fjord-app · music_assistant.rs ───────────────────────────────────────────
//   Fjord as a player of Music Assistant (Settings → Integrations; off by default): the server picks the
//   songs and sends the sound, Fjord's own mpv plays it, the music bar shows it. The protocols are the
//   fjord-music-assistant crate's; here its commands meet the player. Jellyfin's own music is separate:
//   its queue stays as it is while the server's plays.
//   Session            VideoState.ma: the link, the stream that plays, the one after it, what's shown.
//                      playing() = `player` plays a stream; lingering() = between two songs
//   wire / close_dialog / shutdown  the address dialog (music_assistant.slint); start-up; quit
//   restart            the link, as Settings say (start-up, a changed setting)
//   link_config / identity / player_mac  settings → what the link needs; this machine's identity as a player
//   handle             one command from the server, on the UI thread: load, enqueue, stop, now_playing …
//   too_late           a song that was on its way when the user stopped the music isn't played
//   tick → after_tick  the 16 ms tick's part: what the player did, reported to the server (locked), and
//                      what follows from it (after the lock)
//   hold / play_on     the server stops a player that was paused for half a minute: the song stays as
//                      paused, and Play asks the server for the rest
//   linger             a song ended or the server stopped it: the music bar and the screen's inhibits stay
//                      for a moment, since the next song usually comes at once
//   dropped            tear_down_player: something else plays now, or the user stopped it → the server stops
//   shown              position and length in the song (a stream can start inside it)
//   button / seek_to / seek_by / shuffle / cycle_repeat / volume  the user's controls; true = it was
//                      the server's song, and the caller has nothing left to do
//   queue_entries      the queue panel's rows: the server's queue (ma_library/queue.rs), without an
//                      account there only the song that plays
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fjord_music_assistant::{
    Command, Link, LinkConfig, NowPlaying, Quality, Repeat, Report, Status,
};
use fjord_player::{Observed, Player, PollResult};
use slint::{ComponentHandle, Global, Rgba8Pixel, SharedPixelBuffer};
use tracing::{debug, error, info, warn};

use crate::config::{DeviceConfig, FjordState};
use crate::playback::{self, VideoState};
use crate::{AppState, MainWindow, show_toast};

/// Until the server says what plays.
const NO_TITLE: &str = "Music Assistant";
/// The port of an MPD server.
const MPD_PORT: u16 = 6600;
/// How long the music bar waits for the next song: after one that ended (the server hears of it, and
/// opens the next), and after the server stopped one (it does that before it starts another).
const LINGER_ENDED: Duration = Duration::from_secs(4);
const LINGER_STOPPED: Duration = Duration::from_millis(1500);
/// A song the server sent before it heard that the user stopped.
const STOP_SETTLES: Duration = Duration::from_secs(1);
/// Several presses of a seek key are one jump: the server opens a new stream for each.
const SEEK_SETTLES: Duration = Duration::from_millis(400);
/// How long mpv's length must be beyond what has arrived to be the song's: at the start they come one
/// after the other.
const LENGTH_SETTLES: Duration = Duration::from_secs(1);
/// A jump the server didn't make: show the real position again.
const SEEK_GIVES_UP: Duration = Duration::from_secs(4);

// ── Session ───────────────────────────────────────────────────────────────────
#[derive(Default)]
pub(crate) struct Session {
    link: Option<Link>,
    /// Counts links: a command of one that's gone comes too late.
    epoch: u64,
    stream: Option<Stream>,
    /// Appended to the player: it goes on with this one by itself.
    next: Option<(u64, String)>,
    linger_until: Option<Instant>,
    now: NowPlaying,
    cover: Option<SharedPixelBuffer<Rgba8Pixel>>,
    /// What's coming, as far as the profile's account there may know it.
    pub(crate) coming: Option<crate::ma_library::queue::Coming>,
    pub(crate) lyrics: crate::ma_library::lyrics::Lyrics,
    volume: Option<u8>,
    seek: Option<Seek>,
    stopped_here: Option<Instant>,
    /// The music bar and the queue controls show the server's state, not Jellyfin's.
    shown: bool,
    #[cfg(test)]
    reported: Vec<Report>,
}

struct Stream {
    id: u64,
    /// Plays as soon as it's open; else the server says when.
    autoplay: bool,
    ready: bool,
    started: bool,
    buffered: bool,
    paused: bool,
    /// The server stopped it while it was paused (`hold`).
    held: bool,
    /// Where in the song it starts.
    offset: f64,
    title: Option<String>,
    /// mpv's length is the stream's own, not just as far as it has come (`watch_length`).
    length_known: bool,
    longer_since: Option<Instant>,
}

impl Stream {
    fn new(id: u64, autoplay: bool, offset: f64) -> Self {
        Stream {
            id,
            autoplay,
            ready: false,
            started: false,
            buffered: false,
            paused: !autoplay,
            held: false,
            offset,
            title: None,
            length_known: false,
            longer_since: None,
        }
    }

    /// The length of a stream that doesn't say one grows with what arrives of it.
    fn watch_length(&mut self, o: &Observed) {
        let longer = o.cache_secs > 0.0 && o.duration > o.time_pos + o.cache_secs + 5.0;
        self.longer_since = longer.then(|| self.longer_since.unwrap_or_else(Instant::now));
        let settled = self
            .longer_since
            .is_some_and(|t| t.elapsed() >= LENGTH_SETTLES);
        self.length_known |= settled || o.received();
    }
}

/// A jump the user asked for.
#[derive(Clone, Copy)]
struct Seek {
    to: f64,
    /// Of the last key press, or of telling the server.
    at: Instant,
    sent: bool,
}

/// What `tick` leaves for after the lock.
#[derive(Debug, PartialEq)]
pub(crate) enum Step {
    /// The song is over, or couldn't be played.
    Ended { failed: bool },
    /// The next one was handed over, but the player had to give up the one before it.
    LoadNext { stream: u64, url: String },
    /// Nothing came after it.
    Idle,
    /// Something else plays, or nothing: the queue controls are Jellyfin's again.
    NotOurs,
}

impl Session {
    /// The player plays a stream of the server's.
    pub(crate) fn playing(&self) -> bool {
        self.stream.is_some()
    }

    /// Between two songs: no player, but the music bar stays.
    pub(crate) fn lingering(&self) -> bool {
        self.linger_until.is_some()
    }

    pub(crate) fn active(&self) -> bool {
        self.playing() || self.lingering()
    }

    fn report(&mut self, report: Report) {
        #[cfg(test)]
        self.reported.push(report.clone());
        if let Some(link) = &self.link {
            link.report(report);
        }
    }

    /// Whether the server takes `Next`, `PlayOn` and the like. (A test has no link, and reads what was
    /// reported.)
    fn can_control(&self) -> bool {
        self.link
            .as_ref()
            .map_or(cfg!(test), |link| link.can_control())
    }

    /// Forgets the stream without a word to the server.
    fn release(&mut self) {
        self.stream = None;
        self.next = None;
        self.linger_until = None;
        self.seek = None;
    }

    /// The player is torn down (`tear_down_player`). Unless that was this module's doing, the server
    /// must not go on with the next song.
    pub(crate) fn dropped(&mut self) {
        if self.active() {
            self.release();
            self.report(Report::StoppedHere);
            self.stopped_here = Some(Instant::now());
        }
    }

    /// Position and length in the song (0 = not known), None when it isn't the server's.
    /// MPD never says the length: then it's mpv's, once that is the song's.
    pub(crate) fn shown(&self, o: &Observed) -> Option<(f64, f64)> {
        let s = self.stream.as_ref()?;
        let duration = if self.now.stream == s.id && self.now.duration > 0.0 {
            self.now.duration
        } else if s.length_known {
            o.duration + s.offset
        } else {
            0.0
        };
        let position = match self.seek {
            Some(seek) => seek.to,
            None => o.time_pos + s.offset,
        };
        let position = if duration > 0.0 {
            position.min(duration)
        } else {
            position
        };
        Some((position, duration))
    }

    /// For the desktop (MPRIS): the album, and a track id of its own per stream.
    pub(crate) fn album_and_track_id(&self) -> Option<(String, String)> {
        let s = self.stream.as_ref()?;
        Some((self.now.album.clone(), format!("ma{}", s.id)))
    }
}

/// What every step here needs.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub window: slint::Weak<MainWindow>,
    pub video: Arc<Mutex<VideoState>>,
    pub state: Arc<Mutex<FjordState>>,
    pub rt: tokio::runtime::Handle,
}

// ── wire ──────────────────────────────────────────────────────────────────────
/// The address dialog, and the link itself when Settings have it on.
pub(crate) fn wire(
    window: &MainWindow,
    state: &Arc<Mutex<FjordState>>,
    video: &Arc<Mutex<VideoState>>,
    rt: &tokio::runtime::Runtime,
) {
    let g = AppState::get(window);
    let ww = window.as_weak();
    g.on_open_music_assistant_server(move || {
        if let Some(w) = ww.upgrade() {
            let g = AppState::get(&w);
            g.set_music_assistant_server_error("".into());
            g.set_music_assistant_server_zone(0);
            g.set_show_music_assistant_server(true);
        }
    });
    let ww = window.as_weak();
    g.on_music_assistant_server_save(move |typed| {
        let Some(w) = ww.upgrade() else {
            return;
        };
        let g = AppState::get(&w);
        let host = fjord_music_assistant::host_of(&typed);
        if host.is_none() && !typed.trim().is_empty() {
            g.set_music_assistant_server_error("That isn't an address".into());
            return;
        }
        g.set_settings_music_assistant_server(host.unwrap_or_default().into());
        close_dialog(&g);
        g.invoke_settings_changed();
    });
    restart(&Ctx {
        window: window.as_weak(),
        video: Arc::clone(video),
        state: Arc::clone(state),
        rt: rt.handle().clone(),
    });
}

/// The address dialog's one way out in Rust (music_assistant.slint's close-screen is the same).
pub(crate) fn close_dialog(g: &AppState) {
    g.set_show_music_assistant_server(false);
    g.set_show_onscreen_keyboard(false);
    g.set_onscreen_keyboard_target("".into());
    g.set_onscreen_keyboard_cursor(0);
    g.invoke_refocus();
}

/// Quit: the server hears it from the closed connection.
pub(crate) fn shutdown(vs: &mut VideoState) {
    vs.ma.release();
    vs.ma.link = None;
}

// ── restart ───────────────────────────────────────────────────────────────────
/// Starts, replaces or ends the link when Settings ask for another one than is running (UI thread).
pub(crate) fn restart(ctx: &Ctx) {
    let wanted = link_config(&ctx.state.lock().unwrap().config.device);
    {
        let vs = ctx.video.lock().unwrap();
        if vs.ma.link.as_ref().map(Link::config) == wanted.as_ref() {
            return;
        }
        let active = vs.ma.active();
        drop(vs);
        if active {
            playback::do_stop_playback(&ctx.video, &ctx.window, &ctx.rt, &ctx.state);
        }
    }
    let mut vs = ctx.video.lock().unwrap();
    vs.ma.link = None;
    vs.ma.epoch += 1;
    let epoch = vs.ma.epoch;
    let Some(config) = wanted else {
        info!("music assistant: off");
        drop(vs);
        if let Some(w) = ctx.window.upgrade() {
            AppState::get(&w).set_music_assistant_status("".into());
        }
        return;
    };
    let sink = {
        let ctx = ctx.clone();
        Arc::new(move |command| {
            let ctx = ctx.clone();
            let _ = slint::invoke_from_event_loop(move || handle(&ctx, epoch, command));
        })
    };
    vs.ma.link = Some(Link::start(&ctx.rt, config, sink));
}

/// None = off.
fn link_config(d: &DeviceConfig) -> Option<LinkConfig> {
    let server = fjord_music_assistant::host_of(&d.music_assistant_server);
    match d.music_assistant.as_str() {
        "squeezelite" => Some(LinkConfig::Squeezelite {
            server,
            mac: player_mac(&d.device_id),
            name: player_name(),
        }),
        "mpd" => Some(LinkConfig::Mpd {
            server,
            port: MPD_PORT,
        }),
        _ => None,
    }
}

/// How the server knows this Fjord, for `api::Client::my_player`; None = it isn't its player.
pub(crate) fn identity(d: &DeviceConfig) -> Option<Option<[u8; 6]>> {
    match link_config(d)? {
        LinkConfig::Squeezelite { mac, .. } => Some(Some(mac)),
        LinkConfig::Mpd { .. } => Some(None),
    }
}

/// The server knows a Squeezelite player by its MAC address: a made-up one (marked as such: locally
/// administered), always the same on this machine.
fn player_mac(device_id: &str) -> [u8; 6] {
    use sha2::{Digest, Sha256};
    let hash = Sha256::digest(format!("fjord music assistant player {device_id}"));
    let mut mac = [0; 6];
    mac.copy_from_slice(&hash[..6]);
    mac[0] = (mac[0] & 0xfe) | 0x02;
    mac
}

/// The player's name in Music Assistant (it can be changed there).
pub(crate) fn player_name() -> String {
    match std::fs::read_to_string("/proc/sys/kernel/hostname") {
        Ok(host) if !host.trim().is_empty() => format!("Fjord ({})", host.trim()),
        _ => "Fjord".into(),
    }
}

// ── handle ────────────────────────────────────────────────────────────────────
fn handle(ctx: &Ctx, epoch: u64, command: Command) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    if ctx.video.lock().unwrap().ma.epoch != epoch {
        return;
    }
    debug!("music assistant: {command:?}");
    let g = AppState::get(&w);
    match command {
        Command::Status(status) => g.set_music_assistant_status(status_text(&status).into()),
        Command::Load {
            stream,
            url,
            autoplay,
        } => load(ctx, &w, stream, &url, autoplay),
        Command::Enqueue {
            stream,
            url,
            autoplay,
        } => enqueue(ctx, &w, stream, url, autoplay),
        Command::Resume => set_paused(ctx, &g, false),
        Command::Pause => set_paused(ctx, &g, true),
        Command::Stop => {
            let mut vs = ctx.video.lock().unwrap();
            if vs.ma.playing() && !hold(&mut vs) {
                info!("music assistant: stopped by the server");
                linger(&mut vs, LINGER_STOPPED);
            }
        }
        Command::Seek(secs) => {
            let vs = ctx.video.lock().unwrap();
            if vs.ma.playing()
                && let Some(p) = vs.player.as_ref()
            {
                p.seek_to(secs);
            }
        }
        Command::Volume(percent) => {
            let mut vs = ctx.video.lock().unwrap();
            vs.ma.volume = Some(percent);
            if vs.ma.playing()
                && let Some(p) = vs.player.as_ref()
            {
                p.set_volume(f64::from(percent));
                g.set_volume_level(percent.into());
            }
        }
        Command::NowPlaying(now) => now_playing(ctx, &g, now),
    }
}

fn status_text(status: &Status) -> String {
    match status {
        Status::Searching => "Looking for the server…".into(),
        Status::Waiting { port } => {
            format!("Ready — add this computer as an MPD player in Music Assistant (port {port})")
        }
        Status::Connected => "Connected".into(),
        Status::Unreachable(why) => format!("Not connected — {why}"),
    }
}

fn set_paused(ctx: &Ctx, g: &AppState, paused: bool) {
    let vs = ctx.video.lock().unwrap();
    if vs.ma.playing()
        && let Some(p) = vs.player.as_ref()
    {
        p.set_paused(paused);
        g.set_is_paused(paused);
        g.set_music_bar_paused(paused);
    }
}

/// A song that comes now was on its way when the user stopped the music at `stopped` — unless they have
/// asked for some since.
fn too_late(stopped: Instant, asked: Option<Instant>) -> bool {
    stopped.elapsed() < STOP_SETTLES && asked.is_none_or(|at| at < stopped)
}

/// A new player for each stream that doesn't follow another without a gap: whatever the old one still
/// reports is then its own.
fn load(ctx: &Ctx, w: &MainWindow, stream: u64, url: &str, autoplay: bool) {
    let g = AppState::get(w);
    // The music is there. While some plays already, this can be that queue's next song: then it's the
    // server's answer that ends it (ma_library::play::answered).
    if !g.get_is_audio_playing() {
        g.set_music_starting("".into());
    }
    let asked = {
        let s = ctx.state.lock().unwrap();
        s.ma_account.as_ref().and_then(|a| a.asked_to_play())
    };
    let (video_played, offset) = {
        let mut vs = ctx.video.lock().unwrap();
        if vs.ma.stopped_here.is_some_and(|at| too_late(at, asked)) {
            info!("music assistant: a song from before the user's stop — not playing it");
            vs.ma.report(Report::StoppedHere);
            return;
        }
        // The stream that answers a jump starts there.
        let offset = vs.ma.seek.filter(|s| s.sent).map_or(0.0, |s| s.to);
        vs.ma.release();
        (vs.player.is_some() && !vs.current_is_audio, offset)
    };
    info!("music assistant: playing stream {stream}");
    playback::replace_previous_player(&ctx.video, "", &ctx.rt);
    if video_played {
        playback::reset_playback_ui(w);
    }
    playback::bump_generation(&ctx.video);
    let mut config = ctx.state.lock().unwrap().player_config();
    config.audio_stream = true;
    config.start_position_secs = None;
    config.ytdl_format = None;
    // The server sends little more than it plays: a short stop on its side is what this covers.
    config.cache_secs = 60;
    config.cache_max_mb = 150;
    let config = playback::route_audio_output(config, "Audio");

    let created = Player::new(&config).and_then(|player| {
        let mut vs = ctx.video.lock().unwrap();
        let vs = &mut *vs;
        playback::reset_video_state_for_playback(vs, player, &config, false, url);
        // No picture, so nothing to wait for before the file is opened.
        vs.pending_load_url = None;
        vs.item_id = None;
        vs.playing_series_id = None;
        vs.client = None;
        vs.now_playing = None;
        vs.current_is_audio = true;
        vs.play_start = Some(Instant::now());
        vs.ma.stream = Some(Stream::new(stream, autoplay, offset));
        if let Some(link) = &vs.ma.link {
            link.set_position(0.0, false);
        }
        if let Some(p) = vs.player.as_ref() {
            p.set_volume(vs.ma.volume.unwrap_or(100).into());
            p.set_paused(!autoplay);
            p.load(url)?;
        }
        Ok(())
    });
    if let Err(e) = created {
        error!("music assistant: couldn't start the player: {e:#}");
        ctx.video.lock().unwrap().ma.report(Report::Failed(stream));
        ended(ctx, true);
        return;
    }

    let mut vs = ctx.video.lock().unwrap();
    if !vs.ma.shown || !g.get_is_audio_playing() {
        playback::show_playing_ui(&ctx.window, NO_TITLE, true, &None);
    }
    vs.ma.shown = true;
    g.set_is_paused(false);
    g.set_music_bar_paused(false);
    g.set_volume_level(vs.ma.volume.unwrap_or(100).into());
    show_queue(&vs, &g);
}

fn enqueue(ctx: &Ctx, w: &MainWindow, stream: u64, url: String, autoplay: bool) {
    {
        let mut vs = ctx.video.lock().unwrap();
        let vs = &mut *vs;
        if vs.ma.playing()
            && let Some(p) = vs.player.as_mut()
        {
            if vs.ma.next.take().is_some() {
                p.cancel_pending();
            }
            match p.append_gapless(&url) {
                Ok(()) => {
                    vs.ma.next = Some((stream, url));
                    return;
                }
                Err(e) => warn!("music assistant: couldn't queue the next song: {e:#}"),
            }
        }
    }
    load(ctx, w, stream, &url, autoplay);
}

/// Music Assistant stops a player that was paused for a while (30 s unless set otherwise) and remembers
/// the place: the song stays on screen, paused as it is. False when it wasn't, or when the server can't be asked
/// to go on (MPD).
fn hold(vs: &mut VideoState) -> bool {
    let ma = &mut vs.ma;
    let can_control = ma.can_control();
    let Some(s) = ma.stream.as_mut().filter(|s| s.started && s.paused) else {
        return false;
    };
    if !can_control {
        return false;
    }
    info!("music assistant: stopped by the server while paused — the song stays");
    s.held = true;
    if ma.next.take().is_some()
        && let Some(p) = vs.player.as_mut()
    {
        p.cancel_pending();
    }
    true
}

/// Play, or Pause again, on a song the server stopped meanwhile: it sends the rest as a new stream.
/// False when that isn't so: the player's own turn.
pub(crate) fn play_on(vs: &mut VideoState) -> bool {
    if !vs.ma.stream.as_ref().is_some_and(|s| s.held) {
        return false;
    }
    let shown = vs.player.as_ref().and_then(|p| vs.ma.shown(&p.observed()));
    let to = shown.map_or(0.0, |(position, _)| position.floor());
    vs.ma.seek = Some(Seek {
        to,
        at: Instant::now(),
        sent: true,
    });
    vs.ma.report(Report::PlayOn(to));
    true
}

/// Ends the stream but keeps what's on screen, and the screen on, until `after_tick`'s Idle.
fn linger(vs: &mut VideoState, how_long: Duration) {
    vs.ma.release();
    let (_, _, inhibits, _) = playback::tear_down_player(vs);
    vs.screensaver_cookie = inhibits;
    vs.ma.linger_until = Some(Instant::now() + how_long);
}

// ── now_playing ───────────────────────────────────────────────────────────────
fn now_playing(ctx: &Ctx, g: &AppState, now: NowPlaying) {
    let mut vs = ctx.video.lock().unwrap();
    let Some(s) = vs.ma.stream.as_mut().filter(|s| s.id == now.stream) else {
        return;
    };
    if let Some(offset) = now.offset {
        s.offset = offset;
    }
    let title = if now.title.is_empty() {
        NO_TITLE
    } else {
        now.title.as_str()
    };
    if (
        g.get_music_bar_title().as_str(),
        g.get_music_bar_artist().as_str(),
    ) != (title, now.artist.as_str())
    {
        info!("music assistant: now playing stream {}", now.stream);
    }
    g.set_playing_title(title.into());
    g.set_music_bar_title(title.into());
    g.set_music_bar_artist(now.artist.as_str().into());
    let quality = now.quality.as_ref().map(audio_quality);
    let text = |f: fn(&fjord_api::models::AudioQuality) -> String| {
        quality.as_ref().map(f).unwrap_or_default().into()
    };
    g.set_music_bar_quality(text(|q| q.short()));
    g.set_music_bar_quality_long(text(|q| q.long()));
    let new_cover = now.cover != vs.ma.now.cover;
    vs.ma.now = now;
    if new_cover || (vs.ma.now.cover.is_some() && !g.get_music_bar_has_art()) {
        fetch_cover(ctx, vs.ma.now.cover.clone(), g, &mut vs);
    }
    show_queue(&vs, g);
}

/// The song's cover, for the music bar and Now Playing. The old one stays until the new one is here.
fn fetch_cover(ctx: &Ctx, url: Option<String>, g: &AppState, vs: &mut VideoState) {
    let Some(url) = url else {
        vs.ma.cover = None;
        g.set_music_bar_has_art(false);
        return;
    };
    let ctx = ctx.clone();
    ctx.rt.clone().spawn(async move {
        let bytes = match fjord_music_assistant::fetch_cover(&url).await {
            Ok(bytes) if crate::poster::is_image(&bytes) => Some(bytes),
            Ok(_) => None,
            Err(e) => {
                debug!("music assistant: no cover — {e:#}");
                None
            }
        };
        let cover = bytes
            .as_deref()
            .and_then(crate::poster::decode_poster_buffer);
        let blur = bytes.as_deref().and_then(crate::poster::decode_blur_buffer);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            let mut vs = ctx.video.lock().unwrap();
            // Another song, or something else plays by now.
            if !vs.ma.active() || vs.ma.now.cover.as_ref() != Some(&url) {
                return;
            }
            g.set_music_bar_has_art(cover.is_some());
            if let Some(cover) = &cover {
                g.set_music_bar_art(slint::Image::from_rgba8(cover.clone()));
            }
            if let Some(blur) = blur {
                g.set_music_bar_art_blur(slint::Image::from_rgba8(blur));
            }
            vs.ma.cover = cover;
            show_queue(&vs, &g);
        });
    });
}

pub(crate) fn audio_quality(q: &Quality) -> fjord_api::models::AudioQuality {
    let codec = q.codec.to_ascii_lowercase();
    fjord_api::models::AudioQuality {
        lossless: q.is_lossless(),
        format: if codec == "opus" {
            "Opus".into()
        } else {
            codec.to_ascii_uppercase()
        },
        bit_depth: q.bits.map(i64::from),
        sample_rate: q.sample_rate.map(i64::from),
        bitrate: q.kbps.map(|k| i64::from(k) * 1000),
    }
}

fn show_queue(vs: &VideoState, g: &AppState) {
    g.set_queue_shuffle(vs.ma.now.shuffle);
    g.set_queue_repeat_mode(match vs.ma.now.repeat {
        Repeat::Off => playback::RepeatMode::Off,
        Repeat::All => playback::RepeatMode::All,
        Repeat::One => playback::RepeatMode::One,
    } as i32);
    crate::push_queue_display(vs, g);
}

/// The queue panel's rows while the server's music plays (None = it doesn't). `art` is what the panel
/// has already, by poster id.
pub(crate) fn queue_entries(
    vs: &VideoState,
    art: &HashMap<String, slint::Image>,
) -> Option<Vec<crate::QueueEntry>> {
    if !vs.ma.active() {
        return None;
    }
    if let Some(coming) = &vs.ma.coming {
        return Some(coming.entries(art));
    }
    let ma = &vs.ma;
    Some(vec![crate::QueueEntry {
        index: -1,
        title: if ma.now.title.is_empty() {
            NO_TITLE.into()
        } else {
            ma.now.title.as_str().into()
        },
        artist: ma.now.artist.as_str().into(),
        is_current: true,
        has_poster: ma.cover.is_some(),
        poster: ma
            .cover
            .clone()
            .map(slint::Image::from_rgba8)
            .unwrap_or_default(),
        ..Default::default()
    }])
}

// ── tick ──────────────────────────────────────────────────────────────────────
/// Every tick, with the video state locked and `poll` = what the player just said.
pub(crate) fn tick(vs: &mut VideoState, poll: &PollResult) -> Option<Step> {
    if !vs.ma.active() {
        vs.ma.coming = None;
        vs.ma.lyrics = Default::default();
        return std::mem::take(&mut vs.ma.shown).then_some(Step::NotOurs);
    }
    if let Some(until) = vs.ma.linger_until {
        return (Instant::now() >= until).then_some(Step::Idle);
    }
    let vs = &mut *vs;
    let (ma, Some(p)) = (&mut vs.ma, vs.player.as_ref()) else {
        return None;
    };
    let s = ma.stream.as_mut()?;
    let o = p.observed();
    s.watch_length(&o);
    let mut reports = Vec::new();
    let mut step = None;
    match poll {
        PollResult::Running => {}
        PollResult::TrackChanged => {
            // Only ever after an append of ours.
            if let Some((id, _)) = ma.next.take() {
                info!("music assistant: stream {id} follows without a gap");
                *s = Stream::new(id, true, 0.0);
                s.ready = true;
                ma.seek = None;
                vs.playback_generation = vs.playback_generation.wrapping_add(1);
                vs.last_known_pos_ticks = 0;
            }
        }
        PollResult::Finished | PollResult::Failed(_) => {
            step = Some(match ma.next.take() {
                Some((stream, url)) => Step::LoadNext { stream, url },
                None => {
                    let failed = matches!(poll, PollResult::Failed(_));
                    reports.push(if failed {
                        Report::Failed(s.id)
                    } else {
                        Report::Ended(s.id)
                    });
                    Step::Ended { failed }
                }
            });
        }
    }
    if step.is_none() {
        if !s.ready && p.file_loaded_at().is_some() {
            s.ready = true;
            if !s.autoplay {
                reports.push(Report::Ready(s.id));
            }
        }
        if o.paused != s.paused && !s.held {
            s.paused = o.paused;
            // A stream that waits for the server's go isn't paused.
            if s.started {
                reports.push(if o.paused {
                    Report::Paused
                } else {
                    Report::Resumed
                });
            }
        }
        if let Some(title) = p.stream_title()
            && s.title.as_deref() != Some(title)
        {
            s.title = Some(title.to_string());
            reports.push(Report::StreamTitle(title.to_string()));
        }
        if !s.started && !o.paused && o.time_pos > 0.0 {
            s.started = true;
            reports.push(Report::Started(s.id));
        }
        if s.started && !s.buffered && ma.next.is_none() && o.received() {
            s.buffered = true;
            reports.push(Report::Buffered(s.id));
        }
        if let Some(seek) = &mut ma.seek {
            let waited = seek.at.elapsed();
            if !seek.sent && waited >= SEEK_SETTLES {
                (seek.sent, seek.at) = (true, Instant::now());
                reports.push(Report::SeekTo(seek.to));
            } else if seek.sent
                && (waited >= SEEK_GIVES_UP || (o.time_pos + s.offset - seek.to).abs() < 2.0)
            {
                ma.seek = None;
            }
        }
    }
    let moving = s.started && !o.paused && !o.paused_for_cache && step.is_none();
    if let Some(link) = &ma.link {
        link.set_position(o.time_pos, moving);
    }
    for report in reports {
        ma.report(report);
    }
    step
}

pub(crate) fn after_tick(ctx: &Ctx, step: Step) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    match step {
        Step::Ended { failed } => ended(ctx, failed),
        Step::LoadNext { stream, url } => load(ctx, &w, stream, &url, true),
        Step::Idle => {
            info!("music assistant: nothing more to play");
            let inhibits = {
                let mut vs = ctx.video.lock().unwrap();
                vs.ma.release();
                std::mem::take(&mut vs.screensaver_cookie)
            };
            playback::uninhibit_screensaver(inhibits);
            // After a film the display may still be in its mode.
            ctx.rt.spawn(crate::display_sync::revert_to_default(
                Arc::clone(&ctx.state),
                Arc::clone(&ctx.video),
            ));
            playback::reset_playback_ui(&w);
            AppState::get(&w).set_show_queue_panel(false);
        }
        Step::NotOurs => {
            let vs = ctx.video.lock().unwrap();
            let g = AppState::get(&w);
            g.set_queue_shuffle(vs.shuffle);
            g.set_queue_repeat_mode(vs.repeat_mode as i32);
            // A new player starts there; the server's level was only for its own.
            g.set_volume_level(100);
            crate::push_queue_display(&vs, &g);
        }
    }
}

fn ended(ctx: &Ctx, failed: bool) {
    linger(&mut ctx.video.lock().unwrap(), LINGER_ENDED);
    if failed {
        show_toast(
            ctx.window.clone(),
            "Couldn't play a song from Music Assistant".into(),
        );
    }
}

// ── The user's controls ───────────────────────────────────────────────────────
/// Next, Previous and the like. False = the server's music doesn't play: the caller's own turn.
pub(crate) fn button(
    video: &Arc<Mutex<VideoState>>,
    window: &slint::Weak<MainWindow>,
    report: Report,
) -> bool {
    let mut vs = video.lock().unwrap();
    if !vs.ma.active() {
        return false;
    }
    if vs.ma.can_control() {
        vs.ma.report(report);
    } else {
        show_toast(
            window.clone(),
            "Over MPD, this only works in Music Assistant itself".into(),
        );
    }
    true
}

pub(crate) fn toggle_shuffle(ctx: &Ctx) -> bool {
    let on = !ctx.video.lock().unwrap().ma.now.shuffle;
    change_order(ctx, Report::Shuffle(on), |now| now.shuffle = on)
}

pub(crate) fn cycle_repeat(ctx: &Ctx) -> bool {
    let next = match ctx.video.lock().unwrap().ma.now.repeat {
        Repeat::Off => Repeat::All,
        Repeat::All => Repeat::One,
        Repeat::One => Repeat::Off,
    };
    change_order(ctx, Report::Repeat(next), |now| now.repeat = next)
}

/// Shown at once; the server's answer confirms or corrects it.
fn change_order(ctx: &Ctx, report: Report, change: impl FnOnce(&mut NowPlaying)) -> bool {
    if !button(&ctx.video, &ctx.window, report) {
        return false;
    }
    let mut vs = ctx.video.lock().unwrap();
    if vs.ma.can_control()
        && let Some(w) = ctx.window.upgrade()
    {
        change(&mut vs.ma.now);
        show_queue(&vs, &AppState::get(&w));
    }
    true
}

/// To a place in the song, 0–1.
pub(crate) fn seek_to(vs: &mut VideoState, ratio: f64) -> bool {
    seek(vs, |_, duration| {
        (duration > 0.0).then_some(ratio * duration)
    })
}

/// Seconds forward, or back.
pub(crate) fn seek_by(vs: &mut VideoState, secs: f64) -> bool {
    seek(vs, |position, _| Some(position + secs))
}

fn seek(vs: &mut VideoState, target: impl FnOnce(f64, f64) -> Option<f64>) -> bool {
    if !vs.ma.active() {
        return false;
    }
    let shown = vs.player.as_ref().and_then(|p| vs.ma.shown(&p.observed()));
    if let Some((position, duration)) = shown
        && let Some(to) = target(position, duration)
    {
        let end = if duration > 0.0 {
            (duration - 1.0).max(0.0)
        } else {
            f64::MAX
        };
        vs.ma.seek = Some(Seek {
            to: to.clamp(0.0, end),
            at: Instant::now(),
            sent: false,
        });
    }
    true
}

/// The user changed the volume: the level the server gets (it knows 0–100, mpv goes further).
pub(crate) fn volume(vs: &mut VideoState, level: f64) -> f64 {
    if !vs.ma.playing() {
        return level;
    }
    let percent = level.round().clamp(0.0, 100.0);
    if level > percent
        && let Some(p) = vs.player.as_ref()
    {
        p.set_volume(percent);
    }
    vs.ma.volume = Some(percent as u8);
    vs.ma.report(Report::Volume(percent as u8));
    percent
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Model;

    #[test]
    fn a_player_id_is_this_machines_own() {
        let (a, b) = (player_mac("one"), player_mac("two"));
        assert_ne!(a, b);
        assert_eq!(a, player_mac("one"));
        // Locally administered, for one device.
        assert_eq!(a[0] & 0b11, 0b10);
    }

    #[test]
    fn settings_become_a_link() {
        let mut d = DeviceConfig::default();
        assert_eq!(link_config(&d), None);
        d.music_assistant = "mpd".into();
        d.music_assistant_server = "http://music.example:8095/".into();
        assert_eq!(
            link_config(&d),
            Some(LinkConfig::Mpd {
                server: Some("music.example".into()),
                port: 6600
            })
        );
        d.music_assistant = "squeezelite".into();
        d.music_assistant_server.clear();
        assert!(matches!(
            link_config(&d),
            Some(LinkConfig::Squeezelite { server: None, .. })
        ));
    }

    #[test]
    fn the_typed_address_is_tidied() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = ctx(&w, &rt);
        wire(&w, &ctx.state, &ctx.video, &rt);
        g.invoke_open_music_assistant_server();
        assert!(g.get_show_music_assistant_server());
        g.invoke_music_assistant_server_save("two words".into());
        assert!(g.get_show_music_assistant_server());
        assert!(!g.get_music_assistant_server_error().is_empty());
        g.invoke_music_assistant_server_save(" http://music.example:8095/ ".into());
        assert!(!g.get_show_music_assistant_server());
        assert_eq!(g.get_settings_music_assistant_server(), "music.example");
        // Typed with a keyboard: the field has the keys as soon as the dialog is there.
        let press = |key: slint::SharedString| {
            use slint::platform::WindowEvent;
            w.window()
                .dispatch_event(WindowEvent::KeyPressed { text: key.clone() });
            w.window()
                .dispatch_event(WindowEvent::KeyReleased { text: key });
        };
        let settle = || i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(600));
        g.set_settings_onscreen_keyboard_enabled(false);
        g.set_settings_music_assistant_server("".into());
        w.show().unwrap();
        settle();
        g.invoke_open_music_assistant_server();
        settle();
        for c in "192.0.2.7".chars() {
            press(c.into());
        }
        press(slint::platform::Key::Return.into());
        assert_eq!(g.get_settings_music_assistant_server(), "192.0.2.7");
        assert!(!g.get_show_music_assistant_server());
        settle();
        // Emptied: found automatically again.
        g.invoke_open_music_assistant_server();
        assert!(g.get_music_assistant_server_error().is_empty());
        g.invoke_music_assistant_server_save("".into());
        assert_eq!(g.get_settings_music_assistant_server(), "");
    }

    #[test]
    fn the_place_in_the_song_counts_from_where_the_stream_starts() {
        let o = |time_pos, duration| Observed {
            time_pos,
            duration,
            ..Default::default()
        };
        let mut ma = Session::default();
        assert_eq!(ma.shown(&o(5.0, 60.0)), None);
        ma.stream = Some(Stream::new(3, true, 90.0));
        assert_eq!(ma.shown(&o(5.0, 0.0)), Some((95.0, 0.0)), "no length yet");
        assert_eq!(ma.shown(&o(5.0, 45.0)), Some((95.0, 0.0)), "maybe not all");
        ma.stream.as_mut().unwrap().length_known = true;
        assert_eq!(ma.shown(&o(5.0, 110.0)), Some((95.0, 200.0)));
        ma.now = NowPlaying {
            stream: 3,
            duration: 200.0,
            ..Default::default()
        };
        assert_eq!(ma.shown(&o(5.0, 110.0)), Some((95.0, 200.0)));
        assert_eq!(ma.shown(&o(500.0, 0.0)), Some((200.0, 200.0)));
        // Where the user wants to go, until the server has gone there.
        ma.seek = Some(Seek {
            to: 20.0,
            at: Instant::now(),
            sent: false,
        });
        assert_eq!(ma.shown(&o(5.0, 0.0)), Some((20.0, 200.0)));
    }

    #[test]
    fn a_length_counts_once_its_the_songs() {
        let o = |time_pos, cache_secs, duration, cache_idle| Observed {
            time_pos,
            cache_secs,
            duration,
            cache_idle,
            ..Default::default()
        };
        let known = |watched: &[Observed]| {
            let mut s = Stream::new(1, true, 0.0);
            for o in watched {
                s.watch_length(o);
                // A second goes by.
                s.longer_since = s.longer_since.map(|t| t - LENGTH_SETTLES);
                s.watch_length(o);
            }
            s.length_known
        };
        assert!(!known(&[
            o(1.0, 9.0, 10.0, false),
            o(9.0, 41.0, 50.0, false)
        ]));
        assert!(
            !known(&[o(0.0, 0.0, 10.0, false)]),
            "the cache isn't told yet"
        );
        assert!(!known(&[o(9.0, 60.0, 69.0, true)]), "full, not all");
        assert!(known(&[o(1.0, 9.0, 200.0, false)]));
        // Close to the end it's still the same length.
        assert!(known(&[
            o(1.0, 9.0, 60.0, false),
            o(5.0, 54.0, 60.0, false)
        ]));
        assert!(known(&[o(50.0, 10.0, 60.0, true)]));

        let mut s = Stream::new(1, true, 0.0);
        s.watch_length(&o(0.0, 1.0, 10.0, false));
        assert!(!s.length_known, "only for a moment");
    }

    #[test]
    fn a_songs_own_format_is_named() {
        let q = |codec: &str, bits, rate, kbps| {
            audio_quality(&Quality {
                codec: codec.into(),
                sample_rate: rate,
                bits,
                kbps,
            })
            .short()
        };
        assert_eq!(q("flac", Some(24), Some(96000), None), "FLAC 24/96");
        assert_eq!(q("ogg", Some(16), Some(44100), Some(320)), "OGG 320 kbps");
        assert_eq!(q("opus", None, None, None), "Opus");
    }

    /// Stop, and at once another song: that one isn't taken for the old one's next.
    #[test]
    fn a_song_asked_for_after_a_stop_plays() {
        let now = Instant::now();
        let (before, after) = (now - Duration::from_millis(50), now);
        let stopped = now - Duration::from_millis(20);
        assert!(too_late(stopped, None));
        assert!(too_late(stopped, Some(before)));
        assert!(!too_late(stopped, Some(after)));
        assert!(!too_late(now - STOP_SETTLES * 2, None));
    }

    fn ctx(w: &MainWindow, rt: &tokio::runtime::Runtime) -> Ctx {
        let state = Arc::new(Mutex::new(FjordState::new()));
        // mpv's output that makes no sound but keeps the time.
        state.lock().unwrap().config.device.audio_device = "null".into();
        Ctx {
            window: w.as_weak(),
            video: Arc::new(Mutex::new(VideoState::default())),
            state,
            rt: rt.handle().clone(),
        }
    }

    /// The timer's part, until `report` was made (or, without one, until nothing is left to do).
    fn run_until(ctx: &Ctx, what: &str, mut done: impl FnMut(&VideoState) -> bool) {
        let t = Instant::now();
        loop {
            let step = {
                let mut vs = ctx.video.lock().unwrap();
                if done(&vs) {
                    return;
                }
                assert!(
                    t.elapsed() < Duration::from_secs(20),
                    "never: {what}, only {:?}",
                    vs.ma.reported
                );
                let poll = vs.player.as_mut().map_or(PollResult::Running, |p| p.poll());
                tick(&mut vs, &poll)
            };
            if let Some(step) = step {
                after_tick(ctx, step);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn run_until_reported(ctx: &Ctx, report: Report) {
        run_until(ctx, &format!("{report:?}"), |vs| {
            vs.ma.reported.contains(&report)
        });
    }

    fn song(secs: u32) -> String {
        format!("av://lavfi:sine=duration={secs}")
    }

    /// The real mpv and the real window, only the server is missing.
    #[test]
    fn songs_play_one_after_the_other() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = ctx(&w, &rt);
        let theirs = playback::QueueItem {
            id: "jellyfin's".into(),
            item_type: "Audio".into(),
            series_id: None,
            title: "Jellyfin's".into(),
            audio_meta: None,
        };
        {
            let mut vs = ctx.video.lock().unwrap();
            vs.playlist = vec![theirs.clone(), theirs];
            vs.shuffle = true;
        }
        let load = |stream, secs| Command::Load {
            stream,
            url: song(secs),
            autoplay: false,
        };

        // Of a link that's gone.
        handle(&ctx, 7, load(9, 1));
        assert!(!ctx.video.lock().unwrap().ma.active());

        // It waits for the server's go, at the server's volume.
        g.set_music_starting("Starting the playlist…".into());
        handle(&ctx, 0, Command::Volume(40));
        handle(&ctx, 0, load(1, 2));
        assert_eq!(g.get_music_starting(), "");
        assert!(g.get_is_audio_playing());
        assert_eq!(g.get_music_bar_title(), NO_TITLE);
        assert_eq!(g.get_volume_level(), 40);
        run_until_reported(&ctx, Report::Ready(1));
        assert_eq!(ctx.video.lock().unwrap().ma.reported, [Report::Ready(1)]);
        handle(&ctx, 0, Command::Resume);
        run_until_reported(&ctx, Report::Started(1));

        let now = |stream, title: &str| {
            Command::NowPlaying(NowPlaying {
                stream,
                title: title.into(),
                duration: 100.0,
                ..Default::default()
            })
        };
        handle(&ctx, 0, now(2, "Too early"));
        handle(&ctx, 0, now(1, "First"));
        assert_eq!(g.get_music_bar_title(), "First");
        assert_eq!(g.get_queue_items().row_count(), 1);
        assert!(!g.get_queue_shuffle(), "the server's, not Jellyfin's");

        // Received to the end: the next one comes, and follows without a new player.
        run_until_reported(&ctx, Report::Buffered(1));
        handle(
            &ctx,
            0,
            Command::Enqueue {
                stream: 2,
                url: song(1),
                autoplay: true,
            },
        );
        run_until_reported(&ctx, Report::Started(2));
        assert!(
            !ctx.video
                .lock()
                .unwrap()
                .ma
                .reported
                .contains(&Report::Ended(1))
        );
        handle(&ctx, 0, now(2, "Second"));
        assert_eq!(g.get_music_bar_title(), "Second");

        // Nothing after it: the music bar waits a moment, then it's Jellyfin's queue again.
        run_until_reported(&ctx, Report::Ended(2));
        run_until(&ctx, "between two songs", |vs| vs.ma.lingering());
        assert!(g.get_is_audio_playing());
        ctx.video.lock().unwrap().ma.linger_until = Some(Instant::now());
        run_until(&ctx, "the end", |vs| !vs.ma.active() && !vs.ma.shown);
        assert!(!g.get_is_audio_playing());
        assert!(g.get_queue_shuffle());
        assert_eq!(g.get_queue_items().row_count(), 2);
        assert_eq!(ctx.video.lock().unwrap().playlist.len(), 2);
        assert_eq!(g.get_volume_level(), 100);
    }

    #[test]
    fn a_stop_in_fjord_stops_the_server_too() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = ctx(&w, &rt);
        let load = |stream| Command::Load {
            stream,
            url: song(20),
            autoplay: true,
        };
        handle(&ctx, 0, load(1));
        run_until_reported(&ctx, Report::Started(1));

        // The user's pause, seek and volume.
        ctx.video
            .lock()
            .unwrap()
            .player
            .as_ref()
            .unwrap()
            .set_paused(true);
        run_until_reported(&ctx, Report::Paused);
        ctx.video
            .lock()
            .unwrap()
            .player
            .as_ref()
            .unwrap()
            .set_paused(false);
        run_until_reported(&ctx, Report::Resumed);
        {
            let mut vs = ctx.video.lock().unwrap();
            assert!(seek_by(&mut vs, 10.0));
            assert!(seek_by(&mut vs, 10.0));
            assert_eq!(volume(&mut vs, 115.0), 100.0);
        }
        run_until_reported(&ctx, Report::Volume(100));
        run_until(&ctx, "one jump of 20 s", |vs| {
            let jumps = vs.ma.reported.iter().filter_map(|r| match r {
                Report::SeekTo(to) => Some(*to),
                _ => None,
            });
            let jumps: Vec<f64> = jumps.collect();
            jumps.len() == 1 && (jumps[0] - 20.0).abs() < 10.0
        });
        // Its answer starts there.
        handle(&ctx, 0, load(2));
        assert!(ctx.video.lock().unwrap().ma.stream.as_ref().unwrap().offset > 10.0);
        assert!(
            !ctx.video
                .lock()
                .unwrap()
                .ma
                .reported
                .contains(&Report::StoppedHere)
        );

        playback::do_stop_playback(&ctx.video, &ctx.window, &ctx.rt, &ctx.state);
        let stops = || {
            let vs = ctx.video.lock().unwrap();
            assert!(!vs.ma.active() && vs.player.is_none());
            vs.ma
                .reported
                .iter()
                .filter(|r| **r == Report::StoppedHere)
                .count()
        };
        assert_eq!(stops(), 1);
        // The next song was already on its way.
        handle(&ctx, 0, load(3));
        assert_eq!(stops(), 2);
        // The server's own stop isn't the user's.
        ctx.video.lock().unwrap().ma.stopped_here = None;
        handle(&ctx, 0, load(4));
        handle(&ctx, 0, Command::Stop);
        assert!(ctx.video.lock().unwrap().ma.lingering());
        assert_eq!(
            ctx.video.lock().unwrap().ma.reported.last(),
            Some(&Report::StoppedHere)
        );
        // Something else plays before the next song came.
        playback::tear_down_player(&mut ctx.video.lock().unwrap());
        assert_eq!(stops(), 3);
        // Next, Previous: Jellyfin's again.
        assert!(!button(&ctx.video, &ctx.window, Report::Next));
    }

    /// Paused for so long that the server stopped the player: the song stays, and Play asks for the
    /// rest from where it was.
    #[test]
    fn a_long_pause_keeps_the_song() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let ctx = ctx(&w, &rt);
        let load = |stream| Command::Load {
            stream,
            url: song(20),
            autoplay: true,
        };
        let pause = |on| {
            let vs = ctx.video.lock().unwrap();
            vs.player.as_ref().unwrap().set_paused(on);
        };
        handle(&ctx, 0, load(1));
        run_until_reported(&ctx, Report::Started(1));
        assert!(!play_on(&mut ctx.video.lock().unwrap()));
        run_until(&ctx, "a second of it", |vs| {
            let p = vs.player.as_ref().unwrap();
            p.observed().time_pos > 1.1
        });
        pause(true);
        run_until_reported(&ctx, Report::Paused);
        handle(&ctx, 0, Command::Stop);
        {
            let mut vs = ctx.video.lock().unwrap();
            assert!(vs.ma.playing() && !vs.ma.lingering());
            assert!(play_on(&mut vs));
            assert!(
                matches!(vs.ma.reported.last(), Some(Report::PlayOn(at)) if *at >= 1.0),
                "{:?}",
                vs.ma.reported.last()
            );
        }
        // The rest of it.
        handle(&ctx, 0, load(2));
        {
            let vs = ctx.video.lock().unwrap();
            assert!(vs.ma.stream.as_ref().unwrap().offset >= 1.0);
        }
        run_until_reported(&ctx, Report::Started(2));
        assert!(!play_on(&mut ctx.video.lock().unwrap()));
        // Stopped while it plays: it goes.
        handle(&ctx, 0, Command::Stop);
        assert!(ctx.video.lock().unwrap().ma.lingering());
    }
}
