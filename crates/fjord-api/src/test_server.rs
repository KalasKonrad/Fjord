// ── fjord-api · test_server.rs ───────────────────────────────────────────────
//   server  tests only: a client (user "u", token "t", device "d") whose server is on this
//           machine and answers each request line with the test's status + JSON
// ─────────────────────────────────────────────────────────────────────────────
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::JellyfinClient;

/// A stand-in for the server on this machine; `answer` gets the request line.
pub(crate) async fn server(answer: fn(&str) -> (u16, Value)) -> JellyfinClient {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut conn, _)) = listener.accept().await {
            let mut raw = Vec::new();
            while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                let mut buf = [0u8; 1024];
                let n = conn.read(&mut buf).await.unwrap();
                assert!(n > 0, "the request ended early");
                raw.extend_from_slice(&buf[..n]);
            }
            let (status, body) = answer(String::from_utf8_lossy(&raw).lines().next().unwrap_or(""));
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            conn.write_all((head + &body).as_bytes()).await.unwrap();
        }
    });
    let text = String::from;
    JellyfinClient::new(url.parse().unwrap(), text("u"), text("t"), text("d")).unwrap()
}
