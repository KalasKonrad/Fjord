// ── fjord-app · ma_library/login.rs ──────────────────────────────────────────
//   Signing a profile in to Music Assistant (the dialog: ui/ma_sign_in.slint, AppState.ma-sign-in-*):
//   user name and password become a token of Fjord's own, or one made in Music Assistant is typed. The
//   password is never kept; the token is stored encrypted (ProfileSettings.ma_token).
//   wire           open / close / the zones / Sign In / sign-out
//   Attempt        one press of Sign In: its answer counts only while that opening of the dialog is
//                  still up, in the same session
//   sign_in        the address (typed, or the server found at home) → who signed in there
//   commit         the answer into the profile, and the account started
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::Cell;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use fjord_music_assistant::api::{self, Client, User};
use slint::{ComponentHandle, Global, SharedString};
use tracing::{debug, info, warn};

use super::Ctx;
use crate::config::{FjordState, save_config};
use crate::{AppState, MainWindow, short_error, show_toast};

thread_local! {
    /// Counts the openings of the dialog (UI thread).
    static VISIT: Cell<u32> = const { Cell::new(0) };
}

/// What was typed.
struct Typed {
    address: String,
    how: How,
}

enum How {
    Password { user: String, password: String },
    Token(String),
}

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
        VISIT.set(VISIT.get() + 1);
        empty(&g);
        g.set_ma_sign_in_address(address.into());
        g.set_ma_sign_in_method(0);
        g.set_ma_sign_in_zone(2); // the address is known, or found
        g.set_show_ma_sign_in(true);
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
}

/// The dialog's one way out.
fn close(g: &AppState) {
    g.set_show_ma_sign_in(false);
    empty(g);
    g.set_show_onscreen_keyboard(false);
    g.set_onscreen_keyboard_target(SharedString::new());
    g.set_onscreen_keyboard_cursor(0);
    g.invoke_refocus();
}

/// reset_session_state: another profile's dialog must not stay (UI thread).
pub(super) fn reset(g: &AppState) {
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
    ctx.rt.clone().spawn(async move {
        let answer = sign_in(typed).await;
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            if !attempt.wanted(&ctx.state, &g) {
                return;
            }
            g.set_ma_sign_in_busy(false);
            match answer {
                Ok((client, user)) => commit(&ctx, &g, &client, &user),
                Err(e) => {
                    warn!("music assistant sign-in: {e:#}");
                    g.set_ma_sign_in_error(short_error(&e).into());
                }
            }
        });
    });
}

fn typed(g: &AppState) -> Result<Typed, &'static str> {
    let address = g.get_ma_sign_in_address().trim().to_string();
    if !address.is_empty() && api::candidates(&address).is_empty() {
        return Err("That isn't an address");
    }
    let how = if g.get_ma_sign_in_method() == 0 {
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

async fn sign_in(typed: Typed) -> Result<(Client, User)> {
    let address = if typed.address.is_empty() {
        fjord_music_assistant::find_host()
            .await
            .context("No server found on the home network — type its address")?
    } else {
        typed.address
    };
    let (base, server) = api::find_server(&api::candidates(&address)).await?;
    debug!("music assistant sign-in: version {}", server.version);
    match typed.how {
        How::Password { user, password } => {
            api::sign_in(
                &base,
                &user,
                &password,
                &crate::music_assistant::player_name(),
            )
            .await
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
        g.invoke_ma_sign_in_submit();
        assert!(g.get_ma_sign_in_error().contains("user name"));
        g.set_ma_sign_in_method(1);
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
        for method in [0, 1] {
            g.set_ma_sign_in_method(method);
            let zones = crate::keys::stops(&g.get_ma_sign_in_zones());
            assert!(zones.len() > 3, "{zones:?}");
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
