// ── fjord-app · ma_library/grid.rs ───────────────────────────────────────────
//   The whole library: Music Assistant's own entry in the sidebar's Library group (libraries.rs), shown
//   on the Music grid (LibraryGrid, browse::refresh_library_display) with its views, sorting and search.
//   VIEW_ID        the entry's library-view-id (AppState.library-music-assistant is true for it)
//   SHELVES / cards  a view's list (Artists, Albums, Playlists: AppState.ma-all-*)
//   Shelf / Shelves  what's known of each list: loading, loaded, changed meanwhile, failed; its note is
//                  what the empty grid says (AppState.ma-library-note)
//   opened         the grid or another of its views shows: its list is asked for once, again after a change
//   changed        the library changed on the server: the shown list at once, the others when they show
//   clear          the account is gone
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;

use fjord_music_assistant::api::Listing;
use fjord_music_assistant::items::Kind;
use slint::{Global, Model, ModelRc};
use tracing::debug;

use super::rows::{Card, Place, SETTLES, card_items};
use super::{Account, Ctx, ask, is_current};
use crate::{AppState, CardItem, short_error, show_toast};

pub(crate) const VIEW_ID: &str = "ma:library";

/// The grid draws a card for each.
const MOST: u32 = 3000;

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

/// By AppState.library-music-view.
const SHELVES: [(Kind, Get, Set); 3] = [
    (
        Kind::Artist,
        |g| g.get_ma_all_artists(),
        |g, m| g.set_ma_all_artists(m),
    ),
    (
        Kind::Album,
        |g| g.get_ma_all_albums(),
        |g, m| g.set_ma_all_albums(m),
    ),
    (
        Kind::Playlist,
        |g| g.get_ma_all_playlists(),
        |g, m| g.set_ma_all_playlists(m),
    ),
];

#[derive(Default)]
struct Shelf {
    loading: bool,
    /// Loaded, and nothing changed since.
    current: bool,
    /// Something changed while it loaded.
    again: bool,
    /// Why it couldn't be loaded.
    failed: Option<String>,
}

impl Shelf {
    /// It's to be asked for now.
    fn begin(&mut self) -> bool {
        !self.current && !std::mem::replace(&mut self.loading, true)
    }

    /// The answer is there; true = it's old already.
    fn end(&mut self, failed: Option<String>) -> bool {
        let again = std::mem::take(&mut self.again);
        self.loading = false;
        self.current = failed.is_none() && !again;
        self.failed = failed;
        again
    }

    fn changed(&mut self) {
        self.current = false;
        self.again = self.loading;
    }

    /// What the grid says while it's empty.
    fn note(&self) -> String {
        match &self.failed {
            _ if self.loading => "Loading…".into(),
            Some(why) => format!("Couldn't load it — {why}"),
            None => "Nothing in your Music Assistant library yet".into(),
        }
    }
}

/// An account's, by AppState.library-music-view.
#[derive(Default)]
pub(super) struct Shelves {
    shelves: [Shelf; 3],
    /// A change was heard of, and the shown list is about to be asked for again.
    settling: bool,
}

fn view(g: &AppState) -> usize {
    g.get_library_music_view().clamp(0, 2) as usize
}

/// The view's cards, as the server gave them (browse::refresh_library_display sorts them).
pub(crate) fn cards(g: &AppState) -> ModelRc<CardItem> {
    SHELVES[view(g)].1(g)
}

pub(super) fn models(g: &AppState) -> [ModelRc<CardItem>; 4] {
    let [artists, albums, playlists] = SHELVES.map(|(_, get, _)| get(g));
    let shown = if g.get_library_music_assistant() {
        g.get_library_display()
    } else {
        ModelRc::default()
    };
    [artists, albums, playlists, shown]
}

fn shown(g: &AppState) -> bool {
    g.get_show_library() && g.get_library_music_assistant()
}

fn push_note(g: &AppState, account: &Account) {
    let note = account.shelves.lock().unwrap().shelves[view(g)].note();
    g.set_ma_library_note(note.into());
}

/// UI thread.
pub(crate) fn opened(ctx: &Ctx) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    if !shown(&g) {
        return;
    }
    let view = view(&g);
    let (kind, get, set) = SHELVES[view];
    let wanted = account.shelves.lock().unwrap().shelves[view].begin();
    push_note(&g, &account);
    if !wanted {
        return;
    }
    let (ctx2, account2) = (ctx.clone(), Arc::clone(&account));
    ask(
        ctx,
        move |account| async move {
            let everything = Listing {
                favorites: false,
                sort: None,
                limit: MOST,
            };
            account.client.library(kind, everything).await
        },
        move |w, answer| {
            let why = answer.as_ref().err().map(short_error);
            let again = account2.shelves.lock().unwrap().shelves[view].end(why.clone());
            let g = AppState::get(w);
            match answer {
                Ok(items) => {
                    debug!("music assistant library: {} {kind:?}(s)", items.len());
                    let cards = items.iter().map(Card::new).collect();
                    let cards = card_items(&ctx2, &account2, &get(&g), cards, Place::Grid);
                    set(&g, cards);
                }
                // An empty grid says it itself.
                Err(_) if get(&g).row_count() > 0 => show_toast(
                    ctx2.window.clone(),
                    format!(
                        "Couldn't load Music Assistant's library — {}",
                        why.unwrap_or_default()
                    ),
                ),
                Err(_) => {}
            }
            push_note(&g, &account2);
            if shown(&g) && self::view(&g) == view {
                crate::browse::refresh_library_in_place(w);
            }
            // Another view was opened meanwhile, or this one is old already.
            if again || self::view(&g) != view {
                opened(&ctx2);
            }
        },
    );
}

/// Something in the library changed, or could have while the connection was gone (UI thread).
pub(super) fn changed(ctx: &Ctx, account: &Arc<Account>) {
    {
        let mut known = account.shelves.lock().unwrap();
        known.shelves.iter_mut().for_each(Shelf::changed);
        if std::mem::replace(&mut known.settling, true) {
            return;
        }
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(SETTLES).await;
        let _ = slint::invoke_from_event_loop(move || {
            account.shelves.lock().unwrap().settling = false;
            if is_current(&ctx.state, &account) {
                opened(&ctx);
            }
        });
    });
}

pub(super) fn clear(g: &AppState) {
    for (_, _, set) in SHELVES {
        set(g, ModelRc::default());
    }
    g.set_ma_library_note("".into());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MainWindow;
    use slint::VecModel;

    fn window() -> MainWindow {
        i_slint_backend_testing::init_no_event_loop();
        MainWindow::new().unwrap()
    }

    fn cards(of: &[(&str, &str, bool)]) -> ModelRc<CardItem> {
        let cards = of.iter().map(|(title, by, favorite)| CardItem {
            id: format!("ma:library://album/{title}").into(),
            title: (*title).into(),
            subtitle: (*by).into(),
            is_favorite: *favorite,
            ..Default::default()
        });
        ModelRc::new(VecModel::from(cards.collect::<Vec<_>>()))
    }

    fn shows(g: &AppState) -> Vec<String> {
        let shown = g.get_library_display();
        shown.iter().map(|c| c.title.into()).collect()
    }

    /// app_state.slint names the entry's id itself.
    #[test]
    fn the_grid_knows_the_entry() {
        let w = window();
        let g = AppState::get(&w);
        assert!(!g.get_library_music_assistant());
        g.set_library_view_id(VIEW_ID.into());
        assert!(g.get_library_music_assistant());
    }

    /// One request at a time, another one only for what changed; the note says what's going on.
    #[test]
    fn a_list_is_asked_for_once() {
        let mut shelf = Shelf::default();
        assert!(shelf.begin());
        assert!(!shelf.begin(), "it loads already");
        assert_eq!(shelf.note(), "Loading…");
        assert!(!shelf.end(None));
        assert!(shelf.note().starts_with("Nothing in your"));
        assert!(!shelf.begin(), "nothing changed");
        shelf.changed();
        assert!(shelf.begin());
        shelf.changed();
        assert!(shelf.end(None), "it changed while it loaded");
        assert!(shelf.begin());
        assert!(!shelf.end(Some("no answer".into())));
        assert_eq!(shelf.note(), "Couldn't load it — no answer");
        assert!(shelf.begin(), "tried again when it shows again");
        assert_eq!(shelf.note(), "Loading…");
    }

    /// The Music grid with Music Assistant's lists: its views, search (an album by its artist too),
    /// sorting and Favorites — and Jellyfin's own when that entry shows.
    #[test]
    fn the_music_grid_shows_its_lists() {
        let w = window();
        let g = AppState::get(&w);
        g.set_all_albums(cards(&[("Jellyfin's", "Someone", false)]));
        g.set_ma_all_albums(cards(&[
            ("Second", "One", true),
            ("First", "Two", false),
            ("Third", "One", false),
        ]));
        g.set_ma_all_playlists(cards(&[("Mix", "", false)]));
        g.set_ma_signed_in(true);
        crate::libraries::with_music_assistant(&w);
        g.invoke_sidebar_select_grid(4);
        assert_eq!((g.get_active_nav(), g.get_library_entry()), (4, 4));
        let refresh = || {
            crate::browse::refresh_library_display(&w);
            shows(&g)
        };
        g.set_library_music_view(1);
        assert_eq!(refresh(), ["First", "Second", "Third"]);
        g.set_library_query("one".into());
        assert_eq!(refresh(), ["Second", "Third"]);
        g.set_library_filter_favorites(true);
        assert_eq!(refresh(), ["Second"]);
        g.set_library_query("".into());
        g.set_library_music_view(2);
        assert!(refresh().is_empty(), "no favorite playlist");
        g.set_library_filter_favorites(false);
        assert_eq!(refresh(), ["Mix"]);
        g.set_library_music_view(0);
        assert!(refresh().is_empty());
        g.invoke_sidebar_select_grid(3);
        g.set_library_music_view(1);
        assert_eq!(refresh(), ["Jellyfin's"]);
    }

    /// A list that comes again behind the open grid: the focus stays on its album.
    #[test]
    fn the_focus_follows_its_card() {
        let w = window();
        let g = AppState::get(&w);
        g.set_ma_signed_in(true);
        crate::libraries::with_music_assistant(&w);
        g.invoke_sidebar_select_grid(4);
        g.set_library_music_view(1);
        g.set_ma_all_albums(cards(&[("B", "", false), ("D", "", false)]));
        crate::browse::refresh_library_display(&w);
        g.set_library_focused(1);
        g.set_ma_all_albums(cards(&[
            ("A", "", false),
            ("C", "", false),
            ("D", "", false),
        ]));
        crate::browse::refresh_library_in_place(&w);
        assert_eq!(g.get_library_focused(), 2);
        g.set_ma_all_albums(cards(&[("A", "", false)]));
        crate::browse::refresh_library_in_place(&w);
        assert_eq!(g.get_library_focused(), 0, "gone: the last one there");
    }
}
