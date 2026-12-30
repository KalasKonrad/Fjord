// ── fjord-music-assistant · browser.rs ───────────────────────────────────────
//   Signing in through Home Assistant, in the person's web browser: an account that came from there has
//   no password of its own. The server names the page to open, the person logs in to Home Assistant,
//   and the server sends the browser on to Fjord, which waits for it on this computer.
//   offered        whether this server lets people in through Home Assistant
//   BrowserLogin   one such sign-in: start → address (what the browser opens) → finish (waits, and swaps
//                  the sign-in it brings for a token of Fjord's own). Dropped = nothing listens any more
//   returned / read_request  the browser coming back; whoever else knocks there is sent away
//   Unit tests play the server and the browser on 127.0.0.1
// ─────────────────────────────────────────────────────────────────────────────
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::timeout;
use tracing::debug;

use crate::api::{Client, User};

/// As long as the server keeps a sign-in that was started.
const WAIT: Duration = Duration::from_secs(600);
/// A browser also opens connections it then doesn't use.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(20);
const REQUEST_MAX_BYTES: usize = 16 * 1024;
const MAX_CONNECTIONS: usize = 16;

/// The server's name for its way in through Home Assistant; None = it has none.
async fn provider(visitor: &Client) -> Result<Option<String>> {
    let v = visitor.call("auth/providers", json!({})).await?;
    let text = |p: &Value, key: &str| p.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    Ok(v.as_array().and_then(|list| {
        list.iter()
            .find(|p| text(p, "provider_type") == "homeassistant")
            .map(|p| text(p, "provider_id"))
            .filter(|id| !id.is_empty())
    }))
}

/// Whether the server at `base` lets people in through Home Assistant.
pub async fn offered(base: &str) -> bool {
    let asked = async { provider(&Client::new(base, "")?).await };
    match asked.await {
        Ok(found) => found.is_some(),
        Err(e) => {
            debug!("music assistant: its ways to sign in aren't known: {e:#}");
            false
        }
    }
}

/// A sign-in that was started and waits for the browser.
pub struct BrowserLogin {
    base: String,
    listener: TcpListener,
    /// Known to nobody but the server and the browser: another page that found the port can't sign
    /// Fjord in as somebody else.
    path: String,
    address: String,
}

impl BrowserLogin {
    /// `base` as `api::find_server` gave it.
    pub async fn start(base: &str) -> Result<BrowserLogin> {
        let visitor = Client::new(base, "")?;
        let Some(provider) = provider(&visitor).await? else {
            bail!("This Music Assistant isn't connected to Home Assistant — use Password or Token");
        };
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let secret = std::fs::read_to_string("/proc/sys/kernel/random/uuid")
            .context("this system has no random numbers")?;
        let path = format!("/{}", secret.trim());
        let back = format!("http://{}{path}", listener.local_addr()?);
        let v = visitor
            .call(
                "auth/authorization_url",
                json!({ "provider_id": provider, "return_url": back }),
            )
            .await?;
        let Some(address) = v.get("authorization_url").and_then(Value::as_str) else {
            let why = v.get("error").and_then(Value::as_str);
            bail!(
                "{}",
                why.unwrap_or("the server can't reach Home Assistant for this")
            );
        };
        Ok(BrowserLogin {
            base: base.into(),
            listener,
            path,
            address: address.into(),
        })
    }

    /// What the browser has to open. It came from the server: to be checked before it's used.
    pub fn address(&self) -> &str {
        &self.address
    }

    /// Waits for the browser; `name` is how Fjord's token is listed in the person's profile there.
    pub async fn finish(self, name: &str) -> Result<(Client, User)> {
        let Ok(returned) = timeout(WAIT, self.returned()).await else {
            bail!("Nobody logged in within ten minutes");
        };
        let (mut browser, short) = returned?;
        let answer = async {
            let person = Client::new(&self.base, &short)?.me().await?;
            let client = crate::api::own_token(&self.base, &short, name).await?;
            Ok((client, person))
        }
        .await;
        let (title, text) = if answer.is_ok() {
            (
                "You're signed in",
                "Close this window and go back to Fjord.",
            )
        } else {
            ("That didn't work", "Fjord says why. Close this window.")
        };
        respond(&mut browser, "200 OK", title, text).await;
        answer
    }

    /// The browser that came to the right address, with the sign-in it brought.
    async fn returned(&self) -> Result<(TcpStream, String)> {
        let mut requests = JoinSet::new();
        loop {
            tokio::select! {
                accepted = self.listener.accept(), if requests.len() < MAX_CONNECTIONS => {
                    let (stream, _) = accepted?;
                    requests.spawn(timeout(REQUEST_TIMEOUT, read_request(stream, self.path.clone())));
                }
                Some(done) = requests.join_next() => {
                    if let Ok(Ok(Some(found))) = done {
                        return Ok(found);
                    }
                }
            }
        }
    }
}

/// One request: the sign-in it carries, or None (and it's answered) when it isn't the one waited for.
async fn read_request(mut stream: TcpStream, path: String) -> Option<(TcpStream, String)> {
    let mut head = Vec::new();
    let mut chunk = [0; 2048];
    while !head.windows(4).any(|w| w == b"\r\n\r\n") {
        let n = stream.read(&mut chunk).await.ok()?;
        if n == 0 || head.len() + n > REQUEST_MAX_BYTES {
            return None;
        }
        head.extend_from_slice(&chunk[..n]);
    }
    let head = String::from_utf8_lossy(&head);
    let target = head
        .strip_prefix("GET ")
        .and_then(|rest| rest.split_whitespace().next());
    if let Some(code) = target.and_then(|t| code_in(t, &path)) {
        return Some((stream, code));
    }
    debug!("music assistant sign-in: a request that isn't the browser coming back");
    respond(&mut stream, "404 Not Found", "Nothing here", "").await;
    None
}

/// The sign-in in "/<path>?code=…".
fn code_in(target: &str, path: &str) -> Option<String> {
    let url = reqwest::Url::parse("http://127.0.0.1")
        .ok()?
        .join(target)
        .ok()?;
    if url.path() != path {
        return None;
    }
    url.query_pairs()
        .find(|(key, value)| key == "code" && !value.is_empty())
        .map(|(_, value)| value.into_owned())
}

async fn respond(stream: &mut TcpStream, status: &str, title: &str, text: &str) {
    let body = format!(
        "<!DOCTYPE html><html><head><meta charset=\"utf-8\"><title>Fjord</title></head>\
         <body style=\"font-family:sans-serif;text-align:center;margin-top:20vh\">\
         <h1>{title}</h1><p>{text}</p></body></html>"
    );
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // The person sees Fjord anyway.
    let _ = timeout(REQUEST_TIMEOUT, async {
        stream.write_all(answer.as_bytes()).await?;
        stream.shutdown().await
    })
    .await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::tests::server;

    /// What the browser gets for one address there.
    async fn visit(url: &str) -> (u16, String) {
        let res = reqwest::get(url).await.unwrap();
        (res.status().as_u16(), res.text().await.unwrap())
    }

    #[tokio::test]
    async fn the_browser_brings_the_sign_in_back() {
        let (base, asked) = server(|command, token| match (command, token) {
            ("auth/providers", "") => (
                200,
                json!([{ "provider_id": "builtin", "provider_type": "builtin" },
                       { "provider_id": "ha", "provider_type": "homeassistant" }]),
            ),
            ("auth/authorization_url", "") => (
                200,
                json!({ "authorization_url": "https://home.example/auth/authorize?state=x" }),
            ),
            ("auth/me", "short+1") => (200, json!({ "user_id": "u", "username": "usera" })),
            ("auth/token/create", "short+1") => (200, json!("long")),
            ("auth/logout", "short+1") => (200, Value::Null),
            other => panic!("{other:?}"),
        })
        .await;
        assert!(offered(&base).await);
        let login = BrowserLogin::start(&base).await.unwrap();
        assert_eq!(
            login.address(),
            "https://home.example/auth/authorize?state=x"
        );
        let args = asked.lock().unwrap().last().unwrap().1.clone();
        assert_eq!(args["provider_id"], "ha");
        let back = args["return_url"].as_str().unwrap().to_string();
        assert!(back.starts_with("http://127.0.0.1:"));

        let origin = back.rsplit_once('/').unwrap().0.to_string();
        let waiting = tokio::spawn(async move { login.finish("Fjord").await });
        // Opened by the browser, but nothing is asked there.
        let _idle = TcpStream::connect(origin.trim_start_matches("http://"))
            .await
            .unwrap();
        // Somebody who only knows the port, and the right address with nothing in it.
        for wrong in [
            format!("{origin}/?code=theirs"),
            format!("{origin}/favicon.ico"),
            back.clone(),
            format!("{back}?code="),
        ] {
            assert_eq!(visit(&wrong).await.0, 404, "{wrong}");
        }
        let (status, page) = visit(&format!("{back}?code=short%2B1")).await;
        assert!(status == 200 && page.contains("signed in"), "{page}");
        let (client, user) = waiting.await.unwrap().unwrap();
        assert_eq!((client.token(), user.name.as_str()), ("long", "usera"));
        assert_eq!(asked.lock().unwrap().last().unwrap().0, "auth/logout");
        // Nobody listens there any more.
        assert!(reqwest::get(&back).await.is_err());
    }

    #[tokio::test]
    async fn a_server_without_home_assistant_says_so() {
        let (base, _) = server(|_, _| {
            (
                200,
                json!([{ "provider_id": "builtin", "provider_type": "builtin" }]),
            )
        })
        .await;
        assert!(!offered(&base).await);
        let e = BrowserLogin::start(&base).await.err().unwrap();
        assert!(e.to_string().contains("Home Assistant"), "{e}");
        assert!(!offered("http://127.0.0.1:1").await);

        // It has it, but Home Assistant can't be reached.
        let (base, _) = server(|command, _| match command {
            "auth/providers" => (
                200,
                json!([{ "provider_id": "ha", "provider_type": "homeassistant" }]),
            ),
            _ => (
                200,
                json!({ "authorization_url": null, "error": "Provider does not support OAuth" }),
            ),
        })
        .await;
        let e = BrowserLogin::start(&base).await.err().unwrap();
        assert_eq!(e.to_string(), "Provider does not support OAuth");
    }

    #[tokio::test]
    async fn a_sign_in_the_server_does_not_know_is_an_error() {
        let (base, asked) = server(|command, _| match command {
            "auth/providers" => (
                200,
                json!([{ "provider_id": "ha", "provider_type": "homeassistant" }]),
            ),
            "auth/authorization_url" => {
                (200, json!({ "authorization_url": "https://home.example/" }))
            }
            _ => (
                401,
                json!({ "error_code": 20, "details": "Authentication required" }),
            ),
        })
        .await;
        let login = BrowserLogin::start(&base).await.unwrap();
        let back = asked.lock().unwrap().last().unwrap().1["return_url"].clone();
        let waiting = tokio::spawn(async move { login.finish("Fjord").await });
        let (_, page) = visit(&format!("{}?code=made-up", back.as_str().unwrap())).await;
        assert!(page.contains("didn't work"), "{page}");
        let e = waiting.await.unwrap().unwrap_err();
        assert!(crate::api::is_signed_out(&e));
    }
}
