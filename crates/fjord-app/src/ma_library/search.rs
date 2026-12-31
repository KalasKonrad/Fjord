// ── fjord-app · ma_library/search.rs ─────────────────────────────────────────
//   Search's Music tab: songs, artists, albums and playlists from everything the profile's Music
//   Assistant account has (browse.slint draws AppState.found-rows).
//   find     looks the words up once typing pauses; rows of the words before stay until the answer
//   clear    nothing found, nothing asked (the field was emptied, Search was left)
//   Note     what the tab says while it has no rows
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::atomic::Ordering;
use std::time::Duration;

use fjord_music_assistant::items::{Item, SearchResults};
use slint::{Global, Model, ModelRc, VecModel};
use tracing::debug;

use super::rows::{Card, Place, card_items};
use super::{Ctx, ask};
use crate::{AppState, CardItem, short_error};

/// Typing pauses this long before the server is asked: it asks every service in turn.
const SETTLES: Duration = Duration::from_millis(400);
/// One letter finds everything and nothing.
const LEAST: usize = 2;
const PER_KIND: u32 = 20;

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);
type Take = fn(&mut SearchResults) -> Vec<Item>;

/// In the order of AppState.found-rows.
const ROWS: [(Get, Set, Take); 4] = [
    (
        |g| g.get_ma_found_songs(),
        |g, m| g.set_ma_found_songs(m),
        |r| std::mem::take(&mut r.tracks),
    ),
    (
        |g| g.get_ma_found_artists(),
        |g, m| g.set_ma_found_artists(m),
        |r| std::mem::take(&mut r.artists),
    ),
    (
        |g| g.get_ma_found_albums(),
        |g, m| g.set_ma_found_albums(m),
        |r| std::mem::take(&mut r.albums),
    ),
    (
        |g| g.get_ma_found_playlists(),
        |g, m| g.set_ma_found_playlists(m),
        |r| std::mem::take(&mut r.playlists),
    ),
];

pub(super) fn models(g: &AppState) -> [ModelRc<CardItem>; 4] {
    ROWS.map(|(get, _, _)| get(g))
}

enum Note<'a> {
    Prompt,
    Searching,
    Nothing(&'a str),
    Failed(&'a str),
}

impl Note<'_> {
    fn text(&self) -> String {
        match self {
            Note::Prompt => "Search for songs, artists, albums and playlists".into(),
            Note::Searching => "Searching…".into(),
            Note::Nothing(words) => format!("No results for \"{words}\""),
            Note::Failed(why) => format!("Couldn't search Music Assistant — {why}"),
        }
    }
}

/// The words as they're asked for.
fn words(query: &str) -> &str {
    query.trim()
}

fn has_rows(g: &AppState) -> bool {
    models(g).iter().any(|m| m.row_count() > 0)
}

fn empty_rows(g: &AppState) {
    for (get, set, _) in ROWS {
        if get(g).row_count() > 0 {
            set(g, ModelRc::new(VecModel::default()));
        }
    }
}

/// UI thread.
pub(crate) fn clear(g: &AppState) {
    empty_rows(g);
    g.set_ma_search_note(Note::Prompt.text().into());
}

/// The words in the search field changed, or the Music tab was opened with some there (UI thread).
pub(crate) fn find(ctx: &Ctx, query: &str) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    let turn = account.search_turn.fetch_add(1, Ordering::SeqCst) + 1;
    let wanted = words(query).to_string();
    if wanted.chars().count() < LEAST {
        clear(&g);
        return;
    }
    if !has_rows(&g) {
        g.set_ma_search_note(Note::Searching.text().into());
    }
    let (ctx2, account2, asked) = (ctx.clone(), account, wanted.clone());
    ask(
        ctx,
        move |account| async move {
            tokio::time::sleep(SETTLES).await;
            if account.search_turn.load(Ordering::SeqCst) != turn {
                return Ok(None);
            }
            account.client.search(&asked, PER_KIND).await.map(Some)
        },
        move |w, found| {
            let g = AppState::get(w);
            // Typed on meanwhile, or Search was left.
            if account2.search_turn.load(Ordering::SeqCst) != turn
                || words(&g.get_browse_query()) != wanted
            {
                return;
            }
            let mut found = match found {
                Ok(Some(found)) => found,
                Ok(None) => return,
                Err(e) => {
                    empty_rows(&g);
                    g.set_ma_search_note(Note::Failed(&short_error(&e)).text().into());
                    step_out_of_empty(&g);
                    return;
                }
            };
            debug!(
                "music assistant search: {} songs, {} artists, {} albums, {} playlists",
                found.tracks.len(),
                found.artists.len(),
                found.albums.len(),
                found.playlists.len()
            );
            let note = if found.is_empty() {
                Note::Nothing(&wanted).text()
            } else {
                String::new()
            };
            for (get, set, take) in ROWS {
                let items = take(&mut found);
                account2.remember(&items);
                let cards = items.iter().map(Card::new).collect();
                set(
                    &g,
                    card_items(&ctx2, &account2, &get(&g), cards, Place::Rows),
                );
            }
            g.set_ma_search_note(note.into());
            step_out_of_empty(&g);
        },
    );
}

/// The keys were in the rows before the ones there now: they stay in the row as far as it goes, else
/// go to the first one, else to the tabs.
fn step_out_of_empty(g: &AppState) {
    let row = g.get_focused_section();
    if row < 0 || !g.get_browse_shows_music() || !g.get_show_browse() {
        return;
    }
    match g.invoke_section_len(row) {
        0 if has_rows(g) => {
            g.set_focused_section(g.invoke_find_first_section());
            g.set_focused_card(0);
        }
        0 => {
            g.set_focused_section(-1);
            g.set_browse_tabs_focused(true);
        }
        n => g.set_focused_card(g.get_focused_card().min(n - 1)),
    }
}

/// The account is gone: so is the Music tab.
pub(super) fn gone(g: &AppState) {
    clear(g);
    if g.get_show_browse() {
        g.set_browse_tabs_focused(false);
        g.set_focused_section(-1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_keys_leave_a_row_that_went_away() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(5);
        g.set_show_browse(true);
        g.set_browse_music(true);
        g.set_ma_signed_in(true);
        let cards = |n: usize| ModelRc::new(VecModel::from(vec![CardItem::default(); n]));
        g.set_ma_found_songs(cards(2));
        g.set_ma_found_albums(cards(3));

        // Fewer cards in the row.
        g.set_focused_section(2);
        g.set_focused_card(7);
        step_out_of_empty(&g);
        assert_eq!((g.get_focused_section(), g.get_focused_card()), (2, 2));
        // The row is gone, another one is there.
        g.set_ma_found_albums(cards(0));
        step_out_of_empty(&g);
        assert_eq!((g.get_focused_section(), g.get_focused_card()), (0, 0));
        // None is.
        clear(&g);
        step_out_of_empty(&g);
        assert!(g.get_focused_section() < 0 && g.get_browse_tabs_focused());
        assert!(!g.get_sidebar_kb_active());
        // Signed out: the list again, and the sidebar has the keys.
        g.set_ma_signed_in(false);
        gone(&g);
        assert!(!g.get_browse_shows_music() && g.get_sidebar_kb_active());
    }

    /// Search's places with the real keys: field ↔ tabs ↔ what was found, and the page's own Back.
    #[test]
    fn the_keys_go_through_the_music_tab() {
        use std::sync::{Arc, Mutex};
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(crate::config::FjordState::new()));
        crate::browse::wire_browse(&w, Arc::clone(&state), rt.handle().clone());
        let press = |key: &str| {
            crate::keys::handle_key(key, false, false, false, &state, &w, rt.handle());
        };
        let key = |k: slint::platform::Key| slint::SharedString::from(k);
        use slint::platform::Key::{DownArrow, Escape, LeftArrow, RightArrow, UpArrow};
        let place = || {
            (
                g.get_browse_header_focused(),
                g.get_browse_tabs_focused(),
                g.get_focused_section(),
                g.get_focused_card(),
            )
        };
        g.set_show_login(false);
        g.set_active_nav(5);
        g.set_show_browse(true);
        g.set_ma_signed_in(true);
        g.set_browse_header_focused(true);

        press(&key(DownArrow));
        assert!(!place().0 && place().1, "the tabs are below the field");
        press(&key(RightArrow));
        assert!(g.get_browse_shows_music() && place().1);
        press(&key(DownArrow));
        assert!(place().1, "nothing found: the keys stay");
        let cards = |n: usize| ModelRc::new(VecModel::from(vec![CardItem::default(); n]));
        g.set_ma_found_artists(cards(3));
        g.set_ma_found_playlists(cards(2));
        press(&key(DownArrow));
        assert_eq!(place(), (false, false, 1, 0), "the first row that's there");
        press(&key(RightArrow));
        press(&key(DownArrow));
        assert_eq!((place().2, place().3), (3, 0));
        press(&key(UpArrow));
        assert_eq!(place().2, 1);
        press(&key(UpArrow));
        assert!(place().1 && place().2 < 0);
        press(&key(UpArrow));
        assert!(place().0 && !place().1);
        // The other tab has the list again.
        press(&key(DownArrow));
        press(&key(LeftArrow));
        assert!(!g.get_browse_shows_music() && place().1);
        press(&key(RightArrow));
        press(&key(DownArrow));
        press(&key(Escape));
        assert!(!g.get_show_browse());
        assert_eq!((g.get_focused_section(), g.get_active_nav()), (-1, 0));
        assert!(!has_rows(&g), "nothing found is kept");
    }
}
