// ── fjord-music-assistant · events.rs ────────────────────────────────────────
//   What changes on the server while somebody is signed in, over its WebSocket (/ws): a queue changed,
//   the library did. Fjord asks again for what it shows (api.rs) — the events only say when.
//   Event          Connected (also after a lost connection: anything may have changed), Away (no
//                  connection for a while), Queue(id), Library, Players, SignedOut (the token isn't
//                  valid any more — the listener ends)
//   Listener       connects again by itself (1 s → 60 s between tries); ends when dropped
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tracing::debug;

use crate::api::Client;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    Connected,
    /// The server can't be reached, and this isn't just a moment (told once until `Connected`).
    Away,
    /// The queue's songs, their order or which one plays.
    Queue(String),
    /// Something was added, removed or marked as a favorite.
    Library,
    /// A player came, went or changed its name.
    Players,
    SignedOut,
}

/// Gets every `Event`, on a Tokio thread.
pub type EventSink = Arc<dyn Fn(Event) + Send + Sync>;

pub struct Listener(tokio::task::AbortHandle);

impl Listener {
    pub fn start(rt: &tokio::runtime::Handle, client: &Client, sink: EventSink) -> Listener {
        let (base, token) = (client.base().to_string(), client.token().to_string());
        Listener(rt.spawn(run(base, token, sink)).abort_handle())
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// How long the connection may be silent: the server pings well within it.
const SILENCE: Duration = Duration::from_secs(90);
const ANSWER: Duration = Duration::from_secs(15);
/// Without a connection for this long the server counts as away: longer than its restart takes to
/// answer again after an update of its settings, and than a short network drop.
const AWAY: Duration = Duration::from_secs(20);

/// The connection between two tries.
struct Tries {
    wait: Duration,
    /// Since when there's no connection.
    lost: Option<Instant>,
    away: bool,
}

impl Tries {
    fn new() -> Tries {
        Tries {
            wait: Duration::from_secs(1),
            lost: Some(Instant::now()),
            away: false,
        }
    }

    fn connected(&mut self) {
        self.wait = Duration::from_secs(1);
        self.lost = None;
        self.away = false;
    }

    /// Another try failed or the connection was lost; true = the server is away now.
    fn failed(&mut self) -> bool {
        let gone = self.lost.get_or_insert_with(Instant::now).elapsed() >= AWAY;
        gone && !std::mem::replace(&mut self.away, true)
    }
}

async fn run(base: String, token: String, sink: EventSink) {
    let mut tries = Tries::new();
    loop {
        match listen(&base, &token, &sink, &mut tries).await {
            Ok(()) => {
                sink(Event::SignedOut);
                return;
            }
            Err(e) => debug!("music assistant events: {e:#} — again in {:?}", tries.wait),
        }
        if tries.failed() {
            sink(Event::Away);
        }
        tokio::time::sleep(tries.wait).await;
        tries.wait = (tries.wait * 2).min(Duration::from_secs(60));
    }
}

/// Until the connection is lost (Err), or the server doesn't take the token (Ok).
async fn listen(base: &str, token: &str, sink: &EventSink, tries: &mut Tries) -> Result<()> {
    // http → ws, https → wss
    let url = format!("ws{}/ws", base.strip_prefix("http").context("no address")?);
    let (mut ws, _) = tokio::time::timeout(ANSWER, tokio_tungstenite::connect_async(url))
        .await
        .context("no answer")??;
    let auth = json!({ "message_id": "auth", "command": "auth", "args": { "token": token } });
    ws.send(Message::text(auth.to_string())).await?;
    let mut signed_in = false;
    loop {
        let limit = if signed_in { SILENCE } else { ANSWER };
        let message = tokio::time::timeout(limit, ws.next())
            .await
            .context("nothing heard for a while")?
            .context("closed")??;
        let text = match message {
            Message::Text(text) => text,
            Message::Close(_) => bail!("closed by the server"),
            _ => continue,
        };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            continue;
        };
        if v.get("message_id").and_then(Value::as_str) == Some("auth") {
            match v.get("error_code").and_then(Value::as_i64) {
                None => {}
                Some(20 | 21 | 23) => return Ok(()),
                Some(code) => bail!("not signed in (error {code})"),
            }
            signed_in = true;
            tries.connected();
            sink(Event::Connected);
        } else if let Some(event) = read(&v) {
            sink(event);
        }
    }
}

/// The events Fjord shows something of. Left out: a playing song's position (every second, and Fjord
/// is the one that plays it) and "played" (every half minute while one plays).
fn read(v: &Value) -> Option<Event> {
    let id = || {
        v.get("object_id")
            .and_then(Value::as_str)
            .map(str::to_string)
    };
    match v.get("event")?.as_str()? {
        "queue_updated" | "queue_items_updated" | "queue_added" => id().map(Event::Queue),
        "media_item_added"
        | "media_item_updated"
        | "media_item_deleted"
        | "favorite_updated"
        | "music_sync_completed" => Some(Event::Library),
        "player_added" | "player_removed" | "player_config_updated" => Some(Event::Players),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn events_become_what_to_ask_for_again() {
        let e = |name: &str| read(&json!({ "event": name, "object_id": "q", "data": {} }));
        assert_eq!(e("queue_updated"), Some(Event::Queue("q".into())));
        assert_eq!(e("queue_items_updated"), Some(Event::Queue("q".into())));
        assert_eq!(e("queue_time_updated"), None);
        assert_eq!(e("media_item_played"), None);
        assert_eq!(e("media_item_deleted"), Some(Event::Library));
        assert_eq!(e("player_added"), Some(Event::Players));
        assert_eq!(e("something_new"), None);
        assert_eq!(read(&json!({ "event": "queue_updated" })), None);
        assert_eq!(read(&json!({ "message_id": "1" })), None);
    }

    /// A short drop isn't "away", a long one is, once.
    #[test]
    fn a_server_that_stays_gone_is_away() {
        let mut t = Tries::new();
        assert!(!t.failed(), "it has only just begun");
        t.lost = Instant::now().checked_sub(AWAY);
        assert!(t.failed());
        assert!(!t.failed(), "told already");
        t.connected();
        assert!(!t.failed(), "lost right now");
        t.lost = Instant::now().checked_sub(AWAY);
        assert!(t.failed());
    }

    /// Against a stand-in server: signs in, passes an event on, comes back after the connection is
    /// lost, and stops for good when the token isn't taken.
    #[tokio::test]
    async fn it_comes_back_and_stops_for_a_dead_token() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            for visit in 0..2 {
                let (s, _) = listener.accept().await.unwrap();
                let mut ws = tokio_tungstenite::accept_async(s).await.unwrap();
                ws.send(Message::text(json!({ "server_id": "s" }).to_string()))
                    .await
                    .unwrap();
                let Some(Ok(Message::Text(auth))) = ws.next().await else {
                    panic!("no sign-in");
                };
                assert!(auth.contains(r#""token":"t""#));
                let answer = if visit == 0 {
                    json!({ "message_id": "auth", "result": { "authenticated": true } })
                } else {
                    json!({ "message_id": "auth", "error_code": 20, "details": "no" })
                };
                ws.send(Message::text(answer.to_string())).await.unwrap();
                if visit == 0 {
                    let event = json!({ "event": "queue_updated", "object_id": "q", "data": null });
                    ws.send(Message::text(event.to_string())).await.unwrap();
                    ws.close(None).await.unwrap();
                }
            }
        });
        let heard = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&heard);
        let sink: EventSink = Arc::new(move |e| log.lock().unwrap().push(e));
        let client = Client::new(&base, "t").unwrap();
        let _l = Listener::start(&tokio::runtime::Handle::current(), &client, sink);
        for _ in 0..100 {
            if heard.lock().unwrap().len() >= 3 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(
            *heard.lock().unwrap(),
            [Event::Connected, Event::Queue("q".into()), Event::SignedOut]
        );
    }
}
