// ── fjord-music-assistant · slimproto.rs ─────────────────────────────────────
//   Squeezelite's protocol ("slimproto"), as Music Assistant's server speaks it (aioslimproto):
//   Fjord connects, says hello, and the server sends stream addresses; the player's answers (STAT
//   messages) move its queue on. What plays, and the buttons, go over jsonrpc.rs.
//   run            the link's task: find the server, one session, again after a pause
//   Session        one connection, with the stream that plays and the one queued after it: on_frame (server → Command), on_report (Report → STAT / request),
//                  on_status (what plays, and where in the song the stream started: a place other than
//                  the known one counts once the server said it twice — at a song's start it still names
//                  the previous song's)
//   Strm           the "strm" message, parsed; Strm::url = the stream's address
//   Frames         the server's messages off the socket
//   hello / stat / packet  the player's messages
//   volume_percent / volume_gain  the server's gain → its 0–100, by its own curve
//   How a song goes: strm s → STMc (got it) → STMl (opened, only when asked to wait) → strm u → STMs
//   (sound) → STMd (received to the end: the server sends the next, strm s without a stop before) →
//   STMs … or STMu (ended, nothing after it).
// ─────────────────────────────────────────────────────────────────────────────
use std::net::{IpAddr, Ipv4Addr};
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
use tokio::sync::mpsc;
use tokio::time::Instant;
use tracing::{debug, info};

use crate::discovery::{self, Server};
use crate::jsonrpc::{PlayerStatus, Worker};
use crate::{Command, NowPlaying, Repeat, Report, SharedClock, Sink, Status, position};

pub(crate) struct Identity {
    pub mac: [u8; 6],
    pub name: String,
}

const RETRY_FIRST: Duration = Duration::from_secs(3);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// The server asks for a sign of life every 5 s: this long without one, and it's gone (the
/// computer slept, a cable).
const SILENCE: Duration = Duration::from_secs(20);
/// What plays is asked for again this often (shuffle, repeat, a jump made elsewhere).
const REFRESH: Duration = Duration::from_secs(5);
/// The server's position counts whole seconds and trails a little; further off means the stream
/// started inside the song.
const OFFSET_TOLERANCE: f64 = 3.0;
/// The server's position right after a change of songs is asked for again after this long.
const SECOND_LOOK: Duration = Duration::from_millis(2500);

// ── run ───────────────────────────────────────────────────────────────────────
pub(crate) async fn run(
    me: Identity,
    server: Option<String>,
    sink: Sink,
    mut reports: mpsc::UnboundedReceiver<Report>,
    clock: SharedClock,
) {
    let mut shown = Status::Searching;
    sink(Command::Status(shown.clone()));
    let started = Instant::now();
    let mut streams = 0;
    let mut wait = RETRY_FIRST;
    loop {
        let mut connected = false;
        let result = async {
            let server = discovery::find(server.as_deref()).await?;
            session(
                &server,
                &me,
                &sink,
                &mut reports,
                &clock,
                started,
                &mut streams,
                &mut connected,
            )
            .await
        }
        .await;
        let why = match result {
            // The app is gone.
            Ok(()) => return,
            Err(e) => format!("{e:#}"),
        };
        if connected {
            info!("music assistant: connection lost — {why}");
            wait = RETRY_FIRST;
        } else {
            debug!("music assistant: not connected — {why}");
        }
        let status = Status::Unreachable(why);
        if status != shown || connected {
            shown = status;
            sink(Command::Status(shown.clone()));
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(RETRY_MAX);
    }
}

#[allow(clippy::too_many_arguments)] // the link's own state, only passed on here
async fn session(
    server: &Server,
    me: &Identity,
    sink: &Sink,
    reports: &mut mpsc::UnboundedReceiver<Report>,
    clock: &SharedClock,
    started: Instant,
    streams: &mut u64,
    connected: &mut bool,
) -> Result<()> {
    let socket = tokio::time::timeout(
        Duration::from_secs(10),
        TcpStream::connect((server.host.as_str(), server.port)),
    )
    .await
    .context("no answer")?
    .context("couldn't connect")?;
    socket.set_nodelay(true)?;
    let peer = socket.peer_addr()?.ip();
    let mac = mac_text(&me.mac);
    let (rd, wr) = socket.into_split();
    let mut frames = Frames {
        rd,
        buf: Vec::with_capacity(1024),
    };
    let mut s = Session {
        wr,
        peer,
        name: me.name.clone(),
        sink: sink.clone(),
        clock: clock.clone(),
        started,
        streams,
        control: Worker::start(server, &mac)?,
        playing: None,
        queued: None,
        volume: None,
        volume_set_here: None,
        seek: None,
        resume_at: None,
        refresh_at: None,
        now_playing: None,
    };
    // What the player reported while nobody was connected is old news.
    while reports.try_recv().is_ok() {}
    s.send(b"HELO", &hello(&me.mac)).await?;
    let mut heard = Instant::now();
    loop {
        let far = Instant::now() + Duration::from_secs(3600);
        let (resume_at, refresh_at) = (s.resume_at.unwrap_or(far), s.refresh_at.unwrap_or(far));
        tokio::select! {
            frame = frames.next() => {
                let (op, data) = frame?;
                heard = Instant::now();
                if !*connected {
                    // It answers only a player it takes (one with our MAC may still be there).
                    *connected = true;
                    info!("music assistant: connected as a Squeezelite player");
                    (s.sink)(Command::Status(Status::Connected));
                    // A song from an earlier connection: this server doesn't know it plays.
                    (s.sink)(Command::Stop);
                }
                s.on_frame(&op, &data).await?;
            }
            report = reports.recv() => match report {
                Some(report) => s.on_report(report).await?,
                None => return Ok(()),
            },
            Some((stream, status)) = s.control.answers.recv() => s.on_status(stream, status),
            _ = tokio::time::sleep_until(resume_at) => {
                s.resume_at = None;
                (s.sink)(Command::Resume);
            }
            _ = tokio::time::sleep_until(refresh_at) => {
                s.refresh_at = None;
                if let Some(playing) = &s.playing {
                    s.control.status(playing.id);
                    s.refresh_at = Some(Instant::now() + REFRESH);
                }
            }
            _ = tokio::time::sleep_until(heard + SILENCE) => bail!("the server went silent"),
        }
    }
}

// ── Session ───────────────────────────────────────────────────────────────────
struct Stream {
    id: u64,
    started: Option<Instant>,
    /// Where in the song it started.
    offset: f64,
    offset_known: bool,
    /// Another start the server's position spoke for, once.
    offset_claim: Option<f64>,
}

impl Stream {
    /// The server says the song is at `server_time`, the player that this stream has played for
    /// `position`. Around a change of songs the server can still name the previous song's position,
    /// so a start other than the known one counts only when it is said twice. False: ask again.
    fn on_position(&mut self, server_time: f64, position: f64) -> bool {
        let start = song_offset(server_time, position, self.offset);
        let agreed = self
            .offset_claim
            .take()
            .is_some_and(|claim| (claim - start).abs() <= OFFSET_TOLERANCE);
        if start != self.offset && !agreed {
            self.offset_claim = Some(start);
            return false;
        }
        self.offset = start;
        self.offset_known = true;
        true
    }
}

struct Session<'a> {
    wr: OwnedWriteHalf,
    peer: IpAddr,
    name: String,
    sink: Sink,
    clock: SharedClock,
    /// The player's own millisecond clock counts from here.
    started: Instant,
    streams: &'a mut u64,
    control: Worker,
    /// What plays (or is about to, alone).
    playing: Option<Stream>,
    /// What follows it without a gap.
    queued: Option<Stream>,
    volume: Option<u8>,
    volume_set_here: Option<Instant>,
    /// A jump asked for in Fjord: the stream the server answers with starts there.
    seek: Option<(f64, Instant)>,
    resume_at: Option<Instant>,
    refresh_at: Option<Instant>,
    now_playing: Option<NowPlaying>,
}

impl Session<'_> {
    async fn on_frame(&mut self, op: &[u8; 4], data: &[u8]) -> Result<()> {
        match op {
            b"strm" => return self.on_strm(&Strm::parse(data)?).await,
            // The name, asked for without a new value.
            b"setd" if data == [0] => {
                let mut answer = vec![0];
                answer.extend_from_slice(self.name.as_bytes());
                answer.push(0);
                self.send(b"SETD", &answer).await?;
            }
            b"audg" if data.len() >= 18 => {
                let gain = u32::from_be_bytes([data[10], data[11], data[12], data[13]]);
                let percent = volume_percent(gain);
                // The answer to a change made in Fjord may be older than the last one made there.
                let echo = self
                    .volume_set_here
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(1));
                if !echo && self.volume != Some(percent) {
                    self.volume = Some(percent);
                    (self.sink)(Command::Volume(percent));
                }
            }
            // Power, display, codec, "go on" and server version: nothing to do, mpv finds out itself.
            _ => {}
        }
        Ok(())
    }

    async fn on_strm(&mut self, strm: &Strm) -> Result<()> {
        match strm.command {
            b's' => {
                let url = strm.url(self.peer)?;
                *self.streams += 1;
                let stream = *self.streams;
                let autoplay = matches!(strm.autostart, b'1' | b'3');
                let seek = self
                    .seek
                    .take()
                    .filter(|(_, at)| at.elapsed() < Duration::from_secs(10))
                    .map(|(to, _)| to);
                let follows = self.playing.is_some();
                let new = Stream {
                    id: stream,
                    started: None,
                    offset: seek.unwrap_or(0.0),
                    // The next song of a queue begins at its beginning.
                    offset_known: seek.is_some() || follows,
                    offset_claim: None,
                };
                if follows {
                    self.queued = Some(new);
                } else {
                    self.playing = Some(new);
                }
                debug!(
                    "music assistant: stream {stream} ({}, autoplay={autoplay})",
                    if follows { "next" } else { "now" }
                );
                self.resume_at = None;
                self.stat(b"STMc", 0).await?;
                (self.sink)(if follows {
                    Command::Enqueue {
                        stream,
                        url,
                        autoplay,
                    }
                } else {
                    Command::Load {
                        stream,
                        url,
                        autoplay,
                    }
                });
                if !follows {
                    // What's coming, before it sounds.
                    self.control.status(stream);
                }
            }
            b'q' | b'f' => {
                if self.forget() {
                    debug!("music assistant: stop");
                    (self.sink)(Command::Stop);
                    self.stat(b"STMf", 0).await?;
                }
            }
            // With an interval both are small corrections between rooms that play together.
            b'p' if strm.replay_gain == 0 => (self.sink)(Command::Pause),
            b'u' => {
                let ahead = strm.replay_gain.wrapping_sub(self.jiffies()) as i32;
                if strm.replay_gain != 0 && (1..=10_000).contains(&ahead) {
                    self.resume_at =
                        Some(Instant::now() + Duration::from_millis(ahead.unsigned_abs().into()));
                } else {
                    (self.sink)(Command::Resume);
                }
            }
            b't' => self.stat(b"STMt", strm.replay_gain).await?,
            other => debug!("music assistant: strm {:?} ignored", char::from(other)),
        }
        Ok(())
    }

    /// Nothing plays anymore. False when nothing did.
    fn forget(&mut self) -> bool {
        self.resume_at = None;
        self.refresh_at = None;
        self.queued = None;
        self.playing.take().is_some()
    }

    /// Whether `stream` is the one the server asked for last: only that one's reports count. With a
    /// successor on its way, the server would take an "ended" for the end of that one.
    fn is_last(&self, stream: u64) -> bool {
        let last = self.queued.as_ref().or(self.playing.as_ref());
        last.is_some_and(|s| s.id == stream)
    }

    async fn on_report(&mut self, report: Report) -> Result<()> {
        debug!("music assistant: player: {report:?}");
        match report {
            Report::Ready(id) if self.is_last(id) => self.stat(b"STMl", 0).await?,
            Report::Started(id) if self.is_last(id) => {
                if let Some(next) = self.queued.take() {
                    self.playing = Some(next);
                }
                if let Some(playing) = &mut self.playing {
                    playing.started = Some(Instant::now());
                }
                self.stat(b"STMs", 0).await?;
                self.refresh_at = Some(Instant::now() + Duration::from_millis(200));
            }
            Report::Buffered(id) if self.is_last(id) => self.stat(b"STMd", 0).await?,
            Report::Ended(id) if self.is_last(id) => {
                self.forget();
                self.stat(b"STMu", 0).await?;
            }
            Report::Failed(id) if self.is_last(id) => {
                self.forget();
                self.stat(b"STMn", 0).await?;
                self.stat(b"STMu", 0).await?;
            }
            Report::Ready(_)
            | Report::Started(_)
            | Report::Buffered(_)
            | Report::Ended(_)
            | Report::Failed(_)
            | Report::StreamTitle(_) => {}
            Report::Paused => self.stat(b"STMp", 0).await?,
            Report::Resumed => self.stat(b"STMr", 0).await?,
            Report::StoppedHere => {
                self.forget();
                self.control.command(json!(["stop"]));
            }
            Report::Volume(percent) => {
                self.volume = Some(percent);
                self.volume_set_here = Some(Instant::now());
                self.control.command(json!(["mixer", "volume", percent]));
            }
            Report::SeekTo(secs) => {
                let secs = secs.max(0.0).floor();
                self.seek = Some((secs, Instant::now()));
                self.control.command(json!(["time", secs as u64]));
            }
            Report::PlayOn(secs) => {
                self.seek = Some((secs.max(0.0).floor(), Instant::now()));
                self.control.command(json!(["play"]));
            }
            Report::Next => self.control.command(json!(["button", "jump_fwd"])),
            Report::Previous => self.control.command(json!(["button", "jump_rew"])),
            Report::Shuffle(on) => {
                self.control
                    .command(json!(["playlist", "shuffle", u8::from(on)]));
                self.refresh_soon();
            }
            Report::Repeat(repeat) => {
                let mode = match repeat {
                    Repeat::Off => 0,
                    Repeat::One => 1,
                    Repeat::All => 2,
                };
                self.control.command(json!(["playlist", "repeat", mode]));
                self.refresh_soon();
            }
        }
        Ok(())
    }

    fn refresh_soon(&mut self) {
        if self.playing.is_some() {
            self.refresh_at = Some(Instant::now() + Duration::from_millis(500));
        }
    }

    fn on_status(&mut self, stream: u64, status: PlayerStatus) {
        let position = position(&self.clock);
        let Some(s) = self.playing.as_mut().filter(|s| s.id == stream) else {
            return;
        };
        // Until its sound has run for a moment, the server's position is the previous song's.
        let settled = s
            .started
            .is_some_and(|at| at.elapsed() >= Duration::from_secs(1));
        if let (true, Some(time)) = (settled, status.time) {
            if !s.on_position(time, position) {
                self.refresh_at = Some(Instant::now() + SECOND_LOOK);
            }
        } else if s.started.is_some() {
            self.refresh_at = Some(Instant::now() + Duration::from_millis(1300));
        }
        let now = NowPlaying {
            stream,
            title: status.title,
            artist: status.artist,
            album: status.album,
            cover: status.cover,
            duration: status.duration,
            offset: s.offset_known.then_some(s.offset),
            quality: status.quality,
            shuffle: status.shuffle,
            repeat: status.repeat,
        };
        if self.now_playing.as_ref() != Some(&now) {
            self.now_playing = Some(now.clone());
            (self.sink)(Command::NowPlaying(now));
        }
    }

    /// Milliseconds on the player's clock (it wraps after 49 days, like the protocol's).
    fn jiffies(&self) -> u32 {
        self.started.elapsed().as_millis() as u32
    }

    async fn stat(&mut self, event: &[u8; 4], server_time: u32) -> Result<()> {
        let secs = if self.playing.is_some() {
            position(&self.clock)
        } else {
            0.0
        };
        let data = stat(event, self.jiffies(), secs, server_time);
        self.send(b"STAT", &data).await
    }

    async fn send(&mut self, op: &[u8; 4], data: &[u8]) -> Result<()> {
        self.wr
            .write_all(&packet(op, data))
            .await
            .context("couldn't send")
    }
}

/// Where in the song the stream started: `known`, unless the server's position in the song says
/// otherwise.
fn song_offset(server_time: f64, stream_position: f64, known: f64) -> f64 {
    if (server_time - (known + stream_position)).abs() <= OFFSET_TOLERANCE {
        known
    } else {
        (server_time - stream_position).max(0.0).round()
    }
}

// ── Messages ──────────────────────────────────────────────────────────────────
struct Strm {
    command: u8,
    autostart: u8,
    https: bool,
    /// Milliseconds: an interval, a moment on the player's clock, or a number to send back.
    replay_gain: u32,
    port: u16,
    ip: Ipv4Addr,
    request: String,
}

impl Strm {
    fn parse(data: &[u8]) -> Result<Strm> {
        ensure!(data.len() >= 24, "a cut-off strm message");
        Ok(Strm {
            command: data[0],
            autostart: data[1],
            https: data[11] & 0x20 != 0,
            replay_gain: u32::from_be_bytes([data[14], data[15], data[16], data[17]]),
            port: u16::from_be_bytes([data[18], data[19]]),
            ip: Ipv4Addr::new(data[20], data[21], data[22], data[23]),
            request: String::from_utf8_lossy(&data[24..]).into_owned(),
        })
    }

    /// The stream's address, put together from the request the player is told to send. An address of
    /// 0 means the server itself.
    fn url(&self, server: IpAddr) -> Result<String> {
        let path = self
            .request
            .lines()
            .next()
            .and_then(|line| line.strip_prefix("GET "))
            .and_then(|line| line.split(' ').next())
            .filter(|path| path.starts_with('/'))
            .context("a strm message without a request")?;
        if self.https {
            // The name, for the certificate.
            let host = self
                .request
                .lines()
                .find_map(|line| line.strip_prefix("Host: "))
                .map(str::trim)
                .filter(|h| !h.is_empty() && !h.contains(['/', '@', ' ']))
                .context("an https stream without a host")?;
            return Ok(format!("https://{host}{path}"));
        }
        let ip = if self.ip.is_unspecified() {
            server
        } else {
            IpAddr::V4(self.ip)
        };
        Ok(format!(
            "http://{}{path}",
            std::net::SocketAddr::new(ip, self.port)
        ))
    }
}

struct Frames {
    rd: OwnedReadHalf,
    /// What's read but not yet a whole message — kept here, so a cancelled `next` loses nothing.
    buf: Vec<u8>,
}

impl Frames {
    /// The next message: 2-byte length, 4-byte name, data.
    async fn next(&mut self) -> Result<([u8; 4], Vec<u8>)> {
        loop {
            if self.buf.len() >= 2 {
                let len = usize::from(u16::from_be_bytes([self.buf[0], self.buf[1]]));
                ensure!(len >= 4, "a message without a name");
                if self.buf.len() >= 2 + len {
                    let op = [self.buf[2], self.buf[3], self.buf[4], self.buf[5]];
                    let data = self.buf[6..2 + len].to_vec();
                    self.buf.drain(..2 + len);
                    return Ok((op, data));
                }
            }
            if self.rd.read_buf(&mut self.buf).await? == 0 {
                bail!("the server closed the connection");
            }
        }
    }
}

fn packet(op: &[u8; 4], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(8 + data.len());
    out.extend_from_slice(op);
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(data);
    out
}

/// What the player is (12 = a software player) and can do. Music Assistant offers FLAC, WAV and MP3
/// up to the sample rate named here.
fn hello(mac: &[u8; 6]) -> Vec<u8> {
    let mut data = vec![12, 0];
    data.extend_from_slice(mac);
    // uuid (16), wlan channels (2), bytes received (8), language (2): none.
    data.resize(36, 0);
    data.extend_from_slice(
        concat!(
            "Model=squeezelite,AccuratePlayPoints=1,HasDigitalOut=1,HasPolarityInversion=1,",
            "Firmware=",
            env!("CARGO_PKG_VERSION"),
            ",ModelName=Fjord,MaxSampleRate=192000,aac,ogg,flc,aif,pcm,mp3"
        )
        .as_bytes(),
    );
    data
}

fn stat(event: &[u8; 4], jiffies: u32, secs: f64, server_time: u32) -> Vec<u8> {
    const BUFFER: u32 = 2 * 1024 * 1024;
    let mut d = Vec::with_capacity(53);
    d.extend_from_slice(event);
    d.extend_from_slice(&[0, 0, 0]); // header lines, two unused
    d.extend_from_slice(&BUFFER.to_be_bytes());
    d.extend_from_slice(&0u32.to_be_bytes()); // stream buffer used
    d.extend_from_slice(&0u64.to_be_bytes()); // bytes received
    d.extend_from_slice(&0xffffu16.to_be_bytes()); // wired
    d.extend_from_slice(&jiffies.to_be_bytes());
    d.extend_from_slice(&BUFFER.to_be_bytes());
    d.extend_from_slice(&0u32.to_be_bytes()); // output buffer used
    d.extend_from_slice(&(secs as u32).to_be_bytes());
    d.extend_from_slice(&0u16.to_be_bytes()); // voltage
    d.extend_from_slice(&((secs * 1000.0) as u64 as u32).to_be_bytes());
    d.extend_from_slice(&server_time.to_be_bytes());
    d.extend_from_slice(&0u16.to_be_bytes()); // error code
    d
}

pub(crate) fn mac_text(mac: &[u8; 6]) -> String {
    mac.map(|b| format!("{b:02x}")).join(":")
}

// ── volume_percent ────────────────────────────────────────────────────────────
/// The server's volume (0–100) behind a gain it sent: the nearest on its own curve.
fn volume_percent(gain: u32) -> u8 {
    (0..=100)
        .min_by_key(|percent| volume_gain(*percent).abs_diff(gain))
        .unwrap_or(100)
}

/// The gain aioslimproto sends to a software player (16.16 fixed point, 65536 = full): −74 dB at
/// 0, −37 dB at 25, 0 dB at 100, in coarser steps above −30 dB.
fn volume_gain(percent: u8) -> u32 {
    if percent == 0 {
        return 0;
    }
    let v = f64::from(percent);
    let db = if percent > 25 {
        37.0 / 75.0 * (v - 100.0)
    } else {
        37.0 / 25.0 * v - 74.0
    };
    let gain = 10f64.powf(db / 20.0);
    if db >= -30.0 {
        ((gain * 256.0 + 0.5) as u32) * 256
    } else {
        (gain * 65536.0 + 0.5) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_volume_is_the_servers() {
        for percent in 0..=100u8 {
            let got = volume_percent(volume_gain(percent));
            // Two of its steps can share a gain.
            assert!(got.abs_diff(percent) <= 1, "{percent} came back as {got}");
            assert_eq!(volume_gain(got), volume_gain(percent));
        }
        assert_eq!(volume_percent(65536), 100);
        assert_eq!(volume_percent(0), 0);
        // Louder than full, from another server's curve.
        assert_eq!(volume_percent(90_000), 100);
    }

    fn strm(command: u8, flags: u8, ip: [u8; 4], request: &str) -> Vec<u8> {
        let mut d = vec![command, b'2'];
        d.extend_from_slice(b"f????");
        d.extend_from_slice(&[64, b'0', 0, b'0', flags, 20, 0]);
        d.extend_from_slice(&7u32.to_be_bytes());
        d.extend_from_slice(&8097u16.to_be_bytes());
        d.extend_from_slice(&ip);
        d.extend_from_slice(request.as_bytes());
        d
    }

    #[test]
    fn a_stream_address_is_put_together() {
        let server = "192.0.2.1".parse().unwrap();
        let url = |flags, ip, request: &str| {
            Strm::parse(&strm(b's', flags, ip, request))
                .unwrap()
                .url(server)
                .ok()
        };
        let get = "GET /single/a/b.flac?x=1 HTTP/1.0\r\nHost: music.example:8097\r\n\r\n";
        assert_eq!(
            url(0, [192, 0, 2, 9], get).as_deref(),
            Some("http://192.0.2.9:8097/single/a/b.flac?x=1")
        );
        assert_eq!(
            url(0, [0; 4], get).as_deref(),
            Some("http://192.0.2.1:8097/single/a/b.flac?x=1")
        );
        assert_eq!(
            url(0x20, [192, 0, 2, 9], get).as_deref(),
            Some("https://music.example:8097/single/a/b.flac?x=1")
        );
        assert_eq!(url(0, [0; 4], "GET song.flac HTTP/1.0\r\n"), None);
        assert_eq!(url(0, [0; 4], ""), None);
        assert!(Strm::parse(&[b's'; 10]).is_err());
    }

    #[test]
    fn the_messages_have_the_protocols_sizes() {
        // event + 47 bytes the server unpacks + the error code
        let s = stat(b"STMt", 0x0102_0304, 61.5, 99);
        assert_eq!(s.len(), 4 + 47 + 2);
        assert_eq!(&s[25..29], &[1, 2, 3, 4], "the player's clock");
        assert_eq!(&s[37..41], &61u32.to_be_bytes(), "seconds");
        assert_eq!(&s[43..47], &61_500u32.to_be_bytes(), "milliseconds");
        assert_eq!(
            &s[47..51],
            &99u32.to_be_bytes(),
            "the server's number, echoed"
        );
        let h = hello(&[2, 0, 0, 0, 0, 1]);
        assert_eq!(&h[2..8], &[2, 0, 0, 0, 0, 1]);
        assert!(h[36..].starts_with(b"Model=squeezelite,"));
        assert_eq!(packet(b"BYE!", &[1])[..8], *b"BYE!\0\0\0\x01");
    }

    #[test]
    fn a_stream_from_inside_the_song_is_noticed() {
        // The same, up to the server's whole seconds and delay.
        assert_eq!(song_offset(12.0, 12.8, 0.0), 0.0);
        assert_eq!(song_offset(72.0, 12.4, 60.0), 60.0);
        // A jump to 1:30 made in Music Assistant.
        assert_eq!(song_offset(92.0, 2.0, 0.0), 90.0);
        // Back to the start.
        assert_eq!(song_offset(2.0, 2.0, 90.0), 0.0);
    }

    #[test]
    fn the_previous_songs_position_is_not_believed() {
        let mut s = Stream {
            id: 2,
            started: None,
            offset: 0.0,
            offset_known: true,
            offset_claim: None,
        };
        // Just after the change the server still names the end of the song before.
        assert!(!s.on_position(27.0, 1.3));
        assert_eq!(s.offset, 0.0);
        assert!(s.on_position(4.0, 3.8));
        assert_eq!(s.offset, 0.0);
        // A jump made there is said again.
        assert!(!s.on_position(92.0, 2.0));
        assert!(s.on_position(94.0, 4.5));
        assert_eq!(s.offset, 90.0);
        // Two different claims in a row are no agreement.
        assert!(!s.on_position(200.0, 5.0));
        assert!(!s.on_position(30.0, 6.0));
        assert_eq!(s.offset, 90.0);
    }

    /// The server's side of a session: the player's socket, and a control port that names the song.
    struct Server {
        socket: TcpStream,
        song: std::sync::Arc<std::sync::Mutex<String>>,
        commands: mpsc::UnboundedReceiver<String>,
    }

    impl Server {
        async fn message(&mut self, op: &[u8; 4], data: &[u8]) {
            let mut out = ((4 + data.len()) as u16).to_be_bytes().to_vec();
            out.extend_from_slice(op);
            out.extend_from_slice(data);
            self.socket.write_all(&out).await.unwrap();
        }

        async fn read(&mut self) -> ([u8; 4], Vec<u8>) {
            let read = async {
                let mut head = [0; 8];
                self.socket.read_exact(&mut head).await.unwrap();
                let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]);
                let mut data = vec![0; len as usize];
                self.socket.read_exact(&mut data).await.unwrap();
                ([head[0], head[1], head[2], head[3]], data)
            };
            tokio::time::timeout(Duration::from_secs(5), read)
                .await
                .expect("a message")
        }

        async fn event(&mut self) -> String {
            let (op, data) = self.read().await;
            assert_eq!(&op, b"STAT");
            String::from_utf8_lossy(&data[..4]).into_owned()
        }
    }

    /// Answers every control request with `song`, and passes the commands on.
    async fn control(
        listener: tokio::net::TcpListener,
        song: std::sync::Arc<std::sync::Mutex<String>>,
        commands: mpsc::UnboundedSender<String>,
    ) {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = Vec::new();
            while !buf.ends_with(b"}") && socket.read_buf(&mut buf).await.unwrap() > 0 {}
            let text = String::from_utf8(buf).unwrap();
            let ask: serde_json::Value =
                serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
            assert_eq!(ask["params"][0], "02:00:00:00:00:01");
            if ask["params"][1][0] != "status" {
                commands.send(ask["params"][1].to_string()).unwrap();
            }
            let title = song.lock().unwrap().clone();
            let body = json!({ "result": { "playlist_loop": [{ "title": title }] } }).to_string();
            let answer = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
            socket.write_all(answer.as_bytes()).await.unwrap();
        }
    }

    #[tokio::test]
    async fn songs_follow_each_other() {
        let tcp = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let http = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = discovery::Server {
            host: "127.0.0.1".into(),
            port: tcp.local_addr().unwrap().port(),
            json_port: http.local_addr().unwrap().port(),
        };
        let song = std::sync::Arc::new(std::sync::Mutex::new("First".to_string()));
        let (tx, asked) = mpsc::unbounded_channel();
        tokio::spawn(control(http, song.clone(), tx));
        let (tx, mut commands) = mpsc::unbounded_channel();
        let sink: Sink = std::sync::Arc::new(move |c| {
            let _ = tx.send(c);
        });
        let (reports, mut rx) = mpsc::unbounded_channel();
        // From before the connection: nobody's business anymore.
        reports.send(Report::Ended(7)).unwrap();
        let task = tokio::spawn(async move {
            let me = Identity {
                mac: [2, 0, 0, 0, 0, 1],
                name: "Fjord".into(),
            };
            let clock = std::sync::Arc::new(std::sync::Mutex::new(crate::Clock::new()));
            let (mut streams, mut connected) = (0, false);
            let now = Instant::now();
            session(
                &address,
                &me,
                &sink,
                &mut rx,
                &clock,
                now,
                &mut streams,
                &mut connected,
            )
            .await
        });
        let mut server = Server {
            socket: tcp.accept().await.unwrap().0,
            song,
            commands: asked,
        };
        let mut next = async || {
            tokio::time::timeout(Duration::from_secs(5), commands.recv())
                .await
                .expect("a command")
                .unwrap()
        };
        assert_eq!(&server.read().await.0, b"HELO");
        server.message(b"setd", &[0]).await;
        assert_eq!(server.read().await, (*b"SETD", b"\0Fjord\0".to_vec()));
        assert_eq!(next().await, Command::Status(Status::Connected));
        assert_eq!(next().await, Command::Stop);

        // A song that waits for the server's go.
        let get = "GET /a.flac HTTP/1.0\r\n\r\n";
        let start = strm(b's', 0, [0; 4], get);
        server.message(b"strm", &start).await;
        assert_eq!(server.event().await, "STMc");
        let Command::Load {
            stream: 1,
            url,
            autoplay: false,
        } = next().await
        else {
            panic!("a song");
        };
        assert_eq!(url, "http://127.0.0.1:8097/a.flac");
        reports.send(Report::Ready(1)).unwrap();
        assert_eq!(server.event().await, "STMl");
        assert!(
            matches!(next().await, Command::NowPlaying(n) if (n.stream, n.title.as_str()) == (1, "First"))
        );
        let mut go = strm(b'u', 0, [0; 4], "");
        go[14..18].fill(0);
        server.message(b"strm", &go).await;
        assert_eq!(next().await, Command::Resume);
        reports.send(Report::Started(1)).unwrap();
        assert_eq!(server.event().await, "STMs");

        // The next one comes without a stop, and the first one's end isn't reported then.
        reports.send(Report::Buffered(1)).unwrap();
        assert_eq!(server.event().await, "STMd");
        let mut follow = start.clone();
        follow[1] = b'3';
        server.message(b"strm", &follow).await;
        assert_eq!(server.event().await, "STMc");
        // What plays is still the first song's.
        assert!(matches!(
            next().await,
            Command::Enqueue {
                stream: 2,
                autoplay: true,
                ..
            }
        ));
        *server.song.lock().unwrap() = "Second".into();
        reports.send(Report::Ended(1)).unwrap();
        reports.send(Report::Started(2)).unwrap();
        assert_eq!(server.event().await, "STMs");
        assert!(
            matches!(next().await, Command::NowPlaying(n) if (n.stream, n.title.as_str()) == (2, "Second"))
        );

        // Stopped by the server: once, for its flush and its stop.
        server.message(b"strm", &strm(b'f', 0, [0; 4], "")).await;
        server.message(b"strm", &strm(b'q', 0, [0; 4], "")).await;
        assert_eq!(server.event().await, "STMf");
        assert_eq!(next().await, Command::Stop);

        // The user's buttons go to the control port.
        reports.send(Report::Next).unwrap();
        reports.send(Report::SeekTo(61.7)).unwrap();
        for expected in [r#"["button","jump_fwd"]"#, r#"["time",61]"#] {
            assert_eq!(server.commands.recv().await.unwrap(), expected);
        }
        // The stream that answers a jump starts there.
        server.message(b"strm", &start).await;
        assert_eq!(server.event().await, "STMc");
        assert!(matches!(next().await, Command::Load { stream: 3, .. }));
        assert!(matches!(next().await, Command::NowPlaying(n) if n.offset == Some(61.0)));

        // Stopped by the server after a long pause: the rest starts where it was.
        server.message(b"strm", &strm(b'q', 0, [0; 4], "")).await;
        assert_eq!(server.event().await, "STMf");
        assert_eq!(next().await, Command::Stop);
        reports.send(Report::PlayOn(30.9)).unwrap();
        assert_eq!(server.commands.recv().await.unwrap(), r#"["play"]"#);
        server.message(b"strm", &start).await;
        assert_eq!(server.event().await, "STMc");
        assert!(matches!(next().await, Command::Load { stream: 4, .. }));
        assert!(matches!(next().await, Command::NowPlaying(n) if n.offset == Some(30.0)));

        drop(server);
        assert!(task.await.unwrap().is_err(), "the connection is gone");
    }
}
