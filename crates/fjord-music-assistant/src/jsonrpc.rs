// ── fjord-music-assistant · jsonrpc.rs ───────────────────────────────────────
//   The Squeezelite server's control port (JSON-RPC, no sign-in): it answers for one player, named
//   by its MAC.
//   PlayerStatus   what the server says plays, parsed leniently (any field may be missing or null)
//   Worker         one request at a time, in order; status answers come back with the stream they were
//                  asked for. Ends when dropped
// ─────────────────────────────────────────────────────────────────────────────
use std::time::Duration;

use anyhow::{Context, Result};
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tracing::debug;

use crate::discovery::Server;
use crate::{Quality, Repeat};

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PlayerStatus {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub cover: Option<String>,
    pub duration: f64,
    /// Seconds into the song, whole ones.
    pub time: Option<f64>,
    pub quality: Option<Quality>,
    pub shuffle: bool,
    pub repeat: Repeat,
}

impl PlayerStatus {
    /// None when nothing is loaded there.
    fn parse(result: &Value) -> Option<PlayerStatus> {
        let song = result.get("playlist_loop")?.get(0)?;
        let text = |key: &str| song.get(key).and_then(Value::as_str).unwrap_or("").trim();
        let codec = text("type").to_ascii_lowercase();
        Some(PlayerStatus {
            title: text("title").to_string(),
            artist: text("artist").to_string(),
            album: text("album").to_string(),
            cover: Some(text("artwork_url").to_string()).filter(|u| crate::is_http(u)),
            duration: number(song.get("duration"))
                .or_else(|| number(result.get("duration")))
                .unwrap_or(0.0)
                .max(0.0),
            time: number(result.get("time")),
            quality: (!codec.is_empty()).then(|| Quality {
                codec,
                sample_rate: number(song.get("samplerate")).map(|n| n as u32),
                bits: number(song.get("samplesize")).map(|n| n as u32),
                kbps: song
                    .get("bitrate")
                    .and_then(Value::as_str)
                    .and_then(|b| b.trim_end_matches("kbps").trim().parse().ok()),
            }),
            shuffle: number(result.get("playlist shuffle")).is_some_and(|n| n > 0.0),
            repeat: match number(result.get("playlist repeat")) {
                Some(1.0) => Repeat::One,
                Some(2.0) => Repeat::All,
                _ => Repeat::Off,
            },
        })
    }
}

/// A number, also when it's sent as text.
fn number(v: Option<&Value>) -> Option<f64> {
    match v? {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n: &f64| n.is_finite())
}

enum Ask {
    Do(Value),
    Status(u64),
}

pub(crate) struct Worker {
    asks: mpsc::UnboundedSender<Ask>,
    pub answers: mpsc::UnboundedReceiver<(u64, PlayerStatus)>,
    task: tokio::task::AbortHandle,
}

impl Worker {
    pub(crate) fn start(server: &Server, mac: &str) -> Result<Worker> {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(5))
            .build()?;
        let host = if server.host.contains(':') {
            format!("[{}]", server.host)
        } else {
            server.host.clone()
        };
        let url = format!("http://{host}:{}/jsonrpc.js", server.json_port);
        let mac = mac.to_string();
        let (asks, mut rx) = mpsc::unbounded_channel();
        let (tx, answers) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            while let Some(ask) = rx.recv().await {
                let result = match &ask {
                    Ask::Do(command) => request(&http, &url, &mac, command).await.map(|_| ()),
                    Ask::Status(stream) => {
                        request(&http, &url, &mac, &json!(["status", "-", 1, "tags:al"]))
                            .await
                            .map(|v| {
                                if let Some(s) = v.get("result").and_then(PlayerStatus::parse) {
                                    let _ = tx.send((*stream, s));
                                }
                            })
                    }
                };
                if let Err(e) = result {
                    debug!("music assistant: control request failed — {e:#}");
                }
            }
        });
        Ok(Worker {
            asks,
            answers,
            task: task.abort_handle(),
        })
    }

    /// E.g. `json!(["button", "jump_fwd"])`.
    pub(crate) fn command(&self, command: Value) {
        debug!("music assistant: → {command}");
        let _ = self.asks.send(Ask::Do(command));
    }

    pub(crate) fn status(&self, stream: u64) {
        let _ = self.asks.send(Ask::Status(stream));
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Music Assistant answers "Invalid command" to the ones it handles as events (button, time,
/// playlist), so an error in the answer says nothing.
async fn request(http: &reqwest::Client, url: &str, mac: &str, command: &Value) -> Result<Value> {
    http.post(url)
        .json(&json!({ "id": 1, "method": "slim.request", "params": [mac, command] }))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("not a JSON answer")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_is_read() {
        let s = PlayerStatus::parse(&json!({
            "mode": "play", "time": 12, "duration": 201, "playlist repeat": 2, "playlist shuffle": 1,
            "playlist_loop": [{
                "title": "A song", "artist": "An artist", "album": "An album",
                "artwork_url": "http://server:8097/cover.jpg", "duration": 201,
                "type": "flac", "samplerate": "96000", "samplesize": "24", "bitrate": "2100kbps",
            }],
        }))
        .unwrap();
        assert_eq!(
            (s.title.as_str(), s.duration, s.time),
            ("A song", 201.0, Some(12.0))
        );
        assert_eq!(s.cover.as_deref(), Some("http://server:8097/cover.jpg"));
        assert_eq!((s.shuffle, s.repeat), (true, Repeat::All));
        assert_eq!(
            s.quality,
            Some(Quality {
                codec: "flac".into(),
                sample_rate: Some(96000),
                bits: Some(24),
                kbps: Some(2100)
            })
        );
    }

    #[test]
    fn missing_and_empty_fields_are_fine() {
        let s = PlayerStatus::parse(&json!({
            "playlist_loop": [{ "title": null, "duration": "", "artwork_url": "file:///x" }],
        }))
        .unwrap();
        assert_eq!(s, PlayerStatus::default());
        assert_eq!(PlayerStatus::parse(&json!({ "playlist_loop": [] })), None);
        assert_eq!(PlayerStatus::parse(&json!({})), None);
    }
}
