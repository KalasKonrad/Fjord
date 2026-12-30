// ── fjord-app · web_browser.rs ────────────────────────────────────────────────
//   Opens a page in the person's own web browser (xdg-open), for what can only be done there: logging in
//   to Home Assistant (ma_library/login.rs).
//   open           any thread: checks the address, asks the desktop for the right to hand the focus over
//                  (else the browser can open behind a fullscreen Fjord), starts the browser
//   focus_token    the desktop's answer, from the window events (activity.rs)
//   page           pure: the address as the browser gets it; only http(s) ones (tested)
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::RefCell;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use slint::ComponentHandle;
use slint::winit_030::{WinitWindowAccessor, winit};
use tokio::sync::oneshot;
use tracing::debug;

use crate::MainWindow;

thread_local! {
    /// Who waits for the desktop's answer (UI thread).
    static ASKED: RefCell<Option<oneshot::Sender<String>>> = const { RefCell::new(None) };
}

/// The desktop answers at once, or not at all.
const TOKEN_TIMEOUT: Duration = Duration::from_millis(500);
/// xdg-open fails quickly; without a desktop of its own to ask it runs as long as the browser does.
const START_TIMEOUT: Duration = Duration::from_secs(4);

pub(crate) async fn open(window: &slint::Weak<MainWindow>, address: &str) -> Result<()> {
    let page = page(address).context("that isn't a web page")?;
    let token = ask_for_focus(window).await;
    debug!(
        "web browser: opening a page (focus handed over: {})",
        token.is_some()
    );
    let mut command = tokio::process::Command::new("xdg-open");
    command
        .arg(page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // The one Fjord itself may have been started with is used up.
    for name in ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"] {
        match &token {
            Some(token) => command.env(name, token),
            None => command.env_remove(name),
        };
    }
    let mut browser = command.spawn().context("no web browser (xdg-open)")?;
    if let Ok(ended) = tokio::time::timeout(START_TIMEOUT, browser.wait()).await {
        let status = ended?;
        if !status.success() {
            bail!("no web browser opened ({status})");
        }
    }
    Ok(())
}

async fn ask_for_focus(window: &slint::Weak<MainWindow>) -> Option<String> {
    use winit::platform::startup_notify::WindowExtStartupNotify;
    let (answer, answered) = oneshot::channel();
    let window = window.clone();
    slint::invoke_from_event_loop(move || {
        let asked = window
            .upgrade()
            .and_then(|w| {
                w.window()
                    .with_winit_window(|win| win.request_activation_token().is_ok())
            })
            .unwrap_or(false);
        // Not asked: `answer` is dropped, and nobody waits.
        if asked {
            ASKED.set(Some(answer));
        }
    })
    .ok()?;
    tokio::time::timeout(TOKEN_TIMEOUT, answered)
        .await
        .ok()?
        .ok()
}

pub(crate) fn focus_token(token: &winit::window::ActivationToken) {
    if let Some(waiting) = ASKED.take() {
        let _ = waiting.send(token.clone().into_raw());
    }
}

/// xdg-open takes no "--": what it gets has to start with http, and nothing else opens a browser.
fn page(address: &str) -> Option<String> {
    let url = reqwest::Url::parse(address).ok()?;
    let ok = matches!(url.scheme(), "http" | "https")
        && url.has_host()
        && url.username().is_empty()
        && url.password().is_none();
    ok.then(|| url.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_opened() {
        assert_eq!(
            page("https://home.example/auth/authorize?a=b c").as_deref(),
            Some("https://home.example/auth/authorize?a=b%20c")
        );
        assert!(page("http://192.0.2.7:8123/").is_some());
        for bad in [
            "",
            "--help",
            "file:///etc/passwd",
            "/etc/passwd",
            "javascript:alert(1)",
            "steam://run/1",
            "http://",
            "https://somebody:secret@home.example/",
        ] {
            assert_eq!(page(bad), None, "{bad}");
        }
    }
}
