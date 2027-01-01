// ── fjord-music-assistant · mpd.rs ───────────────────────────────────────────
//   Fjord as an MPD server, as far as Music Assistant needs one: the server connects here (once for
//   commands, once to wait for changes), hands over a stream address and says play. A "playlist" of one
//   song; no library. MPD has no way back for next / previous / shuffle / repeat.
//   run            the link's task: listen, take connections, turn reports into state
//   allowed        who may connect: the set server, else only addresses of a home network
//   Player         the state behind status / currentsong, shared by the connections; execute = one command
//   Changes        a counter per part (player, mixer, playlist): "idle" waits for one to move on
//   serve / Lines  one connection: greeting, command lists, idle / noidle; ends at a line that can't be
//                  a command (a web page that sends a browser here)
//   words          a command line's words, with MPD's quoting
// ─────────────────────────────────────────────────────────────────────────────
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::tcp::OwnedReadHalf;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use crate::{Command, NowPlaying, Report, SharedClock, Sink, Status, position};

/// The protocol version spoken here (python-mpd2 checks none of it).
const GREETING: &str = "OK MPD 0.23.5\n";
const LINE_MAX: usize = 16 * 1024;
const LIST_MAX: usize = 1000;
const CONNECTIONS_MAX: usize = 16;
const RETRY: Duration = Duration::from_secs(10);

// ── run ───────────────────────────────────────────────────────────────────────
pub(crate) async fn run(
    server: Option<String>,
    port: u16,
    sink: Sink,
    mut reports: mpsc::UnboundedReceiver<Report>,
    clock: SharedClock,
) {
    let mut tries = 0;
    let listener = loop {
        match listen(port).await {
            Ok(listener) => break listener,
            // The link before this one (a changed setting) may just be letting go of it.
            Err(_) if tries < 5 => {
                tries += 1;
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            Err(e) => {
                warn!("music assistant: can't listen on port {port} — {e}");
                sink(Command::Status(Status::Unreachable(format!(
                    "port {port} is taken: {e}"
                ))));
                tokio::time::sleep(RETRY).await;
            }
        }
    };
    run_on(listener, server, port, sink, &mut reports, clock).await;
}

/// IPv6 and IPv4, or only IPv4 where there is no IPv6.
async fn listen(port: u16) -> std::io::Result<TcpListener> {
    match TcpListener::bind(("::", port)).await {
        Ok(listener) => Ok(listener),
        Err(_) => TcpListener::bind(("0.0.0.0", port)).await,
    }
}

async fn run_on(
    listener: TcpListener,
    server: Option<String>,
    port: u16,
    sink: Sink,
    reports: &mut mpsc::UnboundedReceiver<Report>,
    clock: SharedClock,
) {
    info!("music assistant: waiting for the server on port {port} (MPD)");
    sink(Command::Status(Status::Waiting { port }));
    let player = Arc::new(Player {
        state: Mutex::new(State::default()),
        changes: watch::Sender::new(Changes::default()),
        sink,
        clock,
    });
    let places = Arc::new(Semaphore::new(CONNECTIONS_MAX));
    // Ends its connections when the link is dropped.
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (socket, from) = match accepted {
                    Ok(accepted) => accepted,
                    Err(e) => {
                        warn!("music assistant: couldn't take a connection — {e}");
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                };
                let Ok(place) = Arc::clone(&places).try_acquire_owned() else {
                    continue;
                };
                let (player, server) = (Arc::clone(&player), server.clone());
                connections.spawn(async move {
                    let _place = place;
                    let result = connection(socket, from, server.as_deref(), &player).await;
                    if let Err(e) = result {
                        debug!("music assistant: MPD connection ended — {e:#}");
                    }
                });
            }
            Some(_) = connections.join_next() => {
                if connections.is_empty() && std::mem::take(&mut player.state().connected) {
                    info!("music assistant: the server disconnected");
                    (player.sink)(Command::Status(Status::Waiting { port }));
                }
            }
            report = reports.recv() => match report {
                Some(report) => player.on_report(report),
                None => return,
            },
        }
    }
}

async fn connection(
    socket: TcpStream,
    from: SocketAddr,
    server: Option<&str>,
    player: &Player,
) -> Result<()> {
    let ip = from.ip().to_canonical();
    let known: Option<Vec<IpAddr>> = match server {
        Some(host) => Some(
            tokio::net::lookup_host((host, 0))
                .await
                .context("address lookup of the set server")?
                .map(|a| a.ip().to_canonical())
                .collect(),
        ),
        None => None,
    };
    if !allowed(ip, known.as_deref()) {
        warn!("music assistant: refused an MPD connection from {ip}");
        return Ok(());
    }
    if !std::mem::replace(&mut player.state().connected, true) {
        info!("music assistant: the server connected (MPD)");
        (player.sink)(Command::Status(Status::Connected));
    }
    serve(socket, player).await
}

/// MPD has no sign-in worth the name, so only the set server gets in — or, without one, whatever is
/// on the home network. This computer always does.
fn allowed(ip: IpAddr, server: Option<&[IpAddr]>) -> bool {
    if ip.is_loopback() {
        return true;
    }
    match (server, ip) {
        (Some(known), _) => known.contains(&ip),
        (None, IpAddr::V4(ip)) => ip.is_private() || ip.is_link_local(),
        (None, IpAddr::V6(ip)) => ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

// ── Player ────────────────────────────────────────────────────────────────────
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Stop,
    Play,
    Pause,
}

struct State {
    connected: bool,
    url: Option<String>,
    song_id: u32,
    play: Mode,
    /// The stream of the last play.
    stream: u64,
    /// Its sound started: until then the clock still shows the one before.
    started: bool,
    title: String,
    volume: u8,
    error: Option<&'static str>,
}

impl Default for State {
    fn default() -> Self {
        State {
            connected: false,
            url: None,
            song_id: 0,
            play: Mode::Stop,
            stream: 0,
            started: false,
            title: String::new(),
            volume: 100,
            error: None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Changes {
    player: u32,
    mixer: u32,
    playlist: u32,
}

impl Changes {
    fn of(&mut self, part: &str) -> Option<&mut u32> {
        match part {
            "player" => Some(&mut self.player),
            "mixer" => Some(&mut self.mixer),
            "playlist" => Some(&mut self.playlist),
            _ => None,
        }
    }
}

struct Player {
    state: Mutex<State>,
    changes: watch::Sender<Changes>,
    /// Called with the state locked, so commands arrive in the order they changed it: it only
    /// passes them on, and never comes back here.
    sink: Sink,
    clock: SharedClock,
}

/// MPD's error numbers.
#[derive(Debug, PartialEq, Eq)]
struct Refusal(u8, &'static str);
const BAD_ARGUMENT: Refusal = Refusal(2, "Bad argument");
const UNKNOWN: Refusal = Refusal(5, "unknown command");
const NO_SONG: Refusal = Refusal(50, "No such song");

impl Player {
    fn state(&self) -> MutexGuard<'_, State> {
        // The state is whole between any two statements that could panic.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self, part: &str) {
        self.changes.send_modify(|c| {
            if let Some(n) = c.of(part) {
                *n = n.wrapping_add(1);
            }
        });
    }

    fn on_report(&self, report: Report) {
        debug!("music assistant: player: {report:?}");
        let mut s = self.state();
        match report {
            Report::Started(id) if id == s.stream => {
                s.started = true;
                s.play = Mode::Play;
                // Another song than the one still shown, whatever it's called.
                if s.title.is_empty() {
                    (self.sink)(Command::NowPlaying(NowPlaying {
                        stream: id,
                        offset: Some(0.0),
                        ..Default::default()
                    }));
                }
            }
            Report::Ended(id) if id == s.stream => s.play = Mode::Stop,
            Report::Failed(id) if id == s.stream => {
                s.play = Mode::Stop;
                s.error = Some("Failed to play the stream");
            }
            Report::Paused if s.play == Mode::Play => s.play = Mode::Pause,
            Report::Resumed if s.play == Mode::Pause => s.play = Mode::Play,
            Report::StoppedHere if s.play != Mode::Stop => s.play = Mode::Stop,
            Report::SeekTo(secs) if s.play != Mode::Stop => {
                (self.sink)(Command::Seek(secs));
            }
            Report::Volume(percent) => {
                if s.volume != percent {
                    s.volume = percent;
                    self.changed("mixer");
                }
                return;
            }
            Report::StreamTitle(title) => {
                if s.title != title {
                    let (artist, song) = match title.split_once(" - ") {
                        Some((artist, song)) => (artist.trim(), song.trim()),
                        None => ("", title.trim()),
                    };
                    (self.sink)(Command::NowPlaying(NowPlaying {
                        stream: s.stream,
                        title: song.to_string(),
                        artist: artist.to_string(),
                        offset: Some(0.0),
                        ..Default::default()
                    }));
                    s.title = title;
                    self.changed("playlist");
                }
                return;
            }
            _ => return,
        }
        drop(s);
        self.changed("player");
    }

    fn stop(&self, s: &mut State) {
        if s.play != Mode::Stop {
            s.play = Mode::Stop;
            (self.sink)(Command::Stop);
            self.changed("player");
        }
    }

    fn play(&self, s: &mut State) -> Result<(), Refusal> {
        let url = s.url.clone().ok_or(NO_SONG)?;
        s.stream += 1;
        s.play = Mode::Play;
        s.started = false;
        s.title.clear();
        s.error = None;
        (self.sink)(Command::Load {
            stream: s.stream,
            url,
            autoplay: true,
        });
        self.changed("player");
        Ok(())
    }

    fn pause(&self, s: &mut State, pause: bool) {
        match (s.play, pause) {
            (Mode::Play, true) => {
                s.play = Mode::Pause;
                (self.sink)(Command::Pause);
            }
            (Mode::Pause, false) => {
                s.play = Mode::Play;
                (self.sink)(Command::Resume);
            }
            _ => return,
        }
        self.changed("player");
    }

    /// One command's answer, without the closing "OK".
    fn execute(&self, words: &[String]) -> Result<String, Refusal> {
        let arg = |n: usize| words.get(n).map(String::as_str);
        let mut s = self.state();
        let mut out = String::new();
        match arg(0).unwrap_or("") {
            // Any password will do: what counts is the address (see `allowed`).
            "ping" | "password" | "tagtypes" | "clearerror" | "binarylimit" => {}
            "clear" => {
                self.stop(&mut s);
                s.url = None;
                self.changed("playlist");
            }
            "add" | "addid" => {
                let url = arg(1).ok_or(BAD_ARGUMENT)?;
                if !crate::is_http(url) {
                    return Err(NO_SONG);
                }
                s.url = Some(url.to_string());
                s.song_id += 1;
                if arg(0) == Some("addid") {
                    out = format!("Id: {}\n", s.song_id);
                }
                self.changed("playlist");
            }
            // Without a number it goes on where it was.
            "play" | "playid" if arg(1).is_none() && s.play != Mode::Stop => {
                self.pause(&mut s, false);
            }
            "play" if !matches!(arg(1), None | Some("0" | "-1")) => return Err(BAD_ARGUMENT),
            "play" | "playid" => self.play(&mut s)?,
            "pause" => {
                let pause = match arg(1) {
                    Some("1") => true,
                    Some("0") => false,
                    None => s.play == Mode::Play,
                    Some(_) => return Err(BAD_ARGUMENT),
                };
                self.pause(&mut s, pause);
            }
            "stop" => self.stop(&mut s),
            "setvol" => {
                let percent = arg(1)
                    .and_then(|v| v.parse().ok())
                    .filter(|v| *v <= 100)
                    .ok_or(BAD_ARGUMENT)?;
                self.set_volume(&mut s, percent);
            }
            "volume" => {
                let by: i32 = arg(1).and_then(|v| v.parse().ok()).ok_or(BAD_ARGUMENT)?;
                let percent = i32::from(s.volume).saturating_add(by).clamp(0, 100) as u8;
                self.set_volume(&mut s, percent);
            }
            "getvol" => out = format!("volume: {}\n", s.volume),
            command @ ("seekcur" | "seek" | "seekid") => {
                let to = arg(if command == "seekcur" { 1 } else { 2 }).ok_or(BAD_ARGUMENT)?;
                let secs: f64 = to
                    .parse()
                    .ok()
                    .filter(|n: &f64| n.is_finite())
                    .ok_or(BAD_ARGUMENT)?;
                if s.play == Mode::Stop {
                    return Err(NO_SONG);
                }
                let relative = command == "seekcur" && to.starts_with(['+', '-']);
                let from = if relative { self.elapsed(&s) } else { 0.0 };
                (self.sink)(Command::Seek((from + secs).max(0.0)));
                self.changed("player");
            }
            "status" => out = self.status(&s),
            "currentsong" if s.play != Mode::Stop => out = song(&s),
            "playlistinfo" | "playlistid" | "plchanges" => out = song(&s),
            "currentsong" => {}
            "stats" => out = "artists: 0\nalbums: 0\nsongs: 0\nuptime: 0\nplaytime: 0\n".into(),
            "outputs" => {
                out = "outputid: 0\noutputname: Fjord\nplugin: mpv\noutputenabled: 1\n".into();
            }
            "commands" => {
                for command in COMMANDS {
                    out.push_str(&format!("command: {command}\n"));
                }
            }
            "notcommands" | "decoders" | "urlhandlers" => {}
            _ => return Err(UNKNOWN),
        }
        Ok(out)
    }

    fn set_volume(&self, s: &mut State, percent: u8) {
        // Always passed on: the app may not have started with this one.
        (self.sink)(Command::Volume(percent));
        if s.volume != percent {
            s.volume = percent;
            self.changed("mixer");
        }
    }

    fn elapsed(&self, s: &State) -> f64 {
        if s.started {
            position(&self.clock)
        } else {
            0.0
        }
    }

    fn status(&self, s: &State) -> String {
        let state = match s.play {
            Mode::Stop => "stop",
            Mode::Play => "play",
            Mode::Pause => "pause",
        };
        let mut out = format!(
            "volume: {}\nrepeat: 0\nrandom: 0\nsingle: 0\nconsume: 0\nplaylist: {}\n\
             playlistlength: {}\nstate: {state}\n",
            s.volume,
            self.changes.borrow().playlist.wrapping_add(1),
            u8::from(s.url.is_some()),
        );
        if s.play != Mode::Stop {
            let elapsed = self.elapsed(s);
            out.push_str(&format!(
                "song: 0\nsongid: {}\ntime: {}:0\nelapsed: {elapsed:.3}\n",
                s.song_id, elapsed as u64
            ));
        }
        if let Some(error) = s.error {
            out.push_str(&format!("error: {error}\n"));
        }
        out
    }
}

const COMMANDS: &[&str] = &[
    "add",
    "addid",
    "clear",
    "clearerror",
    "close",
    "commands",
    "currentsong",
    "getvol",
    "idle",
    "noidle",
    "outputs",
    "password",
    "pause",
    "ping",
    "play",
    "playid",
    "playlistid",
    "playlistinfo",
    "seek",
    "seekcur",
    "seekid",
    "setvol",
    "stats",
    "status",
    "stop",
    "volume",
];

fn song(s: &State) -> String {
    let Some(url) = &s.url else {
        return String::new();
    };
    let mut out = format!("file: {}\n", one_line(url));
    if !s.title.is_empty() {
        out.push_str(&format!("Title: {}\n", one_line(&s.title)));
    }
    out.push_str(&format!("Pos: 0\nId: {}\n", s.song_id));
    out
}

fn one_line(s: &str) -> String {
    s.replace(['\n', '\r'], " ")
}

// ── serve ─────────────────────────────────────────────────────────────────────
async fn serve(socket: TcpStream, player: &Player) -> Result<()> {
    socket.set_nodelay(true)?;
    let (rd, mut wr) = socket.into_split();
    let mut lines = Lines {
        rd,
        buf: Vec::new(),
    };
    let mut changes = player.changes.subscribe();
    let mut seen = *changes.borrow_and_update();
    wr.write_all(GREETING.as_bytes()).await?;
    loop {
        let line = lines.next().await?;
        let words = words(&line);
        let answer = match words.as_deref().map(|w| w.first().map_or("", |w| w)) {
            Some("close") => return Ok(()),
            Some(begin @ ("command_list_begin" | "command_list_ok_begin")) => {
                let each = begin == "command_list_ok_begin";
                let mut list = Vec::new();
                loop {
                    let line = lines.next().await?;
                    if line == "command_list_end" {
                        break;
                    }
                    ensure!(list.len() < LIST_MAX, "a command list without an end");
                    list.push(line);
                }
                command_list(player, &list, each)
            }
            Some("idle") => {
                let parts = &words.as_deref().unwrap_or_default()[1..];
                idle(&mut lines, &mut changes, &mut seen, parts).await?
            }
            // Its idle had just been answered.
            Some("noidle") => continue,
            _ => command_list(player, std::slice::from_ref(&line), false),
        };
        wr.write_all(answer.as_bytes()).await?;
    }
}

fn command_list(player: &Player, list: &[String], each: bool) -> String {
    let mut out = String::new();
    for (n, line) in list.iter().enumerate() {
        let words = words(line).unwrap_or_default();
        let name = words.first().map_or("", |w| w);
        let result = if words.is_empty() {
            Err(UNKNOWN)
        } else {
            player.execute(&words)
        };
        match result {
            Ok(answer) => {
                out.push_str(&answer);
                if each {
                    out.push_str("list_OK\n");
                }
            }
            Err(Refusal(code, why)) => {
                debug!("music assistant: MPD command {name:?} refused — {why}");
                // Its name only comes back when it's one.
                let name = if code == UNKNOWN.0 { "" } else { name };
                out.push_str(&format!("ACK [{code}@{n}] {{{name}}} {why}\n"));
                return out;
            }
        }
    }
    out.push_str("OK\n");
    out
}

/// Waits until one of `parts` (none = any) changed since this connection last heard of it, or until
/// "noidle".
async fn idle(
    lines: &mut Lines,
    changes: &mut watch::Receiver<Changes>,
    seen: &mut Changes,
    parts: &[String],
) -> Result<String> {
    loop {
        let mut now = *changes.borrow_and_update();
        let mut out = String::new();
        for part in ["player", "mixer", "playlist"] {
            if (parts.is_empty() || parts.iter().any(|p| p == part))
                && let (Some(now), Some(seen)) = (now.of(part), seen.of(part))
                && now != seen
            {
                *seen = *now;
                out.push_str(&format!("changed: {part}\n"));
            }
        }
        if !out.is_empty() {
            return Ok(out + "OK\n");
        }
        tokio::select! {
            changed = changes.changed() => changed?,
            line = lines.next() => {
                ensure!(line? == "noidle", "only noidle may follow idle");
                return Ok("OK\n".into());
            }
        }
    }
}

struct Lines {
    rd: OwnedReadHalf,
    /// What's read but not yet a whole line — kept here, so a cancelled `next` loses nothing.
    buf: Vec<u8>,
}

impl Lines {
    async fn next(&mut self) -> Result<String> {
        loop {
            if let Some(end) = self.buf.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=end).collect();
                // Every command begins like this, and no web request does: a page open in somebody's
                // browser at home can send one here, with commands in the lines that follow.
                ensure!(
                    line[0].is_ascii_lowercase(),
                    "that isn't an MPD client speaking"
                );
                return Ok(String::from_utf8_lossy(&line).trim().to_string());
            }
            ensure!(self.buf.len() <= LINE_MAX, "a line without an end");
            if self.rd.read_buf(&mut self.buf).await? == 0 {
                bail!("closed");
            }
        }
    }
}

/// `add "a \"quoted\" word"` → its words; None when a quote isn't closed.
fn words(line: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut chars = line.chars().peekable();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(first) = chars.next() else {
            return Some(out);
        };
        let mut word = String::new();
        if first == '"' {
            loop {
                match chars.next()? {
                    '"' => break,
                    '\\' => word.push(chars.next()?),
                    c => word.push(c),
                }
            }
        } else {
            word.push(first);
            while let Some(c) = chars.next_if(|c| !c.is_whitespace()) {
                word.push(c);
            }
        }
        out.push(word);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Clock;
    use tokio::io::{AsyncBufReadExt, BufReader};

    #[test]
    fn a_line_is_split_like_mpd_does() {
        let w = |s: &str| words(s).map(|w| w.join("|"));
        assert_eq!(w("play 0").as_deref(), Some("play|0"));
        assert_eq!(
            w(r#"add "http://server/a \"b\" \\c.mp3""#).as_deref(),
            Some(r#"add|http://server/a "b" \c.mp3"#)
        );
        assert_eq!(w(r#"password """#).as_deref(), Some("password|"));
        assert_eq!(w("").as_deref(), Some(""));
        assert_eq!(w(r#"add "open"#), None);
    }

    #[test]
    fn only_the_home_network_gets_in() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        for ok in [
            "127.0.0.1",
            "::1",
            "192.168.1.4",
            "10.0.0.2",
            "fd00::1",
            "fe80::1",
        ] {
            assert!(allowed(ip(ok), None), "{ok}");
        }
        for bad in ["203.0.113.7", "2001:db8::7"] {
            assert!(!allowed(ip(bad), None), "{bad}");
        }
        // With a server set, only that one (and this computer).
        let set = [ip("192.0.2.7")];
        assert!(allowed(ip("192.0.2.7"), Some(&set)));
        assert!(allowed(ip("127.0.0.1"), Some(&set)));
        assert!(!allowed(ip("192.168.1.4"), Some(&set)));
    }

    struct Client(BufReader<TcpStream>);

    impl Client {
        async fn connect(port: u16) -> Client {
            let mut c = Client(BufReader::new(
                TcpStream::connect(("127.0.0.1", port)).await.unwrap(),
            ));
            assert!(c.line().await.starts_with("OK MPD "));
            c
        }

        async fn line(&mut self) -> String {
            let mut line = String::new();
            let read = self.0.read_line(&mut line);
            tokio::time::timeout(Duration::from_secs(5), read)
                .await
                .expect("an answer")
                .unwrap();
            line.trim_end().to_string()
        }

        async fn send(&mut self, command: &str) {
            let line = format!("{command}\n");
            self.0.get_mut().write_all(line.as_bytes()).await.unwrap();
        }

        /// The whole answer, up to its OK or ACK.
        async fn ask(&mut self, command: &str) -> Vec<String> {
            self.send(command).await;
            self.answer().await
        }

        async fn answer(&mut self) -> Vec<String> {
            let mut out = Vec::new();
            loop {
                let line = self.line().await;
                let end = line == "OK" || line.starts_with("ACK ");
                out.push(line);
                if end {
                    return out;
                }
            }
        }
    }

    #[tokio::test]
    async fn a_song_as_music_assistant_plays_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let (reports, mut rx) = mpsc::unbounded_channel();
        let clock: SharedClock = Arc::new(Mutex::new(Clock::new()));
        let task = {
            let sink: Sink = Arc::new(move |c| {
                let _ = tx.send(c);
            });
            let clock = Arc::clone(&clock);
            tokio::spawn(async move { run_on(listener, None, port, sink, &mut rx, clock).await })
        };
        let mut next = async || {
            tokio::time::timeout(Duration::from_secs(5), commands.recv())
                .await
                .expect("a command")
                .unwrap()
        };
        assert_eq!(next().await, Command::Status(Status::Waiting { port }));
        let mut c = Client::connect(port).await;
        assert_eq!(next().await, Command::Status(Status::Connected));
        let mut waiting = Client::connect(port).await;
        waiting.send("idle player mixer playlist").await;

        // Only web addresses.
        assert_eq!(
            c.ask("add \"file:///etc/passwd\"").await,
            ["ACK [50@0] {add} No such song"]
        );
        assert_eq!(c.ask("play 0").await, ["ACK [50@0] {play} No such song"]);
        assert_eq!(c.ask("clear").await, ["OK"]);
        assert_eq!(waiting.answer().await, ["changed: playlist", "OK"]);
        assert_eq!(c.ask("add \"http://127.0.0.1/a.mp3\"").await, ["OK"]);
        assert_eq!(c.ask("play \"0\"").await, ["OK"]);
        assert_eq!(
            next().await,
            Command::Load {
                stream: 1,
                url: "http://127.0.0.1/a.mp3".into(),
                autoplay: true
            }
        );
        // What changed between two idles isn't lost.
        assert_eq!(
            waiting.ask("idle player mixer").await,
            ["changed: player", "OK"]
        );

        clock.lock().unwrap().secs = 42.0;
        let status = c.ask("status").await;
        assert!(status.contains(&"state: play".to_string()));
        assert!(
            status.contains(&"elapsed: 0.000".to_string()),
            "the song before"
        );
        reports.send(Report::Started(1)).unwrap();
        assert!(matches!(next().await, Command::NowPlaying(n) if n.title.is_empty()));
        assert_eq!(waiting.ask("idle player").await, ["changed: player", "OK"]);
        let status = c.ask("status").await;
        assert!(status.contains(&"elapsed: 42.000".to_string()));

        // The user's pause reaches the server; its own goes to the player.
        reports.send(Report::Paused).unwrap();
        assert_eq!(waiting.ask("idle player").await, ["changed: player", "OK"]);
        assert!(c.ask("status").await.contains(&"state: pause".to_string()));
        assert_eq!(c.ask("pause 0").await, ["OK"]);
        assert_eq!(next().await, Command::Resume);
        assert_eq!(c.ask("setvol 30").await, ["OK"]);
        assert_eq!(next().await, Command::Volume(30));
        assert_eq!(c.ask("seekcur 90").await, ["OK"]);
        assert_eq!(next().await, Command::Seek(90.0));
        reports
            .send(Report::StreamTitle("An artist - A song".into()))
            .unwrap();
        let Command::NowPlaying(now) = next().await else {
            panic!("a title");
        };
        assert_eq!(
            (now.artist.as_str(), now.title.as_str()),
            ("An artist", "A song")
        );

        // An earlier stream's end says nothing about this one.
        assert_eq!(c.ask("play 0").await, ["OK"]);
        assert!(matches!(next().await, Command::Load { stream: 2, .. }));
        reports.send(Report::Ended(1)).unwrap();
        reports.send(Report::Volume(31)).unwrap();
        assert_eq!(waiting.ask("idle mixer").await, ["changed: mixer", "OK"]);
        assert!(c.ask("status").await.contains(&"state: play".to_string()));
        assert_eq!(c.ask("stop").await, ["OK"]);
        assert_eq!(next().await, Command::Stop);

        // A web page's request ends there, whatever comes after its first line.
        let mut page = Client::connect(port).await;
        page.send("POST / HTTP/1.1\r\nHost: x\r\n\r\nclear\nsetvol 99")
            .await;
        let mut answer = String::new();
        let closed = page.0.read_to_string(&mut answer);
        let closed = tokio::time::timeout(Duration::from_secs(5), closed).await;
        assert!(closed.is_ok() && answer.is_empty(), "{answer}");
        assert!(c.ask("status").await.contains(&"volume: 31".to_string()));

        // Lists, unknown commands, an idle given up.
        assert_eq!(
            c.ask("command_list_ok_begin\nping\nnonsense\nping\ncommand_list_end")
                .await,
            ["list_OK", "ACK [5@1] {} unknown command"]
        );
        waiting.ask("idle").await;
        waiting.send("idle").await;
        assert_eq!(waiting.ask("noidle").await, ["OK"]);

        drop((c, waiting));
        assert_eq!(next().await, Command::Status(Status::Waiting { port }));
        task.abort();
    }
}
