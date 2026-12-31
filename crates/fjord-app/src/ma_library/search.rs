// ── fjord-app · ma_library/search.rs ─────────────────────────────────────────
//   The music Search finds: songs, artists, albums, playlists and stations, the person's own first, then
//   what their services have (rows of AppState.found-rows, below the films and shows browse.rs finds).
//   find     looks the words up once typing pauses; rows of the words before stay until the answer
//   clear    nothing found, nothing asked (the field was emptied, Search was left)
//   Note     what Search says of it: that it's looking, that there's nothing, why not
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::atomic::Ordering;
use std::time::Duration;

use fjord_music_assistant::items::Kind;
use slint::{Global, Model, ModelRc, VecModel};
use tracing::debug;

use super::rows::{Card, Place, card_items};
use super::{Ctx, ask};
use crate::{AppState, CardItem, short_error};

/// Typing pauses this long before the server is asked: it asks every service in turn.
pub(super) const SETTLES: Duration = Duration::from_millis(400);
/// One letter finds everything and nothing.
pub(super) const LEAST: usize = 2;
const PER_KIND: u32 = 20;

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

const ROWS: [(Kind, Get, Set); 5] = [
    (
        Kind::Track,
        |g| g.get_ma_found_songs(),
        |g, m| g.set_ma_found_songs(m),
    ),
    (
        Kind::Artist,
        |g| g.get_ma_found_artists(),
        |g, m| g.set_ma_found_artists(m),
    ),
    (
        Kind::Album,
        |g| g.get_ma_found_albums(),
        |g, m| g.set_ma_found_albums(m),
    ),
    (
        Kind::Playlist,
        |g| g.get_ma_found_playlists(),
        |g, m| g.set_ma_found_playlists(m),
    ),
    (
        Kind::Radio,
        |g| g.get_ma_found_radios(),
        |g, m| g.set_ma_found_radios(m),
    ),
];

pub(super) fn models(g: &AppState) -> [ModelRc<CardItem>; 5] {
    ROWS.map(|(_, get, _)| get(g))
}

enum Note<'a> {
    Searching,
    Nothing(&'a str),
    Failed(&'a str),
}

impl Note<'_> {
    fn show(&self, g: &AppState) {
        let text = match self {
            Note::Searching => "Searching…".into(),
            Note::Nothing(words) => format!("No results for \"{words}\""),
            Note::Failed(why) => format!("Couldn't search your music — {why}"),
        };
        g.set_ma_search_note(text.into());
    }
}

/// The words as they're asked for.
pub(super) fn words(query: &str) -> &str {
    query.trim()
}

fn empty_rows(g: &AppState) {
    for (_, get, set) in ROWS {
        if get(g).row_count() > 0 {
            set(g, ModelRc::new(VecModel::default()));
        }
    }
}

/// UI thread.
pub(crate) fn clear(g: &AppState) {
    empty_rows(g);
    g.set_ma_search_note("".into());
}

/// The words in the search field changed (UI thread).
pub(crate) fn find(ctx: &Ctx, query: &str) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    let turn = account.search_turn.fetch_add(1, Ordering::SeqCst) + 1;
    let wanted = words(query).to_string();
    if wanted.chars().count() < LEAST {
        clear(&g);
        keep_the_keys(&g);
        return;
    }
    Note::Searching.show(&g);
    let (ctx2, account2, asked) = (ctx.clone(), account, wanted.clone());
    ask(
        ctx,
        move |account| async move {
            tokio::time::sleep(SETTLES).await;
            if account.search_turn.load(Ordering::SeqCst) != turn {
                return Ok(None);
            }
            let kinds = ROWS.map(|(kind, ..)| kind);
            let found = account.search(&asked, &kinds, PER_KIND).await?;
            Ok(Some(found))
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
                    Note::Failed(&short_error(&e)).show(&g);
                    keep_the_keys(&g);
                    return;
                }
            };
            debug!(
                "music assistant search: {} songs, {} artists, {} albums, {} playlists, {} stations",
                found.tracks.len(),
                found.artists.len(),
                found.albums.len(),
                found.playlists.len(),
                found.radios.len()
            );
            if found.is_empty() && g.get_found_videos().row_count() == 0 {
                Note::Nothing(&wanted).show(&g);
            } else {
                g.set_ma_search_note("".into());
            }
            let origins = account2.origins();
            for (kind, get, set) in ROWS {
                let items = found.take(kind);
                account2.remember(&items);
                let cards = items.iter().map(|i| Card::new(i, &origins)).collect();
                set(
                    &g,
                    card_items(&ctx2, &account2, &get(&g), cards, Place::Rows),
                );
            }
            keep_the_keys(&g);
        },
    );
}

/// The keys were in the rows before the ones there now: they stay in the row as far as it goes, else
/// go to the first one, else to the field.
pub(crate) fn keep_the_keys(g: &AppState) {
    let row = g.get_focused_section();
    if row < 0 || !g.get_show_browse() {
        return;
    }
    match g.invoke_section_len(row) {
        0 => crate::browse::first_result_or_field(g),
        n => g.set_focused_card(g.get_focused_card().min(n - 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cards(n: usize) -> ModelRc<CardItem> {
        ModelRc::new(VecModel::from(vec![CardItem::default(); n]))
    }

    #[test]
    fn the_keys_leave_a_row_that_went_away() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(5);
        g.set_show_browse(true);
        g.set_music_mode(1);
        g.set_browse_query("words".into());
        g.set_ma_found_songs(cards(2));
        g.set_ma_found_albums(cards(3));

        // Fewer cards in the row.
        g.set_focused_section(3);
        g.set_focused_card(7);
        keep_the_keys(&g);
        assert_eq!((g.get_focused_section(), g.get_focused_card()), (3, 2));
        // The row is gone, another one is there.
        g.set_ma_found_albums(cards(0));
        keep_the_keys(&g);
        assert_eq!((g.get_focused_section(), g.get_focused_card()), (1, 0));
        // None is.
        clear(&g);
        keep_the_keys(&g);
        assert!(g.get_focused_section() < 0 && g.get_browse_header_focused());
        assert!(!g.get_sidebar_kb_active());
    }

    /// Search's places with the real keys: field ↔ rows, the sidebar, and the page's own Back.
    #[test]
    fn the_keys_go_through_what_was_found() {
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
                g.get_focused_section(),
                g.get_focused_card(),
            )
        };
        g.set_show_login(false);
        g.set_active_nav(5);
        g.set_show_browse(true);
        let film = |title: &str| CardItem {
            title: title.into(),
            ..Default::default()
        };
        g.set_all_movies(ModelRc::new(VecModel::from(vec![
            film("Some words"),
            film("Another film"),
            film("Words first"),
        ])));
        // Jellyfin only: the list, as before.
        g.set_browse_header_focused(true);
        press("w");
        assert!(!g.get_browse_rows());
        press(&key(slint::platform::Key::Backspace));

        g.set_music_mode(1);
        press("w");
        assert!(g.get_browse_rows() && place().0, "still typing");
        let found: Vec<_> = g.get_found_videos().iter().map(|c| c.title).collect();
        assert_eq!(found, ["Words first", "Some words"]);
        g.set_ma_found_artists(cards(3));
        g.set_ma_found_playlists(cards(2));
        press(&key(DownArrow));
        assert_eq!(place(), (false, 0, 0), "the films first");
        press(&key(RightArrow));
        press(&key(DownArrow));
        assert_eq!(place(), (false, 2, 0));
        press(&key(DownArrow));
        assert_eq!(place().1, 4);
        press(&key(UpArrow));
        press(&key(UpArrow));
        press(&key(UpArrow));
        assert_eq!(
            (place().0, place().1),
            (true, -1),
            "the field is above them"
        );
        press(&key(DownArrow));
        press(&key(LeftArrow));
        assert!(g.get_sidebar_kb_active());
        press(&key(RightArrow));
        assert_eq!(place(), (false, 0, 0));
        press(&key(Escape));
        assert!(!g.get_show_browse());
        assert_eq!((g.get_focused_section(), g.get_active_nav()), (-1, 0));
        let left: usize = models(&g).iter().map(|m| m.row_count()).sum();
        assert_eq!(
            left + g.get_found_videos().row_count(),
            0,
            "nothing found is kept"
        );
    }
}
