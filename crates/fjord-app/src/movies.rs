// ── fjord-app · movies.rs ────────────────────────────────────────────────────
//   LibraryKind                        Movies | Collections | Artists | Albums | Playlists;
//                                      get_all/set_all accessors
//   push_library_cards                 decoded cards → the kind's model via
//                                      apply_cards_preserving_identity; keeps each row's existing
//                                      poster, unplayed_count and on_watchlist; library-display
//                                      goes through browse::refresh_library_display (sorted order)
//   spawn_library_poster_loading       shared async: poster::load_grid_posters batches →
//                                      push_library_cards (the grid fills as posters arrive)
//   spawn_movies/collections/artists/albums/playlists_poster_loading  thin wrappers per kind
//   wire_library                       callbacks moved from main() (0.5.0 step 3): lazy library
//                                      grid (open_library ends browse.rs's grid wait; a Library
//                                      entry's own music view; one server library's ids via
//                                      libraries::ensure_view_ids) + Artists/Albums toggle; Music
//                                      Assistant's entry has its lists from ma_library::grid (its
//                                      view of a search, "All", isn't kept in the config)
//   spawn_library_fetch                the grid's list for a nav, once per session; also ws.rs's
//                                      refresh after LibraryChanged
//   spawn_movies_list_fetch            the movie list with or without posters (Discover needs only
//                                      ProviderIds); session-guarded; posters at most once per
//                                      session (movie_posters_loaded)
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::{Arc, Mutex};

use fjord_api::{JellyfinClient, models::MediaItem};
use slint::{Global, Model, ModelRc, SharedString, VecModel};

use crate::AppState;
use crate::config::FjordState;
use crate::{CardItem, MainWindow};

// (id, title, subtitle, year, played, is_favorite, resume_pct, unplayed_count) — raw
// item metadata, pre-poster-decode.
type CardMeta = (String, String, String, i32, bool, bool, f32, i32);
// CardMeta's fields, Slint-ready (SharedString) plus the decoded poster buffer
// (None when that item has no poster or decode failed).
type DecodedCard = (
    SharedString,
    SharedString,
    SharedString,
    i32,
    bool,
    bool,
    f32,
    i32,
    Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
);

#[derive(Copy, Clone)]
enum LibraryKind {
    Movies,
    Collections,
    Artists,
    Albums,
    Playlists,
}

impl LibraryKind {
    fn item_type(self) -> &'static str {
        match self {
            Self::Movies => "Movie",
            Self::Collections => "BoxSet",
            Self::Artists => "MusicArtist",
            Self::Albums => "MusicAlbum",
            Self::Playlists => "Playlist",
        }
    }
    fn active_nav(self) -> i32 {
        match self {
            Self::Movies => 2,
            Self::Collections => 3,
            Self::Artists => 4,
            Self::Albums => 4,
            Self::Playlists => 4,
        }
    }
    fn set_all(self, g: &AppState, model: ModelRc<CardItem>) {
        match self {
            Self::Movies => g.set_all_movies(model),
            Self::Collections => g.set_all_collections(model),
            Self::Artists => g.set_all_artists(model),
            Self::Albums => g.set_all_albums(model),
            Self::Playlists => g.set_all_playlists(model),
        }
    }
    fn get_all(self, g: &AppState) -> ModelRc<CardItem> {
        match self {
            Self::Movies => g.get_all_movies(),
            Self::Collections => g.get_all_collections(),
            Self::Artists => g.get_all_artists(),
            Self::Albums => g.get_all_albums(),
            Self::Playlists => g.get_all_playlists(),
        }
    }
    // For Albums/Artists, only overwrite library-display when the current music view matches.
    fn matches_library_display(self, g: &AppState) -> bool {
        match self {
            Self::Artists => g.get_library_music_view() == 0,
            Self::Albums => g.get_library_music_view() == 1,
            Self::Playlists => g.get_library_music_view() == 2,
            _ => true,
        }
    }
}

// Build decoded cards and push them to AppState from the Slint event loop.
// Called at both the normal completion point and the panic-flush fallback.
fn push_library_cards(
    decoded: Vec<DecodedCard>,
    kind: LibraryKind,
    window_weak: slint::Weak<MainWindow>,
) {
    let _ = slint::invoke_from_event_loop(move || {
        let Some(w) = window_weak.upgrade() else {
            return;
        };
        let g = AppState::get(&w);
        let old = kind.get_all(&g);
        // Prefer whatever poster the row already has over a freshly-decoded one,
        // even when the new decode succeeded: apply_cards_preserving_identity only
        // avoids destroying/recreating card elements when ids/order match, but a
        // *different* (even if pixel-identical) slint::Image handle still means
        // swapping the texture for every card in the batch — visibly disruptive
        // for a large grid even without any element recreation. Only a row that
        // never had a poster yet takes the fresh decode.
        let old_by_id: std::collections::HashMap<String, CardItem> = (0..old.row_count())
            .filter_map(|i| old.row_data(i))
            .map(|c| (c.id.to_string(), c))
            .collect();
        let items: Vec<CardItem> = decoded
            .into_iter()
            .map(
                |(id, title, subtitle, year, played, is_fav, rpct, upc, buf)| {
                    let mut h = CardItem::default();
                    let existing_poster = old_by_id
                        .get(id.as_str())
                        .filter(|c| c.has_poster)
                        .map(|c| c.poster.clone());
                    let existing_watchlist = old_by_id.get(id.as_str()).map(|c| c.on_watchlist);
                    h.id = id;
                    h.item_type = kind.item_type().into();
                    h.title = title;
                    h.subtitle = subtitle;
                    h.year = year;
                    h.has_played = played;
                    h.is_favorite = is_fav;
                    h.resume_pct = rpct;
                    h.unplayed_count = upc;
                    if let Some(poster) = existing_poster {
                        h.poster = poster;
                        h.has_poster = true;
                    } else if let Some(spb) = buf {
                        h.poster = slint::Image::from_rgba8(spb);
                        h.has_poster = true;
                    }
                    // Carry on_watchlist forward like the poster (no FjordState here): a patch from
                    // resync_jellyfin_watchlist_stars/discover_toggle_watchlist must survive the
                    // next rebuild — the Library Grid's Movies view is built only through this
                    // function.
                    if let Some(on_watchlist) = existing_watchlist {
                        h.on_watchlist = on_watchlist;
                    }
                    h
                },
            )
            .collect();
        tracing::debug!(
            "push_library_cards[{}]: applying {} card(s)",
            kind.item_type(),
            items.len()
        );
        let model = crate::apply_cards_preserving_identity(&old, items);
        kind.set_all(&g, model);
        // Route through refresh_library_display (like poster.rs::push_decoded_series
        // does for TV) instead of setting library-display directly to `model` — model
        // is in raw network/decode order, not the user's chosen sort. Setting it
        // directly showed items in that raw order first, then any later call to
        // refresh_library_display (e.g. the library-search-clear a NavItem double-click
        // fires) would re-sort by title and visibly reshuffle — a flash TV never had
        // because it already went through the sorted path from the start.
        if g.get_show_library()
            && g.get_active_nav() == kind.active_nav()
            && g.get_library_query().is_empty()
            && kind.matches_library_display(&g)
        {
            crate::browse::refresh_library_display(&w);
        }
    });
}

// ── spawn_library_poster_loading ──────────────────────────────────────────────

fn spawn_library_poster_loading(
    client: Arc<JellyfinClient>,
    items: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
    kind: LibraryKind,
) {
    rt_handle.spawn(async move {
        if items.is_empty() {
            let ww = window_weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ww.upgrade() {
                    kind.set_all(&AppState::get(&w), ModelRc::new(VecModel::default()));
                }
            });
            return;
        }

        let meta: Vec<CardMeta> = items
            .iter()
            .map(|i| {
                (
                    i.id.clone(),
                    i.card_title(),
                    i.card_subtitle(),
                    i.production_year.unwrap_or(0) as i32,
                    i.user_data.played,
                    i.user_data.is_favorite,
                    i.resume_pct(),
                    i.user_data.unplayed_item_count,
                )
            })
            .collect();
        // (id, primary image tag) — the tag revalidates cached artwork.
        let ids: Vec<(String, Option<String>)> = items
            .iter()
            .map(|i| (i.id.clone(), i.primary_image_tag().map(str::to_string)))
            .collect();
        crate::poster::load_grid_posters(&client, &ids, kind.item_type(), |mut bufs| {
            let decoded: Vec<DecodedCard> = meta
                .iter()
                .map(|(cid, title, subtitle, year, played, is_fav, rpct, upc)| {
                    (
                        SharedString::from(cid.as_str()),
                        SharedString::from(title.as_str()),
                        SharedString::from(subtitle.as_str()),
                        *year,
                        *played,
                        *is_fav,
                        *rpct,
                        *upc,
                        bufs.remove(cid),
                    )
                })
                .collect();
            push_library_cards(decoded, kind, window_weak.clone());
        })
        .await;
    });
}

pub(crate) fn spawn_movies_poster_loading(
    client: Arc<JellyfinClient>,
    movies: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    spawn_library_poster_loading(client, movies, window_weak, rt_handle, LibraryKind::Movies);
}

pub(crate) fn spawn_collections_poster_loading(
    client: Arc<JellyfinClient>,
    cols: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    spawn_library_poster_loading(
        client,
        cols,
        window_weak,
        rt_handle,
        LibraryKind::Collections,
    );
}

pub(crate) fn spawn_artists_poster_loading(
    client: Arc<JellyfinClient>,
    artists: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    spawn_library_poster_loading(
        client,
        artists,
        window_weak,
        rt_handle,
        LibraryKind::Artists,
    );
}

pub(crate) fn spawn_albums_poster_loading(
    client: Arc<JellyfinClient>,
    albums: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    spawn_library_poster_loading(client, albums, window_weak, rt_handle, LibraryKind::Albums);
}

pub(crate) fn spawn_playlists_poster_loading(
    client: Arc<JellyfinClient>,
    playlists: Vec<MediaItem>,
    window_weak: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    spawn_library_poster_loading(
        client,
        playlists,
        window_weak,
        rt_handle,
        LibraryKind::Playlists,
    );
}

// ── wire_library (moved from main(), 0.5.0 step 3) ───────────────────────
/// Wires lazy library grid + Artists/Albums toggle: open_library, library_music_view_changed.
pub(crate) fn wire_library(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    // ── lazy library grid ─────────────────────────────────────────────────────
    {
        let state_ol = Arc::clone(&state);
        let ww_ol = window.as_weak();
        let rth_ol = rt.handle().clone();
        AppState::get(&window).on_open_library(move |nav| {
            // Synchronously initialise sort/filter/query for this library type before any async
            // work.
            {
                // A Library entry may open the Music grid in a view of its own (the server's
                // Playlists library — libraries.rs); otherwise the profile's last view.
                let entry_view = ww_ol.upgrade().and_then(|w| {
                    let g = AppState::get(&w);
                    let i = usize::try_from(g.get_library_entry()).ok()?;
                    let e = g.get_library_entries().row_data(i)?;
                    (e.nav == nav && e.music_view >= 0).then_some(e.music_view)
                });
                if let Some(w) = ww_ol.upgrade() {
                    AppState::get(&w).set_library_former_view(-1);
                }
                // Songs and Radio are only there with Music Assistant's lists.
                let views: Vec<i32> = ww_ol
                    .upgrade()
                    .map(|w| AppState::get(&w).get_library_views())
                    .map(|views| views.iter().map(|v| v.id).collect())
                    .unwrap_or_default();
                let (sort_val, music_view) = {
                    let s = state_ol.lock().unwrap();
                    let cp = s.config.active();
                    let music_view = entry_view.unwrap_or(cp.library_music_view as i32);
                    let music_view = if views.contains(&music_view) {
                        music_view
                    } else {
                        0
                    };
                    let sort = match nav {
                        1 => cp.library_series_sort,
                        2 => cp.library_movies_sort,
                        3 => cp.library_collections_sort,
                        4 => cp.music_sort(music_view),
                        _ => 0,
                    };
                    (sort, music_view)
                };
                if let Some(w) = ww_ol.upgrade() {
                    let g = AppState::get(&w);
                    // A real open (a click, or the waiting grid itself) ends any wait.
                    crate::browse::cancel_grid_wait(&g);
                    crate::browse::reseed_shuffle();
                    g.set_library_sort(sort_val as i32);
                    g.set_library_filter_unwatched(false);
                    g.set_library_filter_favorites(false);
                    g.set_library_query("".into());
                    g.set_library_sort_cursor(0);
                    g.set_library_back_focused(false);
                    g.set_library_has_filters(nav != 3 && nav != 4);
                    if nav == 4 {
                        g.set_library_music_view(music_view);
                    }
                    if g.get_library_music_assistant() {
                        let ctx = crate::ma_library::Ctx::new(&state_ol, &ww_ol, &rth_ol);
                        crate::ma_library::grid::opened(&ctx);
                        browse::refresh_library_display(&w);
                        return;
                    }
                    browse::refresh_library_display(&w);
                    // One of the server's libraries: its own items' ids (libraries.rs).
                    crate::libraries::ensure_view_ids(&g, &state_ol, ww_ol.clone(), &rth_ol);
                }
            }
            spawn_library_fetch(nav, Arc::clone(&state_ol), ww_ol.clone(), rth_ol.clone());
        });
    }

    // ── music library view toggle (Artists ↔ Albums) ─────────────────────────
    {
        let state_mv = Arc::clone(&state);
        let ww_mv = window.as_weak();
        let rth_mv = rt.handle().clone();
        AppState::get(&window).on_library_music_view_changed(move |view| {
            // What a search found, of every kind: neither a view to come back to nor sorted.
            if view == crate::ma_library::grid::ALL {
                if let Some(w) = ww_mv.upgrade() {
                    let g = AppState::get(&w);
                    g.set_library_music_view(view);
                    g.set_library_focused(0);
                    g.set_library_focused_row(0);
                    let ctx = crate::ma_library::Ctx::new(&state_mv, &ww_mv, &rth_mv);
                    crate::ma_library::grid::opened(&ctx);
                    browse::refresh_library_display(&w);
                }
                return;
            }
            {
                let mut s = state_mv.lock().unwrap();
                let cp = s.config.active_mut();
                cp.library_music_view = view.clamp(0, 4) as u8;
                // Restore the correct sort for the new view.
                let sort_val = cp.music_sort(view);
                let cfg = s.config.clone();
                drop(s);
                crate::config::save_config(&cfg);
                if let Some(w) = ww_mv.upgrade() {
                    let g = AppState::get(&w);
                    g.set_library_music_view(view);
                    g.set_library_sort(sort_val as i32);
                    g.set_library_focused(0);
                    g.set_library_focused_row(0);
                    if g.get_library_music_assistant() {
                        let ctx = crate::ma_library::Ctx::new(&state_mv, &ww_mv, &rth_mv);
                        crate::ma_library::grid::opened(&ctx);
                        browse::refresh_library_display(&w);
                        return;
                    }
                    browse::refresh_library_display(&w);
                    crate::libraries::ensure_view_ids(&g, &state_mv, ww_mv.clone(), &rth_mv);
                }
            }
            // Trigger a fetch of the other data source if not yet done.
            let (need_fetch, already_fetched) = {
                let s = state_mv.lock().unwrap();
                match view {
                    1 => (!s.albums_fetched, s.albums_fetched),
                    2 => (!s.playlists_fetched, s.playlists_fetched),
                    _ => (!s.artists_fetched, s.artists_fetched),
                }
            };
            let _ = already_fetched; // suppress unused warning
            if need_fetch {
                let state_f = Arc::clone(&state_mv);
                let ww_f = ww_mv.clone();
                let ww_f2 = ww_mv.clone();
                let Some(client) = state_mv.lock().unwrap().client.as_ref().map(Arc::clone) else {
                    return;
                };
                let client2 = Arc::clone(&client);
                let rth_spawn = rth_mv.clone();
                rth_mv.spawn(async move {
                    let user_id = client.user_id.clone();
                    if view == 2 {
                        match client.get_all_playlists().await {
                            Ok(playlists) => {
                                {
                                    let mut s = state_f.lock().unwrap();
                                    s.all_playlists = playlists.clone();
                                    s.playlists_fetched = true;
                                }
                                save_playlists_cache(&user_id, &playlists);
                                let playlists2 = playlists.clone();
                                let ww_p = ww_f.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = ww_p.upgrade() {
                                        AppState::get(&w).set_all_playlists(items_to_model(
                                            &playlists2,
                                            &std::collections::HashSet::new(),
                                        ));
                                        if AppState::get(&w).get_show_library()
                                            && AppState::get(&w).get_library_music_view() == 2
                                        {
                                            browse::refresh_library_display(&w);
                                        }
                                    }
                                });
                                spawn_playlists_poster_loading(
                                    client2,
                                    playlists,
                                    ww_f2,
                                    rth_spawn.clone(),
                                );
                            }
                            Err(e) => warn!("music view playlists fetch: {:#}", e),
                        }
                    } else if view == 1 {
                        match client.get_all_albums().await {
                            Ok(albums) => {
                                {
                                    let mut s = state_f.lock().unwrap();
                                    s.all_albums = albums.clone();
                                    s.albums_fetched = true;
                                }
                                save_albums_cache(&user_id, &albums);
                                let albums2 = albums.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = ww_f.upgrade() {
                                        AppState::get(&w).set_all_albums(items_to_model(
                                            &albums2,
                                            &std::collections::HashSet::new(),
                                        ));
                                        if AppState::get(&w).get_show_library()
                                            && AppState::get(&w).get_library_music_view() == 1
                                        {
                                            browse::refresh_library_display(&w);
                                        }
                                    }
                                });
                                spawn_albums_poster_loading(
                                    client2,
                                    albums,
                                    ww_f2,
                                    rth_spawn.clone(),
                                );
                            }
                            Err(e) => warn!("music view albums fetch: {:#}", e),
                        }
                    } else {
                        match client.get_album_artists().await {
                            Ok(artists) => {
                                {
                                    let mut s = state_f.lock().unwrap();
                                    s.all_artists = artists.clone();
                                    s.artists_fetched = true;
                                }
                                save_artists_cache(&user_id, &artists);
                                let artists2 = artists.clone();
                                let _ = slint::invoke_from_event_loop(move || {
                                    if let Some(w) = ww_f.upgrade() {
                                        AppState::get(&w).set_all_artists(items_to_model(
                                            &artists2,
                                            &std::collections::HashSet::new(),
                                        ));
                                        if AppState::get(&w).get_show_library()
                                            && AppState::get(&w).get_library_music_view() == 0
                                        {
                                            browse::refresh_library_display(&w);
                                        }
                                    }
                                });
                                spawn_artists_poster_loading(
                                    client2,
                                    artists,
                                    ww_f2,
                                    rth_spawn.clone(),
                                );
                            }
                            Err(e) => warn!("music view artists fetch: {:#}", e),
                        }
                    }
                });
            }
        });
    }
}

// ── spawn_library_fetch ───────────────────────────────────────────────────────
// Network-refresh the library list for `nav` (1 TV, 2 Movies, 3 Collections, 4
// Artists + Albums + Playlists), once per session (*_fetched flags); ws.rs calls it to
// refresh the open grid after LibraryChanged clears those flags. Applied through
// home::refresh_row_preserving_posters so posters already decoded from the startup cache
// don't flash.
pub(crate) fn spawn_library_fetch(
    nav: i32,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
) {
    // Moved from main.rs: names resolve as they did there.
    use crate::*;
    let s = state.lock().unwrap();
    let Some(client) = s.client.as_ref().map(Arc::clone) else {
        return;
    };
    // Captured once up front (client.user_id — the session this whole call
    // is under, more direct than re-deriving from state.config.active()),
    // cloned into each of the nav==3/4 spawned fetches below rather than
    // re-derived per-task at save time (see home.rs's own cache-namespacing
    // doc comment).
    let user_id = client.user_id.clone();
    if nav == 1 {
        // TV: all_series already loaded at startup; poster loading runs then too.
        let series = s.all_series.clone();
        drop(s);
        let ww2 = ww.clone();
        let rth2 = rt.clone();
        if !series.is_empty() {
            tracing::debug!(
                "spawn_library_fetch[TV]: re-decoding {} already-loaded series (grid opened/switched to)",
                series.len()
            );
            spawn_series_poster_loading(client, series, ww2, rth2, Arc::clone(&state));
        }
        return;
    }
    if nav == 3 {
        // Collections: lazy-fetch from network once per session.
        if s.collections_fetched {
            return;
        }
        drop(s);
        let state2 = Arc::clone(&state);
        let ww2 = ww.clone();
        let ww3 = ww.clone();
        let rt3 = rt.clone();
        let user_id3 = user_id.clone();
        rt.spawn(async move {
            match client.get_all_boxsets().await {
                Ok(cols) => {
                    // Same session-guard fix as spawn_movies_list_fetch's
                    // own copy of this class of bug (code-review 2026-08-16).
                    if !session_current(&state2, &client) {
                        debug!("spawn_library_fetch[Collections]: session changed mid-flight, discarding");
                        return;
                    }
                    {
                        let mut s = state2.lock().unwrap();
                        s.all_collections    = cols.clone();
                        s.collections_fetched = true;
                    }
                    save_collections_cache(&user_id3, &cols);
                    let cols2 = cols.clone();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ww2.upgrade() {
                            let g = AppState::get(&w);
                            tracing::debug!("spawn_library_fetch[Collections]: network fetch landed, {} item(s)", cols2.len());
                            g.set_all_collections(refresh_row_preserving_posters(&g.get_all_collections(), &cols2));
                            if AppState::get(&w).get_show_library() {
                                browse::refresh_library_display(&w);
                            }
                        }
                    });
                    spawn_collections_poster_loading(client, cols, ww3, rt3);
                }
                Err(e) => warn!("open_library collections: {:#}", e),
            }
        });
        return;
    }
    if nav == 4 {
        let artists_done = s.artists_fetched;
        let albums_done = s.albums_fetched;
        let playlists_done = s.playlists_fetched;
        if artists_done && albums_done && playlists_done {
            return;
        }
        drop(s);
        // Fetch artists if not yet done.
        if !artists_done {
            let state_a = Arc::clone(&state);
            let ww2 = ww.clone();
            let ww3 = ww.clone();
            let rt3 = rt.clone();
            let client_a = Arc::clone(&client);
            let user_id_a = user_id.clone();
            rt.spawn(async move {
                match client_a.get_album_artists().await {
                    Ok(artists) => {
                        if !session_current(&state_a, &client_a) {
                            debug!("spawn_library_fetch[Artists]: session changed mid-flight, discarding");
                            return;
                        }
                        {
                            let mut s = state_a.lock().unwrap();
                            s.all_artists     = artists.clone();
                            s.artists_fetched = true;
                        }
                        save_artists_cache(&user_id_a, &artists);
                        let artists2 = artists.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ww2.upgrade() {
                                let g = AppState::get(&w);
                                tracing::debug!("spawn_library_fetch[Artists]: network fetch landed, {} item(s)", artists2.len());
                                g.set_all_artists(refresh_row_preserving_posters(&g.get_all_artists(), &artists2));
                                if AppState::get(&w).get_show_library() && AppState::get(&w).get_library_music_view() == 0 {
                                    browse::refresh_library_display(&w);
                                }
                            }
                        });
                        spawn_artists_poster_loading(client_a, artists, ww3, rt3);
                    }
                    Err(e) => warn!("open_library artists: {:#}", e),
                }
            });
        }
        // Fetch albums if not yet done.
        if !albums_done {
            let state_b = Arc::clone(&state);
            let ww2b = ww.clone();
            let ww3b = ww.clone();
            let rt3b = rt.clone();
            let client_b = Arc::clone(&client);
            let user_id_b = user_id.clone();
            rt.spawn(async move {
                match client_b.get_all_albums().await {
                    Ok(albums) => {
                        if !session_current(&state_b, &client_b) {
                            debug!("spawn_library_fetch[Albums]: session changed mid-flight, discarding");
                            return;
                        }
                        {
                            let mut s = state_b.lock().unwrap();
                            s.all_albums     = albums.clone();
                            s.albums_fetched = true;
                        }
                        save_albums_cache(&user_id_b, &albums);
                        let albums2 = albums.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ww2b.upgrade() {
                                let g = AppState::get(&w);
                                tracing::debug!("spawn_library_fetch[Albums]: network fetch landed, {} item(s)", albums2.len());
                                g.set_all_albums(refresh_row_preserving_posters(&g.get_all_albums(), &albums2));
                                if AppState::get(&w).get_show_library() && AppState::get(&w).get_library_music_view() == 1 {
                                    browse::refresh_library_display(&w);
                                }
                            }
                        });
                        spawn_albums_poster_loading(client_b, albums, ww3b, rt3b);
                    }
                    Err(e) => warn!("open_library albums: {:#}", e),
                }
            });
        }
        // Fetch playlists if not yet done.
        if !playlists_done {
            let state_p = Arc::clone(&state);
            let ww2p = ww.clone();
            let ww3p = ww.clone();
            let rt3p = rt.clone();
            let client_p = Arc::clone(&client);
            let user_id_p = user_id.clone();
            rt.spawn(async move {
                match client_p.get_all_playlists().await {
                    Ok(playlists) => {
                        if !session_current(&state_p, &client_p) {
                            debug!("spawn_library_fetch[Playlists]: session changed mid-flight, discarding");
                            return;
                        }
                        {
                            let mut s = state_p.lock().unwrap();
                            s.all_playlists     = playlists.clone();
                            s.playlists_fetched = true;
                        }
                        save_playlists_cache(&user_id_p, &playlists);
                        let playlists2 = playlists.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(w) = ww2p.upgrade() {
                                let g = AppState::get(&w);
                                tracing::debug!("spawn_library_fetch[Playlists]: network fetch landed, {} item(s)", playlists2.len());
                                g.set_all_playlists(refresh_row_preserving_posters(&g.get_all_playlists(), &playlists2));
                                if AppState::get(&w).get_show_library() && AppState::get(&w).get_library_music_view() == 2 {
                                    browse::refresh_library_display(&w);
                                }
                            }
                        });
                        spawn_playlists_poster_loading(client_p, playlists, ww3p, rt3p);
                    }
                    Err(e) => warn!("open_library playlists: {:#}", e),
                }
            });
        }
        return;
    }
    // Movies (nav == 2): lazy-fetch from network once; cache pre-populates on warm start.
    drop(s);
    spawn_movies_list_fetch(state, ww, rt, true);
}

/// Metadata-only movie-list fetch/cache/state update, guarded by `movies_fetched` like
/// spawn_library_fetch's nav 2 branch (whichever runs first wins; a later `with_posters` call
/// still loads the posters once — `movie_posters_loaded`). `with_posters`:
/// spawn_library_fetch wants them (the grid is about to render); Discover doesn't — it only
/// needs fresh ProviderIds for find_local_item's in-library match, and decoding every
/// poster for that would be wasteful.
pub(crate) fn spawn_movies_list_fetch(
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
    with_posters: bool,
) {
    // Moved from main.rs: names resolve as they did there.
    use crate::*;
    let mut s = state.lock().unwrap();
    let Some(client) = s.client.as_ref().map(Arc::clone) else {
        return;
    };
    if s.movies_fetched {
        // Fetched already — but maybe only by Discover, which skips posters: the
        // grid still needs them, once (2026-10-10: after visiting Discover first,
        // the Movies grid never got posters for the rest of the session).
        if with_posters && !s.movie_posters_loaded {
            s.movie_posters_loaded = true;
            let movies = s.all_movies.clone();
            drop(s);
            debug!(
                "spawn_movies_list_fetch: list already fetched without posters, loading {} poster(s)",
                movies.len()
            );
            spawn_movies_poster_loading(client, movies, ww, rt);
        }
        return;
    }
    let user_id = client.user_id.clone();
    drop(s);
    let state2 = Arc::clone(&state);
    let ww2 = ww.clone();
    let ww3 = ww.clone();
    let ww4 = ww.clone();
    let rt3 = rt.clone();
    rt.spawn(async move {
        match client.get_all_movies().await {
            Ok(movies) => {
                // A profile switch mid-fetch must not land the old profile's movie list in the new
                // session (or set movies_fetched for it).
                if !session_current(&state2, &client) {
                    debug!("spawn_movies_list_fetch: session changed mid-flight, discarding");
                    return;
                }
                {
                    let mut s = state2.lock().unwrap();
                    s.all_movies = movies.clone();
                    s.movies_fetched = true;
                    if with_posters {
                        s.movie_posters_loaded = true;
                    }
                }
                save_movies_cache(&user_id, &movies);
                let movies2 = movies.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww2.upgrade() {
                        let g = AppState::get(&w);
                        tracing::debug!(
                            "spawn_movies_list_fetch: network fetch landed, {} item(s)",
                            movies2.len()
                        );
                        g.set_all_movies(refresh_row_preserving_posters(
                            &g.get_all_movies(),
                            &movies2,
                        ));
                        if AppState::get(&w).get_show_library() {
                            browse::refresh_library_display(&w);
                        }
                    }
                });
                if with_posters {
                    spawn_movies_poster_loading(client, movies, ww3, rt3);
                }
                // Re-resolve the watchlist stars now that all_movies is filled — the first resync
                // (from the watchlist fetch at startup) runs before this lazy fetch completes.
                // Cheap no-op otherwise.
                crate::discover::resync_jellyfin_watchlist_stars(Arc::clone(&state2), ww4).await;
            }
            Err(e) => warn!("spawn_movies_list_fetch: {:#}", e),
        }
    });
}
