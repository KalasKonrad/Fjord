// ── fjord-app · page_open.rs ─────────────────────────────────────────────────
//   One place for an item page's way onto the screen: a page loads first (the loading overlay,
//   app-content-loading) and shows when its data is there — unless Back was pressed meanwhile.
//   begin        every page open starts here, before it touches the page's fields: a ticket for
//                this open + the loading overlay; remembers the page it replaces (a film opened
//                from another film's page uses the same page)
//   wanted       asked first in the closure that shows the page: false after a cancel
//   cancel       Back while loading (keys/tiers.rs): nothing that was loading may show any more;
//                pages on the screen keep their ids; a page already overwritten is put back
//   failed       a page that couldn't be loaded: ends the overlay if it's this open's, puts the old
//                page back; false when it was cancelled (then no error message either)
//   landed       keys::open_screen: the page is there; true when it's an old page put back (it
//                keeps its place in the open order)
//   reset        reset_session_state
// ─────────────────────────────────────────────────────────────────────────────
// UI thread only (every open sets AppState first, every commit runs in invoke_from_event_loop).
// Each page also has its own check that no newer open of the same page came after it (the page's id
// or its `*-open-gen`); this is only about "did the user change their mind".
use std::cell::RefCell;

use tracing::debug;

use crate::AppState;
use crate::keys::StackScreen;

/// A shown page whose fields a newer open has overwritten: what it takes to open it again.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Replaced {
    screen: StackScreen,
    id: String,
    item_type: &'static str,
    name: String,
    /// It's being opened again; if that fails or is cancelled too, the page closes.
    restoring: bool,
}

#[derive(Default)]
struct Opens {
    /// The newest open's ticket, and the newest one a cancel reached.
    last: i32,
    cancelled: i32,
    replaced: Vec<Replaced>,
}

thread_local! {
    static OPENS: RefCell<Opens> = RefCell::default();
}

/// The pages that load an item, i.e. that a cancel can hit while they're empty.
const PAGES: [StackScreen; 7] = [
    StackScreen::Detail,
    StackScreen::Series,
    StackScreen::Season,
    StackScreen::Person,
    StackScreen::Artist,
    StackScreen::Album,
    StackScreen::Collection,
];

/// What a page shows now: (id, item type for the router, name).
fn page_item(g: &AppState, screen: StackScreen) -> Option<(String, &'static str, String)> {
    let (id, item_type) = match screen {
        StackScreen::Detail => (g.get_detail_id(), "Movie"),
        StackScreen::Series => (g.get_series_id(), "Series"),
        StackScreen::Season => (g.get_season_id(), "Season"),
        StackScreen::Person => (g.get_person_id(), "Person"),
        StackScreen::Artist => (g.get_artist_id(), "MusicArtist"),
        StackScreen::Album if g.get_album_is_playlist() => (g.get_album_id(), "Playlist"),
        StackScreen::Album => (g.get_album_id(), "MusicAlbum"),
        StackScreen::Collection => (g.get_collection_id(), "BoxSet"),
        _ => return None,
    };
    let name = match screen {
        StackScreen::Person => g.get_person_name().to_string(),
        _ => String::new(),
    };
    (!id.is_empty()).then(|| (id.to_string(), item_type, name))
}

fn clear_id(g: &AppState, screen: StackScreen) {
    match screen {
        StackScreen::Detail => g.set_detail_id("".into()),
        StackScreen::Series => g.set_series_id("".into()),
        StackScreen::Season => g.set_season_id("".into()),
        StackScreen::Person => g.set_person_id("".into()),
        StackScreen::Artist => g.set_artist_id("".into()),
        StackScreen::Album => g.set_album_id("".into()),
        StackScreen::Collection => g.set_collection_id("".into()),
        _ => {}
    }
}

/// A page starts to load: call it before setting any of the page's fields. `loading` shows the
/// overlay (not for a page whose data is cached). The ticket goes to `wanted` / `failed`.
pub(crate) fn begin(g: &AppState, screen: StackScreen, loading: bool) -> i32 {
    let shown = screen.shown(g);
    let ticket = OPENS.with(|o| {
        let mut o = o.borrow_mut();
        if !shown {
            o.replaced.retain(|r| r.screen != screen);
        } else if o.replaced.iter().all(|r| r.screen != screen)
            && let Some((id, item_type, name)) = page_item(g, screen)
        {
            o.replaced.push(Replaced {
                screen,
                id,
                item_type,
                name,
                restoring: false,
            });
        }
        o.last += 1;
        o.last
    });
    if loading {
        g.set_app_content_loading(true);
    }
    g.set_app_loading_progress(0.0);
    ticket
}

/// Whether the open with this ticket may still show its page.
pub(crate) fn wanted(ticket: i32) -> bool {
    let wanted = OPENS.with(|o| ticket > o.borrow().cancelled);
    if !wanted {
        debug!("page open #{ticket}: cancelled meanwhile — not shown");
    }
    wanted
}

/// Back while a page loads: back to what was on the screen, as it was.
pub(crate) fn cancel(g: &AppState) {
    g.set_app_content_loading(false);
    g.set_app_loading_progress(0.0);
    let replaced = OPENS.with(|o| {
        let mut o = o.borrow_mut();
        o.cancelled = o.last;
        std::mem::take(&mut o.replaced)
    });
    debug!(
        "page open: cancelled, {} page(s) to put back",
        replaced.len()
    );
    for screen in PAGES {
        if !screen.shown(g) {
            clear_id(g, screen);
        }
    }
    for r in replaced {
        put_back(g, r);
    }
}

/// The page couldn't be loaded. True when that's worth an error message: false after a cancel.
pub(crate) fn failed(g: &AppState, screen: StackScreen, ticket: i32) -> bool {
    if !wanted(ticket) {
        return false;
    }
    let (newest, replaced) = OPENS.with(|o| {
        let mut o = o.borrow_mut();
        let at = o.replaced.iter().position(|r| r.screen == screen);
        (o.last == ticket, at.map(|i| o.replaced.remove(i)))
    });
    // An older open's failure leaves the overlay of the page that's loading now alone.
    if newest {
        g.set_app_content_loading(false);
        g.set_app_loading_progress(0.0);
    }
    match replaced {
        Some(r) => put_back(g, r),
        None if !screen.shown(g) => clear_id(g, screen),
        None => {}
    }
    true
}

/// Opens an overwritten page again (its data is normally still cached), or closes it when that has
/// been tried already.
fn put_back(g: &AppState, r: Replaced) {
    if !r.screen.shown(g) {
        return;
    }
    if r.restoring {
        debug!("page open: {:?} can't be put back — closed", r.screen);
        r.screen.set_shown(g, false);
        clear_id(g, r.screen);
        return;
    }
    debug!("page open: putting {:?} {} back", r.screen, r.id);
    OPENS.with(|o| {
        o.borrow_mut().replaced.push(Replaced {
            restoring: true,
            ..r.clone()
        });
    });
    match r.id.strip_prefix("tmdb:") {
        // A person only TMDB knows (person.rs's open_person_screen_tmdb).
        Some(tmdb_id) => g.invoke_open_discover_person(tmdb_id.into(), r.name.as_str().into()),
        None => g.invoke_open_detail(r.id.as_str().into(), r.item_type.into()),
    }
}

/// The page is about to show. True when it's an old page put back.
pub(crate) fn landed(screen: StackScreen) -> bool {
    OPENS.with(|o| {
        let mut o = o.borrow_mut();
        let back = o.replaced.iter().any(|r| r.screen == screen && r.restoring);
        o.replaced.retain(|r| r.screen != screen);
        back
    })
}

/// Sign-out or profile switch: nothing still loading may show, nothing is put back.
pub(crate) fn reset() {
    OPENS.with(|o| {
        let mut o = o.borrow_mut();
        o.cancelled = o.last;
        o.replaced.clear();
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{RawKey, key, open_raw_tier, open_screen};
    use slint::Global;
    use std::rc::Rc;

    type Opened = Rc<RefCell<Vec<(String, String)>>>;

    /// A window with a film's page open, and the router's calls recorded.
    fn film_page() -> (crate::MainWindow, Opened) {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_show_login(false);
        let opened = Opened::default();
        let o = Rc::clone(&opened);
        g.on_open_detail(move |id, t| o.borrow_mut().push((id.to_string(), t.to_string())));
        begin(&g, StackScreen::Detail, true);
        g.set_detail_id("a".into());
        open_screen(&g, StackScreen::Detail);
        g.set_app_content_loading(false);
        (w, opened)
    }

    /// Back, the way the key gets there: the loading tier has the keys.
    fn press_back(w: &crate::MainWindow) {
        let g = AppState::get(w);
        let back = RawKey {
            key: key::ESCAPE,
            shift: false,
            ctrl: false,
        };
        assert_eq!(open_raw_tier(&g, &back).map(|t| t.0), Some("loading"));
        crate::keys::loading_keys(&g, &back);
    }

    /// Back while an actor loads: the actor's page doesn't show later, and the film's page
    /// underneath keeps its id (without it Play did nothing).
    #[test]
    fn back_while_loading_leaves_the_page_underneath_alone() {
        let (w, opened) = film_page();
        let g = AppState::get(&w);
        for screen in PAGES.into_iter().filter(|s| *s != StackScreen::Detail) {
            let ticket = begin(&g, screen, true);
            assert!(wanted(ticket) && g.get_app_content_loading(), "{screen:?}");
            g.set_person_id("p".into());
            press_back(&w);
            assert!(!wanted(ticket), "{screen:?}");
            assert!(!g.get_app_content_loading());
            assert_eq!(g.get_detail_id(), "a", "{screen:?}");
            assert_eq!(g.get_person_id(), "");
            assert!(!failed(&g, screen, ticket), "no error after a cancel");
        }
        assert!(opened.borrow().is_empty());
        // The next open isn't affected.
        assert!(wanted(begin(&g, StackScreen::Person, true)));
    }

    /// A film opened from a film's page overwrites it: Back while it loads puts the first film
    /// back, in its old place under the page on top; Back again closes it.
    #[test]
    fn a_page_overwritten_by_a_cancelled_one_is_put_back() {
        let (w, opened) = film_page();
        let g = AppState::get(&w);
        begin(&g, StackScreen::Person, false);
        g.set_person_id("p".into());
        open_screen(&g, StackScreen::Person);
        let z = g.get_detail_z();

        let ticket = begin(&g, StackScreen::Detail, true);
        g.set_detail_id("b".into());
        press_back(&w);
        assert!(!wanted(ticket));
        assert_eq!(*opened.borrow(), [("a".to_string(), "Movie".to_string())]);

        // The router opens "a" again: it lands where it was, not on top of the person.
        let again = begin(&g, StackScreen::Detail, true);
        g.set_detail_id("a".into());
        assert!(wanted(again));
        open_screen(&g, StackScreen::Detail);
        g.set_app_content_loading(false);
        assert_eq!(g.get_detail_z(), z);
        assert!(g.get_person_z() > z);

        // Putting it back is cancelled too: closed, not tried for ever.
        begin(&g, StackScreen::Detail, true);
        g.set_detail_id("b".into());
        press_back(&w);
        begin(&g, StackScreen::Detail, true);
        press_back(&w);
        assert!(!g.get_show_detail() && g.get_show_person());
        assert_eq!(g.get_detail_id(), "");
        assert_eq!(opened.borrow().len(), 2);
    }

    /// A page that fails to load puts the old one back; an older open's failure leaves the overlay
    /// of the one loading now.
    #[test]
    fn a_failed_page_ends_only_its_own_overlay() {
        let (w, opened) = film_page();
        let g = AppState::get(&w);
        let film = begin(&g, StackScreen::Detail, true);
        g.set_detail_id("b".into());
        let album = begin(&g, StackScreen::Album, true);
        assert!(failed(&g, StackScreen::Detail, film));
        assert!(g.get_app_content_loading(), "the album is still loading");
        assert_eq!(opened.borrow().len(), 1);
        assert!(failed(&g, StackScreen::Album, album));
        assert!(!g.get_app_content_loading());

        // A profile switch: nothing lands, nothing comes back.
        let ticket = begin(&g, StackScreen::Detail, true);
        reset();
        assert!(!wanted(ticket) && !landed(StackScreen::Detail));
    }
}
