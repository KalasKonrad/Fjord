// ── fjord-music-assistant · discovery.rs ─────────────────────────────────────
//   Finding the Squeezelite server: one UDP question to the typed host, or to the whole network
//   (a firewall may drop those answers: then the address has to be typed).
//   Server         where to connect, and its control port
//   find           the typed host (reachable or not: connecting tells), or whoever answers first
//   request / parse_answer  the "e…" question and "E…" answer: 4-byte key, 1-byte length, value
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashMap;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use tokio::net::UdpSocket;
use tracing::debug;

/// The Squeezelite port, both for the link and for discovery.
pub(crate) const SLIMPROTO_PORT: u16 = 3483;
/// Where the control port is unless the server says otherwise.
const DEFAULT_JSON_PORT: u16 = 9000;
const ANSWER_WAIT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Server {
    pub host: String,
    pub port: u16,
    pub json_port: u16,
}

pub(crate) async fn find(typed: Option<&str>) -> Result<Server> {
    find_at(typed, SLIMPROTO_PORT).await
}

async fn find_at(typed: Option<&str>, port: u16) -> Result<Server> {
    let asked = ask(typed.unwrap_or("255.255.255.255"), port, typed.is_none()).await;
    match (typed, asked) {
        (Some(host), Ok((_, answer))) => Ok(Server {
            host: host.to_string(),
            port,
            json_port: json_port(&answer),
        }),
        (Some(host), Err(e)) => {
            debug!("music assistant: no discovery answer from the set server ({e:#})");
            Ok(Server {
                host: host.to_string(),
                port,
                json_port: DEFAULT_JSON_PORT,
            })
        }
        (None, Ok((from, answer))) => Ok(Server {
            host: from,
            port,
            json_port: json_port(&answer),
        }),
        (None, Err(e)) => Err(e),
    }
}

async fn ask(host: &str, port: u16, broadcast: bool) -> Result<(String, HashMap<String, String>)> {
    let target = tokio::net::lookup_host((host, port))
        .await
        .context("address lookup")?
        .next()
        .context("unknown host")?;
    let local = if target.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let socket = UdpSocket::bind(local).await?;
    socket.set_broadcast(broadcast)?;
    socket.send_to(&request(), target).await?;
    let mut buf = [0u8; 1500];
    let wait = tokio::time::timeout(ANSWER_WAIT, async {
        loop {
            let (len, from) = socket.recv_from(&mut buf).await?;
            if let Some(answer) = parse_answer(&buf[..len]) {
                return anyhow::Ok((from.ip().to_string(), answer));
            }
        }
    });
    match wait.await {
        Ok(found) => found,
        Err(_) => bail!("no server answered"),
    }
}

fn request() -> Vec<u8> {
    let mut msg = b"e".to_vec();
    for key in [b"IPAD", b"NAME", b"JSON", b"VERS"] {
        msg.extend_from_slice(key);
        msg.push(0);
    }
    msg
}

fn parse_answer(data: &[u8]) -> Option<HashMap<String, String>> {
    let mut rest = data.strip_prefix(b"E")?;
    let mut out = HashMap::new();
    while rest.len() >= 5 {
        let len = usize::from(rest[4]);
        let value = rest.get(5..5 + len)?;
        out.insert(
            String::from_utf8_lossy(&rest[..4]).into_owned(),
            String::from_utf8_lossy(value).into_owned(),
        );
        rest = &rest[5 + len..];
    }
    Some(out)
}

fn json_port(answer: &HashMap<String, String>) -> u16 {
    answer
        .get("JSON")
        .and_then(|p| p.parse().ok())
        .unwrap_or(DEFAULT_JSON_PORT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_answer_is_read() {
        let mut msg = b"E".to_vec();
        for (key, value) in [("NAME", "Music Assistant"), ("JSON", "9001")] {
            msg.extend_from_slice(key.as_bytes());
            msg.push(value.len() as u8);
            msg.extend_from_slice(value.as_bytes());
        }
        let answer = parse_answer(&msg).unwrap();
        assert_eq!(answer["NAME"], "Music Assistant");
        assert_eq!(json_port(&answer), 9001);
        // Cut short, another message, or a server without a control port.
        assert_eq!(parse_answer(&msg[..msg.len() - 1]), None);
        assert_eq!(parse_answer(b"eIPAD\0"), None);
        assert_eq!(json_port(&HashMap::new()), DEFAULT_JSON_PORT);
    }

    #[tokio::test]
    async fn a_typed_server_tells_its_control_port() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = server.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            let (len, from) = server.recv_from(&mut buf).await.unwrap();
            assert_eq!(&buf[..len], b"eIPAD\0NAME\0JSON\0VERS\0");
            server.send_to(b"EJSON\x049100", from).await.unwrap();
        });
        let found = find_at(Some("127.0.0.1"), port).await.unwrap();
        assert_eq!(
            found,
            Server {
                host: "127.0.0.1".into(),
                port,
                json_port: 9100
            }
        );
    }
}
