// ── fjord-app · ma_library/login.rs ──────────────────────────────────────────
//   Signing a profile in to Music Assistant (the dialog: ui/ma_sign_in.slint, AppState.ma-sign-in-*):
//   a login to Home Assistant in the web browser or user name and password become a token of Fjord's own,
//   or one made in Music Assistant is typed. The password is never kept; the token is stored encrypted
//   (ProfileSettings.ma_token).
//   wire           open / close / the zones / the three ways / Sign In / sign-out
//   Attempt        one press of Sign In: its answer counts only while that opening of the dialog is
//                  still up, in the same session, and nothing else was started since
//   pick / stop_waiting  another way: the browser's login isn't waited for any more
//   sign_in        the address (typed, or the server found at home) → who signed in there
//   HaveNoPassword a refused password where people come in through Home Assistant: says so
//   commit         the answer into the profile, and the account started
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use fjord_music_assistant::api::{self, Client, User};
use fjord_music_assistant::browser::{self, BrowserLogin};
use slint::{ComponentHandle, Global, SharedString};
use tracing::{debug, info, warn};

use super::Ctx;
use crate::config::{FjordState, save_config};
use crate::{AppState, MainWindow, short_error, show_toast};

thread_local! {
    /// Counts the openings of the dialog and the sign-ins given up (UI thread).
    static VISIT: Cell<u32> = const { Cell::new(0) };
    /// The sign-in that runs, to end it with the dialog: nothing listens for the browser then (UI thread).
    static RUNNING: RefCell<Option<tokio::task::AbortHandle>> = const { RefCell::new(None) };
}

/// AppState.ma-sign-in-method.
const HOME_ASSISTANT: i32 = 0;
const PASSWORD: i32 = 1;
const TOKEN: i32 = 2;

/// What was typed.
struct Typed {
    address: String,
    how: How,
}

enum How {
    HomeAssistant,
    Password { user: String, password: String },
    Token(String),
}

#[derive(Clone)]
struct Attempt {
    visit: u32,
    session: Option<Arc<fjord_api::JellyfinClient>>,
}

impl Attempt {
    fn start(state: &Mutex<FjordState>) -> Self {
        Self {
            visit: VISIT.get(),
            session: state.lock().unwrap().client.clone(),
        }
    }

    /// UI thread, first thing when the answer arrives.
    fn wanted(&self, state: &Mutex<FjordState>, g: &AppState) -> bool {
        let same_session = match (&self.session, &state.lock().unwrap().client) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        let wanted = same_session && g.get_show_ma_sign_in() && VISIT.get() == self.visit;
        if !wanted {
            debug!("music assistant sign-in: closed meanwhile — the answer is dropped");
        }
        wanted
    }
}

pub(super) fn wire(window: &MainWindow, ctx: &Ctx) {
    let g = AppState::get(window);
    let c = ctx.clone();
    g.on_open_ma_sign_in(move || {
        let Some(w) = c.window.upgrade() else { return };
        let g = AppState::get(&w);
        let address = {
            let s = c.state.lock().unwrap();
            let used = s.config.active().ma_url.clone();
            if used.is_empty() {
                s.config.device.music_assistant_server.clone()
            } else {
                used
            }
        };
        give_up();
        empty(&g);
        g.set_ma_sign_in_address(address.into());
        g.set_ma_sign_in_method(HOME_ASSISTANT);
        g.set_ma_sign_in_zone(4); // the address is known, or found
        g.set_show_ma_sign_in(true);
        g.invoke_refocus();
    });
    let ww = window.as_weak();
    g.on_close_ma_sign_in(move || {
        if let Some(w) = ww.upgrade() {
            close(&AppState::get(&w));
        }
    });
    let ww = window.as_weak();
    g.on_ma_sign_in_step(move |by| {
        if let Some(w) = ww.upgrade() {
            step(&AppState::get(&w), by);
        }
    });
    let ww = window.as_weak();
    g.on_ma_sign_in_pick(move |method| {
        if let Some(w) = ww.upgrade() {
            pick(&AppState::get(&w), method);
        }
    });
    let c = ctx.clone();
    g.on_ma_sign_in_submit(move || submit(&c));
    let c = ctx.clone();
    g.on_ma_sign_out(move || sign_out(&c));
}

/// Nothing typed is kept once the dialog is gone.
fn empty(g: &AppState) {
    g.set_ma_sign_in_address(SharedString::new());
    g.set_ma_sign_in_user(SharedString::new());
    g.set_ma_sign_in_password(SharedString::new());
    g.set_ma_sign_in_token(SharedString::new());
    g.set_ma_sign_in_error(SharedString::new());
    g.set_ma_sign_in_busy(false);
    g.set_ma_sign_in_waiting(false);
}

/// Whatever sign-in runs: its answer doesn't count any more, and nothing waits for the browser.
fn give_up() {
    VISIT.set(VISIT.get() + 1);
    if let Some(running) = RUNNING.take() {
        running.abort();
    }
}

/// The browser's login isn't waited for any more (one that already came back goes on).
fn stop_waiting(g: &AppState) {
    if g.get_ma_sign_in_waiting() {
        give_up();
        g.set_ma_sign_in_waiting(false);
        g.set_ma_sign_in_busy(false);
    }
}

fn pick(g: &AppState, method: i32) {
    if !(HOME_ASSISTANT..=TOKEN).contains(&method) || method == g.get_ma_sign_in_method() {
        return;
    }
    stop_waiting(g);
    g.set_ma_sign_in_method(method);
    g.set_ma_sign_in_error(SharedString::new());
}

/// The dialog's one way out.
fn close(g: &AppState) {
    give_up();
    g.set_show_ma_sign_in(false);
    empty(g);
    g.set_show_onscreen_keyboard(false);
    g.set_onscreen_keyboard_target(SharedString::new());
    g.set_onscreen_keyboard_cursor(0);
    g.invoke_refocus();
}

/// reset_session_state: another profile's dialog must not stay (UI thread).
pub(super) fn reset(g: &AppState) {
    give_up();
    g.set_show_ma_sign_in(false);
    g.set_show_ma_sign_out_confirm(false);
    empty(g);
}

/// Up or down in the dialog. The text fields take the native focus themselves (DialogField).
fn step(g: &AppState, by: i32) {
    let zones = crate::keys::stops(&g.get_ma_sign_in_zones());
    let zone = g.get_ma_sign_in_zone();
    let at = zones.iter().position(|z| *z == zone).unwrap_or(0) as i32;
    let Some(next) = zones.get((at + by).clamp(0, zones.len() as i32 - 1) as usize) else {
        return;
    };
    g.set_ma_sign_in_zone(*next);
    if matches!(next, -1 | 1 | 4) {
        g.invoke_refocus();
    }
}

fn submit(ctx: &Ctx) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let g = AppState::get(&w);
    // Waiting for the browser: it's opened again.
    stop_waiting(&g);
    if g.get_ma_sign_in_busy() {
        return;
    }
    let typed = match typed(&g) {
        Ok(typed) => typed,
        Err(what) => {
            g.set_ma_sign_in_error(what.into());
            return;
        }
    };
    g.set_ma_sign_in_error(SharedString::new());
    g.set_ma_sign_in_busy(true);
    let attempt = Attempt::start(&ctx.state);
    let ctx = ctx.clone();
    let running = ctx.rt.clone().spawn(async move {
        let answer = match typed.how {
            How::HomeAssistant => in_the_browser(&ctx, typed.address, &attempt).await,
            _ => sign_in(typed).await,
        };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            if !attempt.wanted(&ctx.state, &g) {
                return;
            }
            g.set_ma_sign_in_busy(false);
            g.set_ma_sign_in_waiting(false);
            match answer {
                Ok((client, user)) => commit(&ctx, &g, &client, &user),
                Err(e) => {
                    warn!("music assistant sign-in: {e:#}");
                    let text = match e.downcast_ref::<HaveNoPassword>() {
                        Some(refused) => refused.to_string(),
                        None => short_error(&e),
                    };
                    g.set_ma_sign_in_error(text.into());
                }
            }
        });
    });
    RUNNING.set(Some(running.abort_handle()));
}

fn typed(g: &AppState) -> Result<Typed, &'static str> {
    let address = g.get_ma_sign_in_address().trim().to_string();
    if !address.is_empty() && api::candidates(&address).is_empty() {
        return Err("That isn't an address");
    }
    let method = g.get_ma_sign_in_method();
    let how = if method == HOME_ASSISTANT {
        How::HomeAssistant
    } else if method == PASSWORD {
        let user = g.get_ma_sign_in_user().trim().to_string();
        if user.is_empty() {
            return Err("Type your user name in Music Assistant");
        }
        How::Password {
            user,
            password: g.get_ma_sign_in_password().to_string(),
        }
    } else {
        // A pasted one may come with line breaks.
        let token: String = g.get_ma_sign_in_token().split_whitespace().collect();
        if token.is_empty() {
            return Err("Type a token from Music Assistant");
        }
        How::Token(token)
    };
    Ok(Typed { address, how })
}

/// Where the server is: typed, or found at home.
async fn server_at(address: String) -> Result<String> {
    let address = if address.is_empty() {
        fjord_music_assistant::find_host()
            .await
            .context("No server found on the home network — type its address")?
    } else {
        address
    };
    let (base, server) = api::find_server(&api::candidates(&address)).await?;
    debug!("music assistant sign-in: version {}", server.version);
    Ok(base)
}

/// Opens Home Assistant's login in the web browser and waits until the person is through.
async fn in_the_browser(ctx: &Ctx, address: String, attempt: &Attempt) -> Result<(Client, User)> {
    let base = server_at(address).await?;
    let login = BrowserLogin::start(&base).await?;
    crate::web_browser::open(&ctx.window, login.address())
        .await
        .context("Couldn't open a web browser — use Password or Token")?;
    let (c, attempt) = (ctx.clone(), attempt.clone());
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = c.window.upgrade() {
            let g = AppState::get(&w);
            if attempt.wanted(&c.state, &g) {
                g.set_ma_sign_in_waiting(true);
            }
        }
    });
    login.finish(&crate::music_assistant::player_name()).await
}

/// The server refused the password, and it's one where people come in through Home Assistant: such an
/// account has none of its own.
#[derive(Debug)]
struct HaveNoPassword(String);

impl std::fmt::Display for HaveNoPassword {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} An account from Home Assistant has no password here: choose Home Assistant above.",
            self.0
        )
    }
}

impl std::error::Error for HaveNoPassword {}

async fn sign_in(typed: Typed) -> Result<(Client, User)> {
    let base = server_at(typed.address).await?;
    match typed.how {
        How::HomeAssistant => unreachable!("in_the_browser"),
        How::Password { user, password } => {
            let name = crate::music_assistant::player_name();
            match api::sign_in(&base, &user, &password, &name).await {
                Err(e) if api::is_refused(&e) && browser::offered(&base).await => {
                    Err(HaveNoPassword(short_error(&e)).into())
                }
                answer => answer,
            }
        }
        How::Token(token) => {
            let client = Client::new(&base, &token)?;
            let user = client.me().await.map_err(|e| {
                if api::is_signed_out(&e) {
                    anyhow::anyhow!("The server doesn't know that token")
                } else {
                    e
                }
            })?;
            Ok((client, user))
        }
    }
}

fn commit(ctx: &Ctx, g: &AppState, client: &Client, user: &User) {
    let cfg = {
        let mut s = ctx.state.lock().unwrap();
        let p = s.config.active_mut();
        p.ma_url = client.base().into();
        p.ma_token = client.token().into();
        p.ma_user = user.name.clone();
        s.config.clone()
    };
    save_config(&cfg);
    info!("music assistant sign-in: done");
    close(g);
    super::restart(&ctx.state, &ctx.window, &ctx.rt);
    let host = fjord_music_assistant::host_of(client.base()).unwrap_or_default();
    let message = if client.base().starts_with("http://") && !api::is_home_host(&host) {
        "Signed in to Music Assistant — without encryption, the server didn't answer over https"
            .into()
    } else {
        format!("Signed in to Music Assistant as {}", user.name)
    };
    show_toast(ctx.window.clone(), message);
}

/// Settings' Sign Out: gone here at once, then the token ends on the server too.
fn sign_out(ctx: &Ctx) {
    let account = ctx.account();
    let cfg = {
        let mut s = ctx.state.lock().unwrap();
        let p = s.config.active_mut();
        p.ma_token.clear();
        p.ma_user.clear();
        s.config.clone()
    };
    save_config(&cfg);
    super::restart(&ctx.state, &ctx.window, &ctx.rt);
    let Some(account) = account else { return };
    let ww = ctx.window.clone();
    ctx.rt.spawn(async move {
        if let Err(e) = account.client.sign_out().await
            && !api::is_signed_out(&e)
        {
            warn!("music assistant sign-out: {e:#}");
            show_toast(
                ww,
                format!(
                    "Signed out — Music Assistant didn't confirm it ({})",
                    short_error(&e)
                ),
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The dialog through the real window: what's missing is said and nothing is sent; what was typed
    /// is gone when it closes, and an answer that comes after that signs nobody in.
    #[test]
    fn the_dialog_keeps_nothing_and_drops_late_answers() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(FjordState::new()));
        state.lock().unwrap().config.device.music_assistant_server = "music.example".into();
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        wire(&w, &ctx);

        g.invoke_open_ma_sign_in();
        assert!(g.get_show_ma_sign_in());
        assert_eq!(g.get_ma_sign_in_address(), "music.example");
        g.invoke_ma_sign_in_pick(PASSWORD);
        g.invoke_ma_sign_in_submit();
        assert!(g.get_ma_sign_in_error().contains("user name"));
        g.invoke_ma_sign_in_pick(TOKEN);
        assert_eq!(g.get_ma_sign_in_error(), "");
        g.invoke_ma_sign_in_submit();
        assert!(g.get_ma_sign_in_error().contains("token"));
        g.set_ma_sign_in_token(" a\nb ".into());
        g.set_ma_sign_in_address("two words".into());
        g.invoke_ma_sign_in_submit();
        assert!(g.get_ma_sign_in_error().contains("address"));
        assert!(!g.get_ma_sign_in_busy());
        g.set_ma_sign_in_address("".into());
        assert!(matches!(typed(&g).unwrap().how, How::Token(t) if t == "ab"));

        g.set_ma_sign_in_password("secret".into());
        let attempt = Attempt::start(&state);
        assert!(attempt.wanted(&state, &g));
        g.invoke_close_ma_sign_in();
        assert!(!attempt.wanted(&state, &g));
        assert_eq!(g.get_ma_sign_in_password(), "");
        assert_eq!(g.get_ma_sign_in_token(), "");
        g.invoke_open_ma_sign_in();
        assert!(!attempt.wanted(&state, &g), "opened again: another attempt");
    }

    /// Up and Down reach every zone there is, and stop at the ends.
    #[test]
    fn the_keys_walk_the_dialog() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        for (method, count) in [(HOME_ASSISTANT, 4), (PASSWORD, 6), (TOKEN, 5)] {
            g.set_ma_sign_in_method(method);
            let zones = crate::keys::stops(&g.get_ma_sign_in_zones());
            assert_eq!(zones.len(), count, "{zones:?}");
            g.set_ma_sign_in_zone(zones[0]);
            step(&g, -1);
            let mut walked = vec![g.get_ma_sign_in_zone()];
            for _ in 1..zones.len() {
                step(&g, 1);
                walked.push(g.get_ma_sign_in_zone());
            }
            assert_eq!(walked, zones);
            step(&g, 1);
            assert_eq!(Some(&g.get_ma_sign_in_zone()), zones.last());
        }
    }

    /// While the browser is open: another way, the browser again and closing all end the waiting, and
    /// what it still brings signs nobody in.
    #[test]
    fn the_browsers_login_is_given_up() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(FjordState::new()));
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        wire(&w, &ctx);
        let waiting = || {
            g.invoke_open_ma_sign_in();
            assert_eq!(g.get_ma_sign_in_method(), HOME_ASSISTANT);
            let task = rt.spawn(std::future::pending::<()>());
            RUNNING.set(Some(task.abort_handle()));
            g.set_ma_sign_in_busy(true);
            g.set_ma_sign_in_waiting(true);
            (Attempt::start(&state), task)
        };
        let ended = |(attempt, task): (Attempt, tokio::task::JoinHandle<()>)| {
            assert!(!attempt.wanted(&state, &g));
            assert!(rt.block_on(task).unwrap_err().is_cancelled());
            assert!(!g.get_ma_sign_in_waiting() && !g.get_ma_sign_in_busy());
        };
        let key = |key: &str| crate::keys::handle_ma_sign_in_keys(&g, key, false);

        let run = waiting();
        g.set_ma_sign_in_zone(1);
        key(crate::keys::key::LEFT);
        assert!(run.0.wanted(&state, &g), "there's nothing further left");
        key(crate::keys::key::RIGHT);
        assert_eq!(g.get_ma_sign_in_method(), PASSWORD);
        ended(run);

        let run = waiting();
        key(crate::keys::key::ESCAPE);
        assert!(!g.get_show_ma_sign_in());
        ended(run);

        let run = waiting();
        stop_waiting(&g); // Open the Browser Again, before it starts anew
        ended(run);
        g.invoke_close_ma_sign_in();
    }

    /// Signed in, the token is this profile's alone; signed out, it's gone at once.
    #[test]
    fn the_sign_in_is_the_profiles_own() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(FjordState::new()));
        {
            let mut s = state.lock().unwrap();
            s.config.device.music_assistant = "squeezelite".into();
            for id in ["a", "b"] {
                s.config.profiles.push(crate::config::ProfileSettings {
                    user_id: id.into(),
                    ..Default::default()
                });
            }
            s.config.active_profile_id = "a".into();
        }
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        wire(&w, &ctx);
        g.invoke_open_ma_sign_in();
        // Nobody answers there: only what's kept here is looked at.
        let client = Client::new("http://127.0.0.1:9", "token").unwrap();
        let user = User {
            name: "UserA".into(),
            ..Default::default()
        };
        commit(&ctx, &g, &client, &user);
        assert!(!g.get_show_ma_sign_in());
        let token_of = |id: &str| {
            let s = state.lock().unwrap();
            let p = s.config.profiles.iter().find(|p| p.user_id == id);
            p.unwrap().ma_token.clone()
        };
        assert_eq!((token_of("a"), token_of("b")), ("token".into(), "".into()));
        assert!(ctx.account().is_some());

        // The other profile has no account there.
        state.lock().unwrap().config.active_profile_id = "b".into();
        super::super::restart(&state, &w.as_weak(), rt.handle());
        assert!(ctx.account().is_none());
        state.lock().unwrap().config.active_profile_id = "a".into();
        super::super::restart(&state, &w.as_weak(), rt.handle());
        assert!(ctx.account().is_some());

        g.invoke_ma_sign_out();
        assert!(ctx.account().is_none());
        assert_eq!(token_of("a"), "");
    }
}
