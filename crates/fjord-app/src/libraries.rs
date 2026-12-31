// ── fjord-app · libraries.rs ─────────────────────────────────────────────────
//   The sidebar's Library group (AppState.library-entries): Fjord's four type grids (TV Shows,
//   Movies, Collections, Music — everything of a kind on the server) or, Settings → Interface →
//   Library shows = "server" (per profile), the server's own libraries in its order.
//   Entry / type_entries / server_entries  the two lists (pure, unit-tested; type_entries matches
//                   AppState's default — tested): a server library opens its type's grid (tvshows →
//                   1, movies → 2, boxsets → 3, music → 4, playlists → 4 in the Playlists view),
//                   narrowed to its own items only when the type's whole list holds more: another
//                   library of that kind, or a mixed one (view_id); other kinds (books, photos,
//                   mixed…) are left out
//   with_music_assistant  Music Assistant's library (ma_library/grid.rs): behind Music while all music is
//                   from there; an entry of its own below the others when it's beside Jellyfin's, or no
//                   entry has all music. Gone while it shows: Music's grid
//   refresh_entries  the active profile's list → AppState.library-entries: types at once; server:
//                   the cached list (library_views.json), then /UserViews (saved; dropped if the
//                   session or the setting changed meanwhile). apply_entries keeps the shown entry.
//                   Session start (auth.rs, startup.rs) and the Settings change call it
//   view ids        one library's item ids per kind (VIEW_IDS, UI thread): view_filter (what
//                   browse::refresh_library_display narrows the grid to; an empty set while they
//                   load), ensure_view_ids (open_library / the music view toggle: fetch once, again
//                   after mark_stale — ws.rs's LibraryChanged), reset (reset_session_state: also
//                   back to the type list, so no profile sees another's library names)
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use fjord_api::models::MediaItem;
use slint::{Global, Model, ModelRc, VecModel};
use tracing::{debug, warn};

use crate::config::FjordState;
use crate::ma_library::Mode;
use crate::{AppState, LibraryEntry, MainWindow};

/// Settings → Interface → Library shows: Fjord's four type grids.
pub(crate) const SOURCE_TYPES: &str = "types";
/// Settings → Interface → Library shows: the server's own libraries.
pub(crate) const SOURCE_SERVER: &str = "server";

/// One Library entry (AppState's LibraryEntry, before Slint).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: String,
    pub title: String,
    pub nav: i32,
    pub view_id: String,
    pub music_view: i32,
}

impl Entry {
    fn to_slint(&self) -> LibraryEntry {
        LibraryEntry {
            name: self.name.as_str().into(),
            title: self.title.as_str().into(),
            nav: self.nav,
            view_id: self.view_id.as_str().into(),
            music_view: self.music_view,
        }
    }
}

/// Fjord's four type grids — the same list as AppState.library-entries' default.
pub(crate) fn type_entries() -> Vec<Entry> {
    [
        ("TV Shows", "All Shows", 1),
        ("Movies", "All Movies", 2),
        ("Collections", "Collections", 3),
        ("Music", "All Music", 4),
    ]
    .into_iter()
    .map(|(name, title, nav)| Entry {
        name: name.into(),
        title: title.into(),
        nav,
        view_id: String::new(),
        music_view: -1,
    })
    .collect()
}

/// The signed-in profile's library in Music Assistant, when none of the entries is that already.
fn music_assistant_entry(g: &AppState, others: &[Entry]) -> Option<Entry> {
    let name = match Mode::shown(g) {
        Mode::Jellyfin => return None,
        // The server's libraries are there instead of one Music, or it has none.
        Mode::One if others.iter().any(|e| e.nav == 4 && e.view_id.is_empty()) => return None,
        Mode::One => "All Music",
        Mode::Beside => "Music Assistant",
    };
    Some(Entry {
        name: name.into(),
        title: name.into(),
        nav: 4,
        view_id: crate::ma_library::grid::VIEW_ID.into(),
        music_view: -1,
    })
}

/// The type grid a server library's kind opens (nav, music view), None for a kind Fjord has no
/// grid for. Playlists: Fjord's playlists are audio ones, in the Music grid's Playlists view.
fn grid_for(collection_type: &str) -> Option<(i32, i32)> {
    match collection_type {
        "tvshows" => Some((1, -1)),
        "movies" => Some((2, -1)),
        "boxsets" => Some((3, -1)),
        "music" => Some((4, -1)),
        "playlists" => Some((4, 2)),
        _ => None,
    }
}

/// The server's libraries (/UserViews, in its order) as entries. Narrowed to the library's own
/// items only where the kind can be (films, shows, music) and the type's whole list holds more than
/// that library: the server has another library of the kind, or a mixed one (no CollectionType —
/// it has films and shows but no entry of its own). Collections and playlists aren't narrowed: the
/// Collections library holds every collection, and inside the Playlists library the server ignores
/// the type filter (JELLYFIN.md).
pub(crate) fn server_entries(views: &[MediaItem]) -> Vec<Entry> {
    let kind = |v: &MediaItem| v.collection_type.clone().unwrap_or_default();
    let mut count: HashMap<String, usize> = HashMap::new();
    for v in views {
        *count.entry(kind(v)).or_default() += 1;
    }
    let mixed = views
        .iter()
        .any(|v| matches!(kind(v).as_str(), "" | "unknown" | "mixed"));
    views
        .iter()
        .filter_map(|v| {
            let k = kind(v);
            let (nav, music_view) = grid_for(&k)?;
            let narrowed = match k.as_str() {
                "tvshows" | "movies" => mixed || count[&k] > 1,
                "music" => count[&k] > 1,
                _ => false,
            };
            Some(Entry {
                name: v.name.clone(),
                title: v.name.clone(),
                nav,
                view_id: if narrowed {
                    v.id.clone()
                } else {
                    String::new()
                },
                music_view,
            })
        })
        .collect()
}

/// Puts `entries` into the sidebar. A grid that's showing keeps its entry if the new list has it
/// (same grid, same library — Playlists stays Playlists, not Music's own entry); otherwise it's no
/// longer narrowed to a library that's gone from the list, and is redrawn.
fn set_entries(w: &MainWindow, mut entries: Vec<Entry>) {
    let g = AppState::get(w);
    let was_music_assistant =
        g.get_show_library() && g.get_library_view_id() == crate::ma_library::grid::VIEW_ID;
    entries.extend(music_assistant_entry(&g, &entries));
    if apply_entries(&g, &entries) {
        // Its place is taken by the rest of the music.
        let music = entries.iter().position(|e| e.nav == 4);
        match music.filter(|_| was_music_assistant) {
            Some(i) => {
                let in_grid = !g.get_library_sidebar_focused();
                g.invoke_sidebar_open_grid(i as i32);
                g.set_library_sidebar_focused(!in_grid);
            }
            None => crate::browse::refresh_library_display(w),
        }
    }
}

/// AppState.music-mode changed: Music Assistant's entry comes or goes.
pub(crate) fn with_music_assistant(w: &MainWindow) {
    let shown = AppState::get(w).get_library_entries();
    let others = shown
        .iter()
        .filter(|e| e.view_id != crate::ma_library::grid::VIEW_ID)
        .map(|e| Entry {
            name: e.name.into(),
            title: e.title.into(),
            nav: e.nav,
            view_id: e.view_id.into(),
            music_view: e.music_view,
        })
        .collect();
    set_entries(w, others);
}

/// set_entries without the redraw; true when the shown grid lost its library filter.
fn apply_entries(g: &AppState, entries: &[Entry]) -> bool {
    let current = g.get_library_entries();
    let same = current.row_count() == entries.len()
        && entries
            .iter()
            .enumerate()
            .all(|(i, e)| current.row_data(i).is_some_and(|c| c == e.to_slint()));
    if same {
        return false;
    }
    let shown =
        (g.get_show_library()).then(|| (g.get_active_nav(), g.get_library_view_id().to_string()));
    // Two entries can share a grid (Music and the server's Playlists), so the one selected decides.
    let selected_view = usize::try_from(g.get_library_entry())
        .ok()
        .and_then(|i| current.row_data(i))
        .map(|e| e.music_view);
    let rows: Vec<LibraryEntry> = entries.iter().map(Entry::to_slint).collect();
    g.set_library_entries(ModelRc::new(VecModel::from(rows)));
    let entry = shown
        .as_ref()
        .and_then(|(nav, view)| {
            let same_grid = |e: &Entry| e.nav == *nav && e.view_id == *view;
            entries
                .iter()
                .position(|e| same_grid(e) && Some(e.music_view) == selected_view)
                .or_else(|| entries.iter().position(same_grid))
        })
        .map_or(-1, |i| i as i32);
    g.set_library_entry(entry);
    debug!("library entries: {} ({entry} shown)", entries.len());
    let unfiltered = entry < 0 && shown.is_some_and(|(_, view)| !view.is_empty());
    if unfiltered {
        g.set_library_view_id("".into());
    }
    unfiltered
}

/// Puts the active profile's Library entries into the sidebar: the type list at once, or the
/// server's libraries — first as last fetched, then fresh from /UserViews.
pub(crate) fn refresh_entries(
    state: &Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let (source, client) = {
        let s = state.lock().unwrap();
        (s.config.active().library_source.clone(), s.client.clone())
    };
    let client = match client {
        Some(c) if source == SOURCE_SERVER => c,
        _ => {
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ww.upgrade() {
                    set_entries(&w, type_entries());
                }
            });
            return;
        }
    };
    let state = Arc::clone(state);
    rt.spawn(async move {
        let user_id = client.user_id.clone();
        let push = |views: Vec<MediaItem>, how: &'static str| {
            let entries = server_entries(&views);
            debug!(
                "library entries: {} server libraries ({how})",
                entries.len()
            );
            let ww = ww.clone();
            let state = Arc::clone(&state);
            let client = Arc::clone(&client);
            let _ = slint::invoke_from_event_loop(move || {
                if !crate::session_current(&state, &client) {
                    return;
                }
                // The setting went back to Fjord's own list while the server answered.
                let wanted = state.lock().unwrap().config.active().library_source == SOURCE_SERVER;
                if !wanted {
                    debug!("library entries: dropped the server's libraries — no longer chosen");
                    return;
                }
                if let Some(w) = ww.upgrade() {
                    set_entries(&w, entries);
                }
            });
        };
        let cached = {
            let user_id = user_id.clone();
            tokio::task::spawn_blocking(move || crate::home::load_library_views_cache(&user_id))
                .await
                .ok()
                .flatten()
        };
        if let Some(views) = cached {
            push(views, "cached");
        }
        match client.get_user_views().await {
            Ok(views) => {
                let to_save = views.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    crate::home::save_library_views_cache(&user_id, &to_save)
                })
                .await;
                push(views, "from the server");
            }
            Err(e) => {
                warn!("library entries: /UserViews failed: {e:#}");
                crate::show_toast(
                    ww.clone(),
                    format!(
                        "Couldn't load the server's libraries — {}",
                        crate::short_error(&e)
                    ),
                );
            }
        }
    });
}

// ── One library's items ───────────────────────────────────────────────────

/// The kind of item a type grid narrows by (the server's item type), None when it isn't narrowed:
/// Collections, and the Music grid's Playlists view.
fn narrowed_kind(nav: i32, music_view: i32) -> Option<&'static str> {
    match (nav, music_view) {
        (1, _) => Some("Series"),
        (2, _) => Some("Movie"),
        (4, 0) => Some("MusicArtist"),
        (4, 1) => Some("MusicAlbum"),
        _ => None,
    }
}

/// The server library the grid is narrowed to (Music Assistant's entry has its own lists).
fn narrowed_to(g: &AppState) -> Option<String> {
    let view = g.get_library_view_id();
    (!view.is_empty() && !g.get_library_music_assistant()).then(|| view.into())
}

struct ViewIds {
    ids: Rc<HashSet<String>>,
    generation: u64,
}

thread_local! {
    static VIEW_IDS: RefCell<HashMap<(String, &'static str), ViewIds>> = RefCell::new(HashMap::new());
    static FETCHING: RefCell<HashSet<(String, &'static str)>> = RefCell::new(HashSet::new());
}

/// Bumped by mark_stale: cached ids from an older generation are fetched again on the next open.
static GENERATION: AtomicU64 = AtomicU64::new(0);

/// The ids the grid shows (browse::refresh_library_display), None when it isn't narrowed. While
/// they load: an empty set — never the whole type under a library's name.
pub(crate) fn view_filter(g: &AppState) -> Option<Rc<HashSet<String>>> {
    let view = narrowed_to(g)?;
    let kind = narrowed_kind(g.get_active_nav(), g.get_library_music_view())?;
    Some(VIEW_IDS.with(|v| {
        v.borrow()
            .get(&(view, kind))
            .map_or_else(|| Rc::new(HashSet::new()), |c| Rc::clone(&c.ids))
    }))
}

/// Fetches the shown library's ids for the shown kind unless they're cached and current (open_library,
/// the Music grid's view toggle); the grid is refreshed when they land, if it still shows them.
pub(crate) fn ensure_view_ids(
    g: &AppState,
    state: &Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let Some(view) = narrowed_to(g) else { return };
    let Some(kind) = narrowed_kind(g.get_active_nav(), g.get_library_music_view()) else {
        return;
    };
    let generation = GENERATION.load(Ordering::Relaxed);
    let key = (view.clone(), kind);
    let current = VIEW_IDS.with(|v| {
        v.borrow()
            .get(&key)
            .is_some_and(|c| c.generation == generation)
    });
    if current || !FETCHING.with(|f| f.borrow_mut().insert(key.clone())) {
        return;
    }
    let Some(client) = state.lock().unwrap().client.clone() else {
        FETCHING.with(|f| f.borrow_mut().remove(&key));
        return;
    };
    let state = Arc::clone(state);
    rt.spawn(async move {
        let result = client.get_library_item_ids(&view, kind).await;
        let _ = slint::invoke_from_event_loop(move || {
            FETCHING.with(|f| f.borrow_mut().remove(&key));
            if !crate::session_current(&state, &client) {
                return;
            }
            let Some(w) = ww.upgrade() else { return };
            let ids = match result {
                Ok(ids) => ids,
                Err(e) => {
                    warn!("library {view}: {kind} ids failed: {e:#}");
                    crate::show_toast(
                        ww.clone(),
                        format!("Couldn't load this library — {}", crate::short_error(&e)),
                    );
                    return;
                }
            };
            debug!("library {view}: {} {kind} id(s)", ids.len());
            VIEW_IDS.with(|v| {
                v.borrow_mut().insert(
                    key,
                    ViewIds {
                        ids: Rc::new(ids.into_iter().collect()),
                        generation,
                    },
                )
            });
            let g = AppState::get(&w);
            if g.get_show_library()
                && g.get_library_view_id() == view.as_str()
                && narrowed_kind(g.get_active_nav(), g.get_library_music_view()) == Some(kind)
            {
                crate::browse::refresh_library_display(&w);
            }
        });
    });
}

/// The server's libraries changed (ws.rs's LibraryChanged, any thread): the cached ids are kept
/// for showing but fetched again on the next open.
pub(crate) fn mark_stale() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Sign-out / profile switch (reset_session_state): no ids, no shown entry, and the type list
/// until the next session's refresh_entries — another profile may not see these libraries.
pub(crate) fn reset(g: &AppState) {
    VIEW_IDS.with(|v| v.borrow_mut().clear());
    FETCHING.with(|f| f.borrow_mut().clear());
    apply_entries(g, &type_entries());
    g.set_library_entry(-1);
    g.set_library_view_id("".into());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view(id: &str, name: &str, kind: Option<&str>) -> MediaItem {
        serde_json::from_value(serde_json::json!({
            "Id": id, "Name": name, "Type": "CollectionFolder", "CollectionType": kind,
        }))
        .unwrap()
    }

    /// The server's order and names; narrowed only where the server has more of a kind (a second
    /// library, or a mixed one: Shows here); kinds without a grid left out; Playlists in the Music grid's Playlists view.
    #[test]
    fn server_libraries_become_entries() {
        let views = [
            view("a", "Shows", Some("tvshows")),
            view("b", "Films", Some("movies")),
            view("c", "Music", Some("music")),
            view("d", "Books", Some("books")),
            view("e", "Collections", Some("boxsets")),
            view("f", "Kids' films", Some("movies")),
            view("g", "Mixed", None),
            view("h", "Playlists", Some("playlists")),
        ];
        let entries = server_entries(&views);
        let got: Vec<(&str, i32, &str, i32)> = entries
            .iter()
            .map(|e| (e.name.as_str(), e.nav, e.view_id.as_str(), e.music_view))
            .collect();
        assert_eq!(
            got,
            [
                ("Shows", 1, "a", -1),
                ("Films", 2, "b", -1),
                ("Music", 4, "", -1),
                ("Collections", 3, "", -1),
                ("Kids' films", 2, "f", -1),
                ("Playlists", 4, "", 2),
            ]
        );
        assert!(entries.iter().all(|e| e.title == e.name));
    }

    /// A mixed library's films and shows are in the whole-type lists, so the server's only film and
    /// show libraries are narrowed beside one; music isn't in it.
    #[test]
    fn a_mixed_library_narrows_films_and_shows() {
        let views = [
            view("a", "Shows", Some("tvshows")),
            view("b", "Films", Some("movies")),
            view("c", "Music", Some("music")),
            view("g", "Mixed", None),
        ];
        let ids: Vec<String> = server_entries(&views)
            .into_iter()
            .map(|e| e.view_id)
            .collect();
        assert_eq!(ids, ["a", "b", ""]);
    }

    /// Narrowed kinds per grid: shows, films, artists, albums — not collections or playlists.
    #[test]
    fn only_some_grids_narrow() {
        assert_eq!(narrowed_kind(1, -1), Some("Series"));
        assert_eq!(narrowed_kind(2, 0), Some("Movie"));
        assert_eq!(narrowed_kind(3, 0), None);
        assert_eq!(narrowed_kind(4, 0), Some("MusicArtist"));
        assert_eq!(narrowed_kind(4, 1), Some("MusicAlbum"));
        assert_eq!(narrowed_kind(4, 2), None);
    }

    /// AppState's default list is type_entries(), so the sidebar is right before Rust sets it.
    #[test]
    fn the_window_starts_with_the_type_list() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let shown: Vec<LibraryEntry> = g.get_library_entries().iter().collect();
        let types: Vec<LibraryEntry> = type_entries().iter().map(Entry::to_slint).collect();
        assert_eq!(shown, types);
    }

    /// A grid that's showing keeps its entry when the list changes, if the new list has it.
    #[test]
    fn the_shown_grid_keeps_its_entry() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.invoke_sidebar_select_grid(1);
        assert_eq!((g.get_active_nav(), g.get_library_entry()), (2, 1));
        g.set_show_library(true);
        let views = [
            view("b", "Films", Some("movies")),
            view("a", "Shows", Some("tvshows")),
        ];
        assert!(!apply_entries(&g, &server_entries(&views)));
        assert_eq!(
            g.get_library_entry(),
            0,
            "Films is the Movies grid, now first"
        );

        // Music and the server's Playlists share the Music grid: Playlists stays selected.
        let views = [
            view("c", "Music", Some("music")),
            view("h", "Playlists", Some("playlists")),
        ];
        apply_entries(&g, &server_entries(&views));
        g.invoke_sidebar_select_grid(1);
        let views = [
            view("b", "Films", Some("movies")),
            view("c", "Music", Some("music")),
            view("h", "Playlists", Some("playlists")),
        ];
        assert!(!apply_entries(&g, &server_entries(&views)));
        assert_eq!(g.get_library_entry(), 2, "Playlists, not Music");

        // Two film libraries: the second one's grid is narrowed to it…
        let views = [
            view("b", "Films", Some("movies")),
            view("f", "Kids' films", Some("movies")),
        ];
        assert!(!apply_entries(&g, &server_entries(&views)));
        g.invoke_sidebar_select_grid(1);
        assert_eq!(g.get_library_view_id(), "f");
        // …and no longer once it's gone from the list.
        assert!(apply_entries(&g, &type_entries()));
        assert_eq!(g.get_library_entry(), -1);
        assert_eq!(g.get_library_view_id(), "");
        reset(&g);
        assert_eq!(g.get_library_entry(), -1);
        assert_eq!(g.get_library_entries().row_count(), 4);
    }

    fn names(g: &AppState) -> Vec<String> {
        let entries = g.get_library_entries();
        entries.iter().map(|e| e.name.into()).collect()
    }

    /// Beside Jellyfin's music, Music Assistant's has an entry below the others, whichever list they
    /// are, and is never narrowed like a server library.
    #[test]
    fn music_assistant_has_an_entry_beside_jellyfins() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let types = ["TV Shows", "Movies", "Collections", "Music"];
        with_music_assistant(&w);
        assert_eq!(names(&g), types);
        g.set_music_mode(2);
        with_music_assistant(&w);
        with_music_assistant(&w);
        assert_eq!(names(&g)[..4], types);
        assert_eq!(names(&g)[4..], ["Music Assistant"]);

        let views = [view("c", "Songs", Some("music"))];
        set_entries(&w, server_entries(&views));
        assert_eq!(names(&g), ["Songs", "Music Assistant"]);
        g.invoke_sidebar_select_grid(1);
        assert_eq!(g.get_active_nav(), 4);
        assert!(view_filter(&g).is_none());
        // The server's list comes again: it stays the shown one.
        set_entries(&w, type_entries());
        assert_eq!(g.get_library_entry(), 4);
        assert!(g.get_library_music_assistant());

        g.set_music_mode(0);
        set_entries(&w, server_entries(&views));
        assert_eq!(names(&g), ["Songs"]);
    }

    /// While all music is Music Assistant's there's one Music; only where no entry has everything,
    /// there's another one that does.
    #[test]
    fn one_music_needs_no_second_entry() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_music_mode(1);
        with_music_assistant(&w);
        assert_eq!(names(&g), ["TV Shows", "Movies", "Collections", "Music"]);
        g.invoke_sidebar_select_grid(3);
        assert!(g.get_library_music_assistant());
        set_entries(&w, server_entries(&[view("c", "Songs", Some("music"))]));
        assert_eq!(names(&g), ["Songs"]);
        let two = [
            view("c", "Songs", Some("music")),
            view("d", "Kids' songs", Some("music")),
        ];
        set_entries(&w, server_entries(&two));
        assert_eq!(names(&g), ["Songs", "Kids' songs", "All Music"]);
        g.invoke_sidebar_select_grid(1);
        assert!(!g.get_library_music_assistant(), "that library's own");
        g.invoke_sidebar_select_grid(2);
        assert!(g.get_library_music_assistant());
        g.set_music_mode(0);
        with_music_assistant(&w);
        assert_eq!(names(&g), ["Songs", "Kids' songs"]);
    }

    /// Signed out while it shows: the rest of the music takes its place, the keys stay where they were.
    #[test]
    fn signing_out_opens_the_other_music() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        for in_grid in [true, false] {
            g.set_music_mode(2);
            with_music_assistant(&w);
            g.invoke_sidebar_open_grid(4);
            g.set_library_sidebar_focused(!in_grid);
            assert!(g.get_library_music_assistant());
            g.set_music_mode(0);
            with_music_assistant(&w);
            assert_eq!((g.get_active_nav(), g.get_library_entry()), (4, 3));
            assert!(g.get_show_library() && !g.get_library_music_assistant());
            assert_eq!(g.get_library_sidebar_focused(), !in_grid);
        }
        // Another grid isn't disturbed.
        g.set_music_mode(2);
        with_music_assistant(&w);
        g.invoke_sidebar_open_grid(1);
        g.set_music_mode(0);
        with_music_assistant(&w);
        assert_eq!((g.get_active_nav(), g.get_library_entry()), (2, 1));
    }
}
