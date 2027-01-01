// ── fjord-app · ma_library/mod.rs ────────────────────────────────────────────
//   A profile's own account on the Music Assistant server: its library, search and queue in Fjord.
//   (Fjord as that server's player is music_assistant.rs; it works without an account.)
//   Ctx            what every step here needs
//   Account        one signed-in session: its client, the listener for changes, Fjord's own player there.
//                  FjordState.ma_account holds it while the profile is signed in and Music Assistant is on
//   restart        starts, replaces or ends it when the settings or the profile ask for another (any thread)
//   Mode / apply_mode  whose music Fjord shows: Jellyfin's, all of it from there (it has the Jellyfin library
//                  too), or both side by side; the rows, the Music grid, the sidebar and Search follow
//   ask            a request, and what to do with its answer on the UI thread — dropped when another
//                  account is in use by then; a token that isn't valid any more signs out here, after it
//   item_id / uri  Music Assistant's things among Fjord's items: "ma:" + their address there
//   on_event       what changed on the server → what to ask for again
//   hero           what the hero above the rows shows of a card
//   page_opened    the rows are asked for again when they're old
//   login.rs       the sign-in dialog, sign-out
//   rows.rs        the rows on the Music page; an item as a card
//   shelves.rs     the whole library: its lists, kept while the account is in use
//   grid.rs        them in the Music grid, and what a search there finds
//   find.rs        what a search's words mean: in those lists at once, at the services after a moment
//   pages.rs       album, playlist and artist on Fjord's own pages
//   search.rs      the music in the sidebar's Search (crate::search)
//   play.rs        plays on this Fjord, now or later
//   queue.rs       what's coming on this Fjord, in the queue panel
//   lyrics.rs      the lyrics of the song that plays
//   edit.rs        favorites, playlists
//   covers.rs      pictures
//   origin.rs      where a thing is from: "Local", "Spotify"
// ─────────────────────────────────────────────────────────────────────────────
use std::future::Future;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use anyhow::Result;
use fjord_music_assistant::api::{self, Client};
use fjord_music_assistant::events::{Event, Listener};
use fjord_music_assistant::items::{Item, Kind, Source};
use slint::{ComponentHandle, Global};
use tracing::{debug, info};

use crate::config::{BoundedCache, FjordState, save_config};
use crate::hero::{Art, HeroText};
use crate::{AppState, MainWindow, show_toast};

mod covers;
pub(crate) mod edit;
pub(crate) mod find;
pub(crate) mod grid;
mod login;
pub(crate) mod lyrics;
mod origin;
pub(crate) mod pages;
pub(crate) mod play;
pub(crate) mod queue;
pub(crate) mod rows;
pub(crate) mod search;
mod shelves;

/// What every step here needs.
#[derive(Clone)]
pub(crate) struct Ctx {
    pub window: slint::Weak<MainWindow>,
    pub state: Arc<Mutex<FjordState>>,
    pub rt: tokio::runtime::Handle,
}

impl Ctx {
    pub(crate) fn new(
        state: &Arc<Mutex<FjordState>>,
        window: &slint::Weak<MainWindow>,
        rt: &tokio::runtime::Handle,
    ) -> Ctx {
        Ctx {
            window: window.clone(),
            state: Arc::clone(state),
            rt: rt.clone(),
        }
    }

    pub(crate) fn account(&self) -> Option<Arc<Account>> {
        self.state.lock().unwrap().ma_account.clone()
    }
}

pub(crate) struct Account {
    pub client: Client,
    /// Connects again by itself for as long as the account is in use.
    listener: OnceLock<Listener>,
    covers: Mutex<covers::Covers>,
    /// What the lists said about each thing, by its address: the hero needs no request then.
    items: Mutex<BoundedCache<Item>>,
    rows_at: Mutex<Option<Instant>>,
    rows_loading: AtomicBool,
    /// The rows were there once: what this account has is known.
    loaded: AtomicBool,
    /// Its server can't be reached (`Event::Away`).
    away: AtomicBool,
    sources: Mutex<Vec<Source>>,
    /// Something changed since the rows were asked for.
    rows_old: AtomicBool,
    shelves: Mutex<shelves::Shelves>,
    /// What the services were asked for.
    lookup: Mutex<find::Lookup>,
    /// The open playlist is about to be asked for again.
    page_old: AtomicBool,
    /// Counts what searches show: only the last one's pictures are fetched.
    found_turn: AtomicU64,
    /// Counts what's asked about the queue and changed in it: only the last answer is shown.
    queue_turn: AtomicU64,
    /// Fjord's own player there, once asked for.
    player: Mutex<Option<String>>,
    /// The play request on its way.
    starting: Mutex<Option<play::Request>>,
    /// When the person last asked for music here.
    asked_to_play: Mutex<Option<Instant>>,
}

impl Account {
    fn new(client: Client) -> Account {
        Account {
            client,
            listener: OnceLock::new(),
            covers: Default::default(),
            items: Mutex::new(BoundedCache::new(500)),
            rows_at: Default::default(),
            rows_loading: Default::default(),
            loaded: Default::default(),
            away: Default::default(),
            sources: Default::default(),
            rows_old: Default::default(),
            shelves: Default::default(),
            lookup: Default::default(),
            page_old: Default::default(),
            found_turn: Default::default(),
            queue_turn: Default::default(),
            player: Default::default(),
            starting: Default::default(),
            asked_to_play: Default::default(),
        }
    }

    pub(crate) fn asked_to_play(&self) -> Option<Instant> {
        *self.asked_to_play.lock().unwrap()
    }

    fn remember(&self, items: &[Item]) {
        let mut known = self.items.lock().unwrap();
        for item in items {
            known.insert(item.uri.clone(), item.clone());
        }
    }

    fn known(&self, address: &str) -> Option<Item> {
        self.items.lock().unwrap().get(address)
    }

    /// How the screens call the places its music is from.
    fn origins(&self) -> origin::Origins {
        origin::Origins::new(&self.sources.lock().unwrap())
    }

    fn mode(&self) -> Mode {
        if self.away.load(Ordering::SeqCst) || !self.loaded.load(Ordering::SeqCst) {
            Mode::Jellyfin
        } else {
            Mode::of(&self.sources.lock().unwrap())
        }
    }
}

// ── Mode ──────────────────────────────────────────────────────────────────────
/// Where the profile's music comes from (AppState.music-mode).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Not signed in to Music Assistant, nothing known of it yet, or its server is away.
    Jellyfin = 0,
    /// Everything from Music Assistant: it has the Jellyfin library too, so nothing is there twice.
    One = 1,
    /// It hasn't: both, side by side.
    Beside = 2,
}

impl Mode {
    /// For an account whose server answers.
    fn of(sources: &[Source]) -> Mode {
        let jellyfin = |s: &Source| s.domain == "jellyfin" && s.available;
        if sources.iter().any(jellyfin) {
            Mode::One
        } else {
            Mode::Beside
        }
    }

    pub(crate) fn shown(g: &AppState) -> Mode {
        match g.get_music_mode() {
            1 => Mode::One,
            2 => Mode::Beside,
            _ => Mode::Jellyfin,
        }
    }
}

/// Shows the music the account in use has: its rows came, its server went away or is back, another
/// account or none is in use (UI thread).
fn apply_mode(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    let mode = ctx.account().map_or(Mode::Jellyfin, |a| a.mode());
    let was = Mode::shown(&g);
    if mode == was {
        return;
    }
    info!("music: {was:?} → {mode:?}");
    let grid = |g: &AppState| {
        let music = g.get_show_library() && g.get_active_nav() == 4;
        music.then(|| (g.get_library_view_id(), g.get_library_music_assistant()))
    };
    let shown = grid(&g);
    g.set_music_mode(mode as i32);
    rows::swapped(&g);
    crate::libraries::with_music_assistant(w);
    // The same entry, now with the other lists (another one was opened already).
    if let (Some((entry, theirs)), Some((now, theirs_now))) = (shown, grid(&g))
        && entry == now
        && theirs != theirs_now
    {
        g.set_library_focused(0);
        g.set_library_focused_row(0);
        g.invoke_open_library(4);
    }
    // Search shows rows, or its list.
    if g.get_show_browse() && !g.get_browse_query().is_empty() {
        g.set_focused_section(-1);
        g.set_current_item(-1);
        g.invoke_filter_changed(g.get_browse_query());
    }
}

impl std::fmt::Debug for Account {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Account")
    }
}

pub(crate) fn is_current(state: &Mutex<FjordState>, account: &Arc<Account>) -> bool {
    state
        .lock()
        .unwrap()
        .ma_account
        .as_ref()
        .is_some_and(|a| Arc::ptr_eq(a, account))
}

const ID_PREFIX: &str = "ma:";

/// A Music Assistant thing's id among Fjord's items.
pub(crate) fn item_id(uri: &str) -> String {
    format!("{ID_PREFIX}{uri}")
}

/// Its address there; None for a Jellyfin item.
pub(crate) fn uri(id: &str) -> Option<&str> {
    id.strip_prefix(ID_PREFIX)
}

// ── wire ──────────────────────────────────────────────────────────────────────
pub(crate) fn wire(
    window: &MainWindow,
    state: &Arc<Mutex<FjordState>>,
    video: &queue::Video,
    rt: &tokio::runtime::Handle,
) {
    let ctx = Ctx::new(state, &window.as_weak(), rt);
    login::wire(window, &ctx);
    queue::wire(window, &ctx, video);
    restart(state, &window.as_weak(), rt);
}

// ── restart ───────────────────────────────────────────────────────────────────
/// The account the settings and the active profile ask for: started, replaced or ended when it isn't
/// the one in use. Any thread.
pub(crate) fn restart(
    state: &Arc<Mutex<FjordState>>,
    window: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let ctx = Ctx::new(state, window, rt);
    let (changed, account) = {
        let mut s = state.lock().unwrap();
        let p = s.config.active();
        let wanted = (s.config.device.music_assistant != "off" && !p.ma_token.is_empty())
            .then(|| (p.ma_url.clone(), p.ma_token.clone()));
        let running = s
            .ma_account
            .as_ref()
            .map(|a| (a.client.base().to_string(), a.client.token().to_string()));
        if wanted == running {
            // Fjord may be another player there now.
            if let Some(account) = &s.ma_account {
                account.player.lock().unwrap().take();
            }
            (false, None)
        } else {
            let client = wanted.and_then(|(base, token)| Client::new(&base, &token).ok());
            info!(
                "music assistant library: {}",
                if client.is_some() { "signed in" } else { "off" }
            );
            s.ma_account = client.map(|client| Arc::new(Account::new(client)));
            (true, s.ma_account.clone())
        }
    };
    if let Some(account) = &account {
        // The listener belongs to the account: it mustn't keep it alive.
        let (weak, ctx) = (Arc::downgrade(account), ctx.clone());
        let sink = Arc::new(move |event| {
            let (weak, ctx) = (weak.clone(), ctx.clone());
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(account) = weak.upgrade() {
                    on_event(&ctx, &account, event);
                }
            });
        });
        let _ = account
            .listener
            .set(Listener::start(rt, &account.client, sink));
        rt.spawn_blocking(covers::tidy);
    }
    // Nothing of the account before it stays on the Music page.
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ctx.window.upgrade() {
            let g = AppState::get(&w);
            push_status(&g, &ctx.state);
            apply_mode(&ctx, &w);
            if changed {
                g.set_music_starting("".into());
                rows::clear(&g);
                grid::clear(&g);
                if crate::search::open(&g) {
                    crate::search::typed(&ctx, &w);
                } else {
                    crate::search::clear(&ctx.state, &g);
                }
                rows::refresh_if_old(&ctx);
                g.invoke_refresh_server_queue();
            }
        }
    });
}

/// Who's signed in, for the screens (UI thread).
fn push_status(g: &AppState, state: &Mutex<FjordState>) {
    let s = state.lock().unwrap();
    g.set_ma_signed_in(s.ma_account.is_some());
    g.set_ma_account(s.config.active().ma_user.as_str().into());
}

/// The session ended: what this profile's account shows goes with it (UI thread).
pub(crate) fn reset(g: &AppState) {
    login::reset(g);
    g.set_music_starting("".into());
    g.set_music_mode(Mode::Jellyfin as i32);
    rows::clear(g);
    grid::clear(g);
    g.set_ma_signed_in(false);
    g.set_ma_account("".into());
}

fn on_event(ctx: &Ctx, account: &Arc<Account>, event: Event) {
    if !is_current(&ctx.state, account) {
        return;
    }
    debug!("music assistant library: {event:?}");
    match event {
        // After a lost connection nobody told what changed meanwhile.
        Event::Connected => {
            account.away.store(false, Ordering::SeqCst);
            show_mode(ctx);
            account.player.lock().unwrap().take();
            if !rows::just_loaded(account) {
                rows::changed(ctx, account);
            }
            shelves::changed(ctx, account);
            queue::changed(ctx, account, "");
        }
        Event::Away => {
            account.away.store(true, Ordering::SeqCst);
            show_mode(ctx);
        }
        Event::Library => {
            rows::changed(ctx, account);
            shelves::changed(ctx, account);
            pages::changed(ctx, account);
        }
        Event::Players => {
            account.player.lock().unwrap().take();
        }
        Event::Queue(id) => queue::changed(ctx, account, &id),
        Event::SignedOut => forget(ctx, account),
    }
}

fn show_mode(ctx: &Ctx) {
    if let Some(w) = ctx.window.upgrade() {
        apply_mode(ctx, &w);
    }
}

// ── hero ──────────────────────────────────────────────────────────────────────
/// What the hero above the rows says of one of these things, and its cover.
pub(crate) async fn hero(account: &Account, address: &str) -> Option<(HeroText, Art)> {
    let item = match account.known(address) {
        Some(item) => item,
        None => match account.client.item(address).await {
            Ok(item) => item,
            Err(e) => {
                debug!("music assistant hero: {e:#}");
                return None;
            }
        },
    };
    let cover = match &item.cover {
        Some(cover) => covers::bytes(account, cover).await,
        None => None,
    };
    let text = hero_text(&item, &account.origins());
    Some((text, Art::cover(cover.as_deref())))
}

fn hero_text(item: &Item, origins: &origin::Origins) -> HeroText {
    let mut meta = Vec::new();
    match item.kind {
        Kind::Playlist => meta.extend(["Playlist".to_string(), item.owner.clone()]),
        Kind::Artist => meta.push("Artist".into()),
        Kind::Radio => meta.push("Radio".into()),
        _ => {
            meta.push(item.artist_names());
            meta.extend(item.album.as_ref().map(|a| a.title()));
            meta.extend(item.year.map(|y| y.to_string()));
            if item.duration > 0.0 {
                meta.push(crate::playback::fmt_secs(item.duration).to_string());
            }
        }
    }
    meta.push(origins.label(item));
    meta.retain(|m| !m.is_empty());
    HeroText {
        title: item.title(),
        meta: meta.join(" • "),
        rating_label: String::new(),
        overview: crate::strip_html_to_text(&item.description),
    }
}

/// The Music page (`nav` 4) or Home is opened (discover/wire.rs's one nav handler).
pub(crate) fn page_opened(
    state: &Arc<Mutex<FjordState>>,
    window: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
    nav: i32,
) {
    let ctx = Ctx::new(state, window, rt);
    match nav {
        4 => rows::refresh_if_old(&ctx),
        // Its music row: only after a change.
        0 => rows::refresh_if_changed(&ctx),
        _ => {}
    }
}

/// The server doesn't take the token any more: this profile isn't signed in now.
fn forget(ctx: &Ctx, account: &Arc<Account>) {
    let cfg = {
        let mut s = ctx.state.lock().unwrap();
        if !s
            .ma_account
            .as_ref()
            .is_some_and(|a| Arc::ptr_eq(a, account))
        {
            return;
        }
        s.config.active_mut().ma_token.clear();
        s.config.clone()
    };
    save_config(&cfg);
    restart(&ctx.state, &ctx.window, &ctx.rt);
    show_toast(
        ctx.window.clone(),
        "Signed out of Music Assistant — sign in again in Settings → Integrations".into(),
    );
}

// ── ask ───────────────────────────────────────────────────────────────────────
/// Runs `request` with the account in use, then `done` with its answer on the UI thread. Nothing
/// happens without an account, or when another one is in use by the time the answer is there.
pub(crate) fn ask<T, F, D>(ctx: &Ctx, request: impl FnOnce(Arc<Account>) -> F, done: D)
where
    T: Send + 'static,
    F: Future<Output = Result<T>> + Send + 'static,
    D: FnOnce(&MainWindow, Result<T>) + Send + 'static,
{
    let Some(account) = ctx.account() else {
        return;
    };
    let answer = request(Arc::clone(&account));
    let ctx = ctx.clone();
    ctx.rt.clone().spawn(async move {
        let answer = answer.await;
        if let Err(e) = &answer {
            debug!("music assistant library: {e:#}");
        }
        let signed_out = answer.as_ref().err().is_some_and(api::is_signed_out);
        let _ = slint::invoke_from_event_loop(move || {
            if is_current(&ctx.state, &account)
                && let Some(w) = ctx.window.upgrade()
            {
                // First, or a page that loads would wait for ever.
                done(&w, answer);
                if signed_out {
                    forget(&ctx, &account);
                }
            }
        });
    });
}
