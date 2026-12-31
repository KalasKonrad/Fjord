// ── fjord-app · ma_library/search.rs ─────────────────────────────────────────
//   The music in the sidebar's Search (crate::search): a row for each kind (AppState.found-rows), the
//   person's own first, then what their services have besides (find.rs).
//   ask      the words changed: the lists they're looked for in, and the services
//   put      what was found, into the rows
//   clear    nothing found, nothing asked
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;

use fjord_music_assistant::items::Kind;
use slint::{Model, ModelRc};

use super::rows::{Card, Place, cards_and_wanted};
use super::{Account, Ctx, covers, find, shelves};
use crate::{AppState, CardItem};

/// Of the person's own in each row; the Music grid shows more.
const MOST_OWN: usize = 20;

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

/// UI thread, like everything here.
pub(crate) fn ask(ctx: &Ctx, words: &str) {
    if let Some(account) = ctx.account() {
        shelves::load_all(ctx, &account);
        find::want(ctx, &account, words);
    }
}

pub(crate) fn put(ctx: &Ctx, account: &Arc<Account>, g: &AppState, mut found: find::Found) {
    let mut wanted = Vec::new();
    for (kind, get, set) in ROWS {
        let shelf = shelves::at(kind);
        let own = found.own[shelf].best(MOST_OWN).map(|(_, card)| card);
        let mut cards: Vec<Card> = own.cloned().collect();
        cards.append(&mut found.theirs[shelf]);
        let (model, pictures) = cards_and_wanted(account, &get(g), cards, Place::Rows);
        set(g, model);
        wanted.extend(pictures);
    }
    covers::fill_soon(ctx, account, wanted, Place::Rows);
}

pub(crate) fn clear(g: &AppState) {
    for (_, get, set) in ROWS {
        if get(g).row_count() > 0 {
            set(g, ModelRc::default());
        }
    }
    g.set_ma_search_note("".into());
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use slint::{Global, VecModel};

    /// An account with some music, and an answer for "paper boat".
    pub(crate) fn account() -> Account {
        use super::super::find::tests::{answered, theirs};
        use super::super::shelves::tests::{card, fill};
        let account = super::super::find::tests::account(&[("spotify", true)]);
        let song = |title, known| card(Kind::Track, title, "Someone", known);
        let lamp = card(Kind::Album, "Lamp", "", "");
        fill(&account, vec![song("Paper Boat", "spotify/track/p"), lamp]);
        let found = ["p", "q"].into_iter().zip(["Paper Boat", "Boats of Paper"]);
        let found = found.map(|(id, title)| (Kind::Track, theirs(Kind::Track, title, id)));
        answered(&account, "paper boat", found.collect());
        account
    }

    fn cards(n: usize) -> ModelRc<CardItem> {
        ModelRc::new(VecModel::from(vec![CardItem::default(); n]))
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
