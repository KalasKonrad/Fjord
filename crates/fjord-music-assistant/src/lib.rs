// ── fjord-music-assistant · lib.rs ───────────────────────────────────────────
//   Fjord as a player of a Music Assistant server. The server picks the songs and sends the sound;
//   this crate speaks its two player protocols and turns both into the same few commands. No
//   Slint, no mpv: the app plays what it's told and reports back. Also the way to a signed-in
//   person's library there.
//   Command        server → player: load / enqueue a stream, pause, resume, stop, seek, volume, what
//                  plays, how the link is doing
//   Report         player → server: ready, started, paused, received to the end, ended …, and the
//                  user's buttons in Fjord (next, seek, shuffle …)
//   NowPlaying / Quality / Repeat / Status  what the commands carry
//   LinkConfig     which protocol, with what it needs
//   Link           one running link (its task ends when it's dropped); report / set_position; can_control
//   Clock          the playing stream's position, as the app last told it (shared with the link's task)
//   host_of        the host in what a user types as a server address; find_host = a server at home
//   fetch_cover    a cover's bytes, size-limited
//   slimproto.rs   Squeezelite: Fjord connects to the server (the recommended one)
//   discovery.rs   finds a Squeezelite server on the network
//   mdns.rs        its lookup by the server's announced name, also in another network at home
//   jsonrpc.rs     the Squeezelite server's control port: what plays, next/previous/seek …
//   mpd.rs         MPD: the server connects to Fjord
//   api.rs / items.rs / events.rs  the signed-in side: a person's library, search, favorites and the
//                  queue, over the server's own API (`Client`), and what changed there (`Listener`)
//   lyrics.rs      a song's lyrics from there, line by line
//   browser.rs     signing in there through Home Assistant, in the web browser (`BrowserLogin`)
// ─────────────────────────────────────────────────────────────────────────────
pub mod api;
pub mod browser;
mod discovery;
pub mod events;
pub mod items;
mod jsonrpc;
pub mod lyrics;
mod mdns;
mod mpd;
mod slimproto;

use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use tokio::sync::mpsc;

/// What the server wants the player to do. A `stream` number names one stream for as long as the
/// link runs, so a late report about an earlier one can't be taken for the current one's.
#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    /// How the link is doing (Settings shows it).
    Status(Status),
    /// Play this stream instead of what plays. Without `autoplay`: open it, report `Ready`, and
    /// wait for `Resume`.
    Load {
        stream: u64,
        url: String,
        autoplay: bool,
    },
    /// Play this stream after the current one, without a gap.
    Enqueue {
        stream: u64,
        url: String,
        autoplay: bool,
    },
    Resume,
    Pause,
    Stop,
    /// To this many seconds into the stream.
    Seek(f64),
    /// 0–100.
    Volume(u8),
    NowPlaying(NowPlaying),
}

/// How the link is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    /// Looking for the server, or connecting to it.
    Searching,
    /// Ready for the server, which hasn't connected yet (MPD).
    Waiting {
        port: u16,
    },
    Connected,
    /// Not connected; the link keeps trying. The text is for people.
    Unreachable(String),
}

/// What plays, as far as the server tells.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NowPlaying {
    pub stream: u64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<String>,
    /// The whole song's length in seconds (0 = not known).
    pub duration: f64,
    /// Where in the song the stream started (None = not known yet).
    pub offset: Option<f64>,
    pub quality: Option<Quality>,
    pub shuffle: bool,
    pub repeat: Repeat,
}

/// The song's own format, as far as known (the sound may be sent in another one).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Quality {
    /// "flac", "mp3", "ogg" …
    pub codec: String,
    /// Hz
    pub sample_rate: Option<u32>,
    pub bits: Option<u32>,
    pub kbps: Option<u32>,
}

impl Quality {
    pub fn is_lossless(&self) -> bool {
        let known = [
            "flac", "alac", "wav", "aiff", "pcm", "ape", "wavpack", "tta", "dsf",
        ];
        known.contains(&self.codec.to_ascii_lowercase().as_str())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    One,
    All,
}

/// What happened in the player, and the user's buttons in Fjord.
#[derive(Clone, Debug, PartialEq)]
pub enum Report {
    /// Opened, and waiting for `Resume`.
    Ready(u64),
    /// Its sound started.
    Started(u64),
    /// Received to the end, and close to it: time for the next one.
    Buffered(u64),
    /// Played to its end, with nothing after it.
    Ended(u64),
    /// Couldn't be opened or played.
    Failed(u64),
    Paused,
    Resumed,
    /// Stopped in Fjord, or something else plays there now.
    StoppedHere,
    /// The title the stream itself carries (MPD: the only one there is).
    StreamTitle(String),
    /// The user changed Fjord's volume (0–100).
    Volume(u8),
    /// To this many seconds into the song.
    SeekTo(f64),
    /// The server stopped the song while it was paused: it's asked to go on, from this many seconds into it.
    PlayOn(f64),
    Next,
    Previous,
    Shuffle(bool),
    Repeat(Repeat),
}

/// How Fjord shows up in Music Assistant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkConfig {
    /// Fjord connects to the server. `server` None = find it on the network. `mac` is the player's
    /// identity there: the same on every start, never shared by two machines.
    Squeezelite {
        server: Option<String>,
        mac: [u8; 6],
        name: String,
    },
    /// The server connects to Fjord. `server` None = any device on the home network may.
    Mpd { server: Option<String>, port: u16 },
}

/// Gets every `Command`, on a Tokio thread.
pub type Sink = Arc<dyn Fn(Command) + Send + Sync>;

/// The playing stream's position, as the app last told it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Clock {
    secs: f64,
    playing: bool,
    at: Instant,
}

impl Clock {
    fn new() -> Self {
        Clock {
            secs: 0.0,
            playing: false,
            at: Instant::now(),
        }
    }

    /// Seconds into the stream now.
    pub(crate) fn now(&self) -> f64 {
        if self.playing {
            self.secs + self.at.elapsed().as_secs_f64()
        } else {
            self.secs
        }
    }
}

pub(crate) type SharedClock = Arc<Mutex<Clock>>;

/// The position now, whatever happened to a thread that held the lock (it only guards numbers).
pub(crate) fn position(clock: &SharedClock) -> f64 {
    clock
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .now()
        .max(0.0)
}

/// One running link to the server. Dropping it disconnects.
pub struct Link {
    config: LinkConfig,
    reports: mpsc::UnboundedSender<Report>,
    clock: SharedClock,
    task: tokio::task::AbortHandle,
}

impl Link {
    pub fn start(rt: &tokio::runtime::Handle, config: LinkConfig, sink: Sink) -> Link {
        let (reports, rx) = mpsc::unbounded_channel();
        let clock: SharedClock = Arc::new(Mutex::new(Clock::new()));
        let task = match config.clone() {
            LinkConfig::Squeezelite { server, mac, name } => rt.spawn(slimproto::run(
                slimproto::Identity { mac, name },
                server,
                sink,
                rx,
                Arc::clone(&clock),
            )),
            LinkConfig::Mpd { server, port } => {
                rt.spawn(mpd::run(server, port, sink, rx, Arc::clone(&clock)))
            }
        };
        Link {
            config,
            reports,
            clock,
            task: task.abort_handle(),
        }
    }

    pub fn config(&self) -> &LinkConfig {
        &self.config
    }

    /// Whether `Next`, `Previous`, `Shuffle` and `Repeat` do anything: MPD has no way back to the
    /// server for them.
    pub fn can_control(&self) -> bool {
        matches!(self.config, LinkConfig::Squeezelite { .. })
    }

    pub fn report(&self, report: Report) {
        // Only fails when the link's task is gone, and then nobody is listening.
        let _ = self.reports.send(report);
    }

    /// The playing stream's position; `playing` = it moves on by itself.
    pub fn set_position(&self, secs: f64, playing: bool) {
        *self.clock.lock().unwrap_or_else(|e| e.into_inner()) = Clock {
            secs,
            playing,
            at: Instant::now(),
        };
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// The host in what a user types as the server's address: "http://music.example:8095/" →
/// "music.example". The ports are the protocols' own, so a typed one is left out.
pub fn host_of(typed: &str) -> Option<String> {
    let s = typed.trim();
    let s = s.split_once("://").map_or(s, |(_, rest)| rest);
    let s = s.split(['/', '?', '#']).next().unwrap_or("");
    let s = s.rsplit_once('@').map_or(s, |(_, host)| host);
    let host = if let Some(v6) = s.strip_prefix('[') {
        v6.split(']').next().unwrap_or("")
    } else if s.matches(':').count() == 1 {
        s.split(':').next().unwrap_or("")
    } else {
        s
    };
    let ok = !host.is_empty()
        && host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    ok.then(|| host.to_ascii_lowercase())
}

/// A server on the home network, for when nobody typed its address.
pub async fn find_host() -> anyhow::Result<String> {
    Ok(discovery::find(None).await?.host)
}

/// A cover larger than this isn't one.
const COVER_MAX_BYTES: usize = 10 * 1024 * 1024;

/// The bytes behind a cover URL the server gave (http or https only).
pub async fn fetch_cover(url: &str) -> anyhow::Result<Vec<u8>> {
    // One for all of them: a library has hundreds, and each new one reads the system's certificates
    // and opens connections of its own.
    static HTTP: LazyLock<Option<reqwest::Client>> =
        LazyLock::new(|| reqwest::Client::builder().build().ok());
    anyhow::ensure!(is_http(url), "not an http(s) address");
    let http = HTTP.as_ref();
    let http = http.ok_or_else(|| anyhow::anyhow!("no connection can be made"))?;
    let mut res = http
        .get(url)
        .timeout(std::time::Duration::from_secs(15))
        .send()
        .await?
        .error_for_status()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        anyhow::ensure!(
            bytes.len() + chunk.len() <= COVER_MAX_BYTES,
            "larger than {COVER_MAX_BYTES} bytes"
        );
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Only these reach the player: a stream address comes from the network.
pub(crate) fn is_http(url: &str) -> bool {
    let scheme = |s: &str| {
        url.get(..s.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(s))
    };
    scheme("http://") || scheme("https://")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_typed_address_becomes_a_host() {
        let host = |s: &str| host_of(s);
        assert_eq!(host("music.example").as_deref(), Some("music.example"));
        assert_eq!(
            host(" http://Music.example:8095/#/home ").as_deref(),
            Some("music.example")
        );
        assert_eq!(host("192.0.2.7:3483").as_deref(), Some("192.0.2.7"));
        assert_eq!(host("[2001:db8::7]:8095").as_deref(), Some("2001:db8::7"));
        assert_eq!(host("2001:db8::7").as_deref(), Some("2001:db8::7"));
        assert_eq!(host(""), None);
        assert_eq!(host("http://"), None);
        assert_eq!(host("two words"), None);
    }

    #[test]
    fn only_web_addresses_are_streams() {
        assert!(is_http("http://server/song.flac"));
        assert!(is_http("HTTPS://server/song.flac"));
        for bad in ["file:///etc/passwd", "/etc/passwd", "ytdl://x", "http:", ""] {
            assert!(!is_http(bad), "{bad}");
        }
    }

    #[test]
    fn the_clock_runs_only_while_playing() {
        let past = Instant::now() - std::time::Duration::from_secs(3);
        let clock = |playing| Clock {
            secs: 10.0,
            playing,
            at: past,
        };
        assert_eq!(clock(false).now(), 10.0);
        assert!((clock(true).now() - 13.0).abs() < 0.5);
    }
}
