// ── fjord-app · context_menu.rs ──────────────────────────────────────────────
//   Model patchers (every CardItem model must be listed in card_models):
//   card_models / patch_card_everywhere  the one list of those models; change an item's card in each
//   update_card_in_all_models       patch has-played / is-favorite everywhere (incl. series next-up
//                                   cards, season tabs and the album-tracks TrackItem model);
//                                   update_user_data_in_all_models: the poster's progress bar too
//   patch_watchlist_on_jellyfin_models  in-library watchlist star by Jellyfin id (exact value, so
//                                   external removals clear it); from discover_toggle_watchlist and
//                                   discover's resync_jellyfin_watchlist_stars
//   remove_item_from_all_models     drop a deleted id from every model (WS ItemsRemoved,
//                                   purge_deleted_item); clamps library/series/season focus
//   remove_from_dynamic_rows        Next Up/Continue Watching/Not Watched, by item id or series id
//                                   (not series-next-up-cards — refresh_series_next_up does those)
//   remove_from_continue_watching   Continue Watching only, by item id (position 0, not played)
//   remove_from_favorites           the three favorite rows (WS IsFavorite=false)
//   reanchor_focus                  an item's new index by id after a model change
//   upsert_cards_in_model           WS delta merge by id; keeps posters and on_watchlist
//   update_series_unplayed_count    ±1 on the parent series card after mark-played (also detail.rs)
//   Menu:
//   resolve_tmdb_for_jellyfin_item  Movie/Series id → TMDB id + "movie"/"tv"
//                                   (provider_ids["Tmdb"]); also used by detail/series/collection
//   open_context_menu_state         set every context-menu AppState field (shared by the open
//                                   handlers), incl. the resolved Watchlist fields
//   wire_context_menu               open-context-menu (/-browse/-series-ep), mark played/unplayed
//                                   (then refresh_series_next_up), favourite, play from start
//                                   (series → next up; BoxSet toasts), Jellyfin-menu Watchlist row
//   existing_jellyfin_menu_rows / existing_discover_menu_rows  which row ids exist, in on-screen
//                                   order — Jellyfin: 0 Resume, 1–6 fixed, 12 Shuffle (an album,
//                                   artist or playlist: is_song_list), 7 Add to Playlist
//                                   (music), 9 Remove from Playlist, 8 Watchlist, 6 View Details
//                                   last (a Season: 4/5/6; View Details = open-detail, the
//                                   open_item.rs router); Discover: 1 Request/Edit, 2 Cancel,
//                                   3 Approve, 4 Decline, 6 Watchlist, 7 Blocklist, 5 View
//                                   Request, 0 View Details — gated by Seerr's real permissions
//   menu_rows                       those ids as MenuRows (icon, font, label; every symbol icon
//                                   pinned to SYMBOLS — INFO 🛈 replaced ℹ) — context_menu.slint
//                                   draws them (pure context-menu-rows: follows changes while
//                                   open), handle_key walks them
//   activate                        run a row (Enter and click): the Jellyfin actions (then close)
//                                   or discover's on_context_discover_* (they close)
//   handle_key                      Up/Down loop over menu_rows, Enter → activate, Back closes
//   Something of Music Assistant's ("ma:" ids) has rows of its own (no Resume, played mark or
//   Watchlist, but 10 Play Similar Songs and 11 Add to / Remove from Library), and every handler here
//   hands it to ma_library.
//   play_song_list                  an album's, artist's or playlist's songs, in order or shuffled
//   Queue:
//   find_title_in_state / find_title_in_models  title fallbacks by id
//   enqueue_item / enqueue_fetched / queue_from_context_menu  Play Next = the queue's front, Add to
//                                   Queue = its back; fetched items only in the session they're from
//                                   (during an album/playlist they play before it continues and
//                                   join it — queue.rs); Series → next-up episode,
//                                   MusicAlbum/MusicArtist → their tracks, BoxSet toasts
//   wire_queue_callbacks            on_queue_add_item / on_queue_play_next_item
//   Playlists:
//   wire_playlist_picker            open (populate + background refresh), select (add to existing),
//                                   create (POST /Playlists), name editing at the caret;
//                                   resolve_music_ids / music_container_tracks expand albums and
//                                   artists to tracks; refresh_playlists updates the state, cache
//                                   and models, reopens a showing playlist screen and refreshes the
//                                   Music dashboard's Playlists row
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::{Arc, Mutex};

use slint::{ComponentHandle, Global, Model, ModelRc, SharedString, VecModel};
use tracing::{debug, warn};

use crate::config::FjordState;
use crate::ma_library::{self, play::When};
use crate::playback::{QueueItem, VideoState, start_playback};
use crate::series::open_series_screen;
use crate::{AppState, CardItem, MainWindow, MenuRow};
use fjord_api::JellyfinClient;

/// Every model that holds CardItems of Jellyfin or Music Assistant items — the one list the patchers
/// below walk; a new model goes in here.
fn card_models(g: &AppState) -> Vec<ModelRc<CardItem>> {
    let mut models = vec![
        g.get_continue_watching(),
        g.get_next_up(),
        g.get_recently_added(),
        g.get_recently_added_movies(),
        g.get_continue_watching_movies(),
        g.get_not_watched_movies(),
        g.get_continue_watching_tv(),
        g.get_recently_added_tv(),
        g.get_not_watched_tv(),
        g.get_recently_added_collections(),
        g.get_unwatched_collections(),
        g.get_recently_added_albums(),
        g.get_recently_played_albums(),
        g.get_favorite_movies(),
        g.get_favorite_series(),
        g.get_favorite_albums(),
        g.get_music_playlists(),
        g.get_all_movies(),
        g.get_all_series(),
        g.get_library_display(),
        g.get_series_episode_cards(),
        g.get_series_next_up_cards(),
        g.get_collection_items(),
        g.get_detail_similar(),
        g.get_detail_collection(),
        g.get_series_similar(),
        g.get_person_filmography(),
    ];
    models.extend(crate::ma_library::rows::models(g));
    models
}

/// Change the card with this id in every model that has it, in place: the poster stays, and only
/// rows that really change are written (no rebuilt model, no flash).
fn patch_card_everywhere(g: &AppState, id: &str, patch: impl Fn(&mut CardItem)) {
    for model in card_models(g) {
        let row = (0..model.row_count()).find_map(|i| {
            let card = model.row_data(i)?;
            (card.id.as_str() == id).then_some((i, card))
        });
        if let Some((i, old)) = row {
            let mut card = old.clone();
            patch(&mut card);
            if card != old {
                model.set_row_data(i, card);
            }
        }
    }
}

/// Played / favorite of an item everywhere it's shown (None = unchanged); called after a
/// successful toggle.
pub(crate) fn update_card_in_all_models(
    w: &MainWindow,
    id: &str,
    played: Option<bool>,
    fav: Option<bool>,
) {
    update_user_data_in_all_models(w, id, played, fav, None);
}

/// The same with how far in it is (`resume_pct` 0–1, the poster's bar): what the server reports
/// after something was watched, also in another app (ws.rs's UserDataChanged).
pub(crate) fn update_user_data_in_all_models(
    w: &MainWindow,
    id: &str,
    played: Option<bool>,
    fav: Option<bool>,
    resume_pct: Option<f32>,
) {
    let g = AppState::get(w);
    // The album/playlist tracklist is TrackItem, not CardItem — patch it too so
    // the row's ♥ indicator / played dimming update without reopening the screen.
    {
        let tracks = g.get_album_tracks();
        for i in 0..tracks.row_count() {
            if let Some(mut t) = tracks.row_data(i)
                && t.id.as_str() == id
            {
                if let Some(p) = played {
                    t.has_played = p;
                }
                if let Some(f) = fav {
                    t.is_favorite = f;
                }
                // Not only the first: a playlist can have a song twice.
                tracks.set_row_data(i, t);
            }
        }
    }
    // Season tabs are SeasonEntry, not CardItem — patch them too, so reopening the menu on the
    // same tab shows the current state.
    {
        let seasons = g.get_series_seasons();
        for i in 0..seasons.row_count() {
            if let Some(mut s) = seasons.row_data(i)
                && s.id.as_str() == id
            {
                if let Some(p) = played {
                    s.played = p;
                }
                if let Some(f) = fav {
                    s.is_favorite = f;
                }
                seasons.set_row_data(i, s);
                break;
            }
        }
    }
    // The show page's Next Up keeps its episode's state beside the card, for its menu.
    if g.get_series_next_up_id().as_str() == id {
        if let Some(p) = played {
            g.set_series_next_up_has_played(p);
        }
        if let Some(pct) = resume_pct {
            g.set_series_next_up_resume_pct(pct);
        }
    }
    patch_card_everywhere(&g, id, |c| {
        if let Some(p) = played {
            c.has_played = p;
        }
        if let Some(f) = fav {
            c.is_favorite = f;
        }
        if let Some(pct) = resume_pct {
            c.resume_pct = pct;
        }
    });
}

/// Sets the watchlist star on NATIVE Jellyfin cards by Jellyfin item id — the counterpart
/// to discover's patch_watchlist_on_all_models (tmdb id, Discover models). Sets the exact value
/// (not add-only), so an external removal (e.g. Seerr's web UI) clears a stale star.
pub(crate) fn patch_watchlist_on_jellyfin_models(
    g: &AppState,
    jellyfin_id: &str,
    on_watchlist: bool,
) {
    patch_card_everywhere(g, jellyfin_id, |c| c.on_watchlist = on_watchlist);
}

// Remove an item from EVERY visible CardItem model — used when the server
// reports the item deleted (ws LibraryChanged ItemsRemoved) or a fetch 404s.
// Rebuild-filter (not patch) so the card disappears immediately.
pub(crate) fn remove_item_from_all_models(w: &MainWindow, id: &str) {
    let filter = |model: ModelRc<CardItem>| -> ModelRc<CardItem> {
        let kept: Vec<CardItem> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .filter(|c| c.id.as_str() != id)
            .collect();
        ModelRc::new(VecModel::from(kept))
    };
    let g = AppState::get(w);

    // §0 focus safety: capture whether an index-based focus in a currently open
    // screen points at the row about to disappear, so it can be clamped into the
    // new bounds below instead of silently landing on whatever now occupies that
    // slot (library-focused/series-focused-ep/season-focused-ep are all plain
    // integer indices with this exact risk).
    let lib_focus_hit = g.get_show_library()
        && g.get_library_display()
            .row_data(g.get_library_focused().max(0) as usize)
            .is_some_and(|c| c.id.as_str() == id);
    let series_ep_hit = g.get_show_series()
        && !g.get_series_in_season_row()
        && g.get_series_episode_cards()
            .row_data(g.get_series_focused_ep().max(0) as usize)
            .is_some_and(|c| c.id.as_str() == id);
    let season_ep_hit = g.get_show_season()
        && g.get_series_episode_cards()
            .row_data(g.get_season_focused_ep().max(0) as usize)
            .is_some_and(|c| c.id.as_str() == id);

    g.set_continue_watching(filter(g.get_continue_watching()));
    g.set_next_up(filter(g.get_next_up()));
    g.set_recently_added(filter(g.get_recently_added()));
    g.set_recently_added_movies(filter(g.get_recently_added_movies()));
    g.set_continue_watching_movies(filter(g.get_continue_watching_movies()));
    g.set_not_watched_movies(filter(g.get_not_watched_movies()));
    g.set_continue_watching_tv(filter(g.get_continue_watching_tv()));
    g.set_recently_added_tv(filter(g.get_recently_added_tv()));
    g.set_not_watched_tv(filter(g.get_not_watched_tv()));
    g.set_recently_added_collections(filter(g.get_recently_added_collections()));
    g.set_unwatched_collections(filter(g.get_unwatched_collections()));
    g.set_recently_added_albums(filter(g.get_recently_added_albums()));
    g.set_recently_played_albums(filter(g.get_recently_played_albums()));
    g.set_favorite_movies(filter(g.get_favorite_movies()));
    g.set_favorite_series(filter(g.get_favorite_series()));
    g.set_favorite_albums(filter(g.get_favorite_albums()));
    g.set_music_playlists(filter(g.get_music_playlists()));
    g.set_all_movies(filter(g.get_all_movies()));
    g.set_all_series(filter(g.get_all_series()));
    g.set_all_collections(filter(g.get_all_collections()));
    g.set_all_artists(filter(g.get_all_artists()));
    g.set_all_albums(filter(g.get_all_albums()));
    g.set_all_playlists(filter(g.get_all_playlists()));
    g.set_library_display(filter(g.get_library_display()));
    g.set_series_episode_cards(filter(g.get_series_episode_cards()));
    g.set_series_next_up_cards(filter(g.get_series_next_up_cards()));

    if lib_focus_hit {
        let len = g.get_library_display().row_count() as i32;
        g.set_library_focused(g.get_library_focused().clamp(0, (len - 1).max(0)));
    }
    if series_ep_hit {
        let len = g.get_series_episode_cards().row_count() as i32;
        g.set_series_focused_ep(g.get_series_focused_ep().clamp(0, (len - 1).max(0)));
    }
    if season_ep_hit {
        let len = g.get_series_episode_cards().row_count() as i32;
        g.set_season_focused_ep(g.get_season_focused_ep().clamp(0, (len - 1).max(0)));
    }
    g.set_collection_items(filter(g.get_collection_items()));
    g.set_detail_similar(filter(g.get_detail_similar()));
    g.set_detail_collection(filter(g.get_detail_collection()));
    g.set_series_similar(filter(g.get_series_similar()));
    g.set_person_filmography(filter(g.get_person_filmography()));
    crate::search::remove(&g, filter);
}

// Remove cards from curated rows (Next Up, Continue Watching, Not Watched) when an item is
// marked as played. Matches on card.id == id (the item itself) OR card.series_id == id (all
// episodes of a series that was marked played as a whole). Rebuilds the model rather than
// patching in-place so that removed rows collapse from the UI immediately.
pub(crate) fn remove_from_dynamic_rows(w: &MainWindow, id: &str) {
    let filter = |model: ModelRc<CardItem>| -> ModelRc<CardItem> {
        let kept: Vec<CardItem> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .filter(|c| c.id.as_str() != id && c.series_id.as_str() != id)
            .collect();
        ModelRc::new(VecModel::from(kept))
    };
    let g = AppState::get(w);
    g.set_next_up(filter(g.get_next_up()));
    g.set_continue_watching(filter(g.get_continue_watching()));
    g.set_continue_watching_movies(filter(g.get_continue_watching_movies()));
    g.set_continue_watching_tv(filter(g.get_continue_watching_tv()));
    g.set_not_watched_movies(filter(g.get_not_watched_movies()));
    g.set_not_watched_tv(filter(g.get_not_watched_tv()));
    g.set_unwatched_collections(filter(g.get_unwatched_collections()));
    // Do NOT touch series_next_up_cards here — leave the old card visible while
    // refresh_series_next_up fetches the replacement. update_card_in_all_models already
    // applied the ✓ badge. refresh_series_next_up will either replace the card or clear
    // the row (and redirect focus) once the server response arrives.
}

/// Take an item out of Continue Watching: its position is 0 and it isn't played. Only there: an
/// episode nobody has started still belongs in Next Up, a film in Not Watched. Only the item itself:
/// a show always has position 0, so its own message (e.g. its ♥ taken off) says nothing about its
/// episodes.
pub(crate) fn remove_from_continue_watching(w: &MainWindow, id: &str) {
    let filter = |model: ModelRc<CardItem>| -> ModelRc<CardItem> {
        if !(0..model.row_count()).any(|i| model.row_data(i).is_some_and(|c| c.id.as_str() == id)) {
            return model;
        }
        let kept: Vec<CardItem> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .filter(|c| c.id.as_str() != id)
            .collect();
        ModelRc::new(VecModel::from(kept))
    };
    let g = AppState::get(w);
    g.set_continue_watching(filter(g.get_continue_watching()));
    g.set_continue_watching_movies(filter(g.get_continue_watching_movies()));
    g.set_continue_watching_tv(filter(g.get_continue_watching_tv()));
}

/// Remove an id from the three favorites rows only — used when a WS UserDataChanged
/// event reports IsFavorite=false, distinct from remove_from_dynamic_rows (which is
/// about played/resume state, not favorite status; a played favorite should stay put).
pub(crate) fn remove_from_favorites(w: &MainWindow, id: &str) {
    let filter = |model: ModelRc<CardItem>| -> ModelRc<CardItem> {
        let kept: Vec<CardItem> = (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .filter(|c| c.id.as_str() != id)
            .collect();
        ModelRc::new(VecModel::from(kept))
    };
    let g = AppState::get(w);
    g.set_favorite_movies(filter(g.get_favorite_movies()));
    g.set_favorite_series(filter(g.get_favorite_series()));
    g.set_favorite_albums(filter(g.get_favorite_albums()));
}

// Find the new index of the item with a given id after a model mutation, so a
// keyboard-focus index can follow the same logical item instead of silently
// pointing at whatever now occupies its old position (library-focused,
// season-focused-ep, series-focused-ep are all plain integer indices with
// this exact risk). Returns None if the item is no longer present — callers
// should fall back to a screen-appropriate safe reset, not a stale index.
pub(crate) fn reanchor_focus(model: &ModelRc<CardItem>, focused_id: &str) -> Option<usize> {
    (0..model.row_count()).find(|&i| {
        model
            .row_data(i)
            .is_some_and(|c| c.id.as_str() == focused_id)
    })
}

/// Insert/replace `items` by id into a CardItem model — the WS delta-sync counterpart to
/// remove_item_from_all_models. `posters` holds already-decoded art for the delta
/// (poster::fetch_posters_for_delta, by item id); a miss keeps the row's existing poster
/// instead of flashing to none. Applied through crate::apply_cards_preserving_identity, so a
/// batch without new rows mutates in place.
pub(crate) fn upsert_cards_in_model(
    model: ModelRc<CardItem>,
    items: &[fjord_api::models::MediaItem],
    posters: &std::collections::HashMap<String, slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
) -> ModelRc<CardItem> {
    let mut rows: Vec<CardItem> = (0..model.row_count())
        .filter_map(|i| model.row_data(i))
        .collect();
    for item in items {
        // No FjordState access here (this is a pure model-merge fn) — same
        // carry-forward-from-existing-row idiom as home::refresh_row_preserving_posters
        // for on_watchlist (2026-07-20), right alongside the existing poster carry-forward.
        let mut card = crate::item_to_card_item(item, &std::collections::HashSet::new());
        if let Some(buf) = posters.get(&item.id) {
            card.poster = slint::Image::from_rgba8(buf.clone());
            card.has_poster = true;
        }
        match rows.iter_mut().find(|c| c.id.as_str() == item.id.as_str()) {
            Some(existing) => {
                if !card.has_poster && existing.has_poster {
                    card.poster = existing.poster.clone();
                    card.has_poster = true;
                }
                card.on_watchlist = existing.on_watchlist;
                *existing = card;
            }
            None => rows.push(card),
        }
    }
    // When nothing was appended, ids and order are unchanged and this mutates in place — other
    // cards keep their poster Images (a delta usually touches one or two of hundreds).
    crate::apply_cards_preserving_identity(&model, rows)
}

/// Local item → TMDB id via provider_ids["Tmdb"] (the reverse of discover's find_local_item),
/// scanning all_movies/all_series. Movie/Series only — Seerr's watchlist knows movie|tv. Gives
/// in-library items (which open this Jellyfin menu) a Watchlist row.
pub(crate) fn resolve_tmdb_for_jellyfin_item(
    s: &FjordState,
    id: &str,
    item_type: &str,
) -> Option<(String, &'static str)> {
    let (list, media_type): (&[fjord_api::models::MediaItem], &'static str) = match item_type {
        "Movie" => (&s.all_movies, "movie"),
        "Series" => (&s.all_series, "tv"),
        _ => return None,
    };
    list.iter()
        .find(|m| m.id == id)
        .and_then(|m| m.provider_ids.get("Tmdb"))
        .map(|tmdb_id| (tmdb_id.clone(), media_type))
}

// Bundled to keep open_context_menu_state under clippy's too-many-arguments limit.
struct OpenMenuArgs {
    id: SharedString,
    item_type: SharedString,
    played: bool,
    is_fav: bool,
    resume_pct: f32,
    series_id: SharedString,
}

fn open_context_menu_state(g: &AppState, state: &Arc<Mutex<FjordState>>, args: OpenMenuArgs) {
    let OpenMenuArgs {
        id,
        item_type,
        played,
        is_fav,
        resume_pct,
        series_id,
    } = args;
    // Only a playlist track sets this, right after opening (album.rs) — every other open clears it.
    g.set_context_menu_playlist_index(-1);
    g.set_context_menu_library(0);
    g.set_context_menu_item_id(id.clone());
    g.set_context_menu_item_type(item_type.clone());
    g.set_context_menu_series_id(series_id);
    g.set_context_menu_has_played(played);
    g.set_context_menu_is_favorite(is_fav);
    g.set_context_menu_resume_pct(resume_pct);
    {
        let s = state.lock().unwrap();
        match resolve_tmdb_for_jellyfin_item(&s, id.as_str(), item_type.as_str()) {
            Some((tmdb_id, media_type)) => {
                let on_watchlist = s.discover_watchlist_ids.contains(&(
                    if media_type == "movie" {
                        "DiscoverMovie"
                    } else {
                        "DiscoverTv"
                    },
                    tmdb_id.clone(),
                ));
                g.set_context_menu_jf_tmdb_id(tmdb_id.into());
                g.set_context_menu_jf_media_type(media_type.into());
                g.set_context_menu_on_watchlist(on_watchlist);
            }
            None => {
                g.set_context_menu_jf_tmdb_id("".into());
                g.set_context_menu_jf_media_type("".into());
                g.set_context_menu_on_watchlist(false);
            }
        }
    }
    // Initial focus from the visible-row list (a Season hides rows 0/1, so a fixed index could
    // land on an unmounted row).
    let rows = existing_jellyfin_menu_rows(g);
    g.set_context_menu_focused(rows.first().copied().unwrap_or(1));
    g.set_show_context_menu(true);
}

// Adjust a series card's unplayed_count by delta after an episode is marked played/unplayed.
pub(crate) fn update_series_unplayed_count(w: &MainWindow, series_id: &str, delta: i32) {
    let patch = |model: slint::ModelRc<crate::CardItem>| {
        for i in 0..model.row_count() {
            if let Some(mut c) = model.row_data(i)
                && c.id.as_str() == series_id
            {
                c.unplayed_count = (c.unplayed_count + delta).max(0);
                model.set_row_data(i, c);
                break;
            }
        }
    };
    let g = AppState::get(w);
    patch(g.get_continue_watching());
    patch(g.get_next_up());
    patch(g.get_recently_added());
    patch(g.get_recently_added_movies());
    patch(g.get_continue_watching_movies());
    patch(g.get_not_watched_movies());
    patch(g.get_continue_watching_tv());
    patch(g.get_recently_added_tv());
    patch(g.get_not_watched_tv());
    patch(g.get_all_movies());
    patch(g.get_all_series());
    patch(g.get_library_display());
    // Also update the series screen header badge if this series is currently open.
    if g.get_series_id().as_str() == series_id {
        g.set_series_unplayed_count((g.get_series_unplayed_count() + delta).max(0));
    }
}

pub(crate) fn wire_context_menu(
    window: &MainWindow,
    state: Arc<Mutex<FjordState>>,
    video: Arc<Mutex<VideoState>>,
    rt_handle: tokio::runtime::Handle,
) {
    // ── The rows (drawn by context_menu.slint) and a click on one ────────────
    {
        let ww = window.as_weak();
        AppState::get(window).on_context_menu_rows(move || {
            let rows = ww
                .upgrade()
                .map(|w| menu_rows(&AppState::get(&w)))
                .unwrap_or_default();
            ModelRc::new(VecModel::from(rows))
        });
        let ww = window.as_weak();
        AppState::get(window).on_context_menu_activate(move |id| {
            if let Some(w) = ww.upgrade() {
                activate(&AppState::get(&w), id);
            }
        });
    }
    // ── open-context-menu: called with full card data from Slint ─────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_open_context_menu(
            move |id, has_played, is_fav, resume_pct, item_type, series_id| {
                let Some(w) = ww.upgrade() else { return };
                let address = ma_library::uri(&id).map(str::to_string);
                open_context_menu_state(
                    &AppState::get(&w),
                    &state,
                    OpenMenuArgs {
                        id,
                        item_type,
                        played: has_played,
                        is_fav,
                        resume_pct,
                        series_id,
                    },
                );
                if let Some(address) = address {
                    let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                    ma_library::edit::library_row(&ctx, &AppState::get(&w), &address);
                }
            },
        );
    }

    // ── open-context-menu-browse: Rust resolves index into filtered_items ────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        AppState::get(window).on_open_context_menu_browse(move |index| {
            let Some(w) = ww.upgrade() else { return };
            let s = state.lock().unwrap();
            let Some(item) = s.filtered_items.get(index as usize) else {
                return;
            };
            let id = SharedString::from(item.id.as_str());
            let played = item.user_data.played;
            let is_fav = item.user_data.is_favorite;
            let resume_pct = item.resume_pct();
            let item_type = SharedString::from(item.item_type.as_str());
            let series_id = SharedString::from(item.series_id.as_deref().unwrap_or(""));
            let title = SharedString::from(item.display_name());
            drop(s);
            let g = AppState::get(&w);
            g.set_context_menu_title(title);
            open_context_menu_state(
                &g,
                &state,
                OpenMenuArgs {
                    id,
                    item_type,
                    played,
                    is_fav,
                    resume_pct,
                    series_id,
                },
            );
        });
    }

    // ── open-context-menu-series-ep: episode C-key context menu ─────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        AppState::get(window).on_open_context_menu_series_ep(
            move |id, has_played, is_fav, resume_pct, series_id| {
                let Some(w) = ww.upgrade() else { return };
                open_context_menu_state(
                    &AppState::get(&w),
                    &state,
                    OpenMenuArgs {
                        id,
                        item_type: "Episode".into(),
                        played: has_played,
                        is_fav,
                        resume_pct,
                        series_id,
                    },
                );
            },
        );
    }

    // ── context-jf-toggle-watchlist: Watchlist row of the JELLYFIN menu (row 8). The tmdb id and
    // media type are resolved at open time (open_context_menu_state); then it's the same
    // discover_toggle_watchlist the Discover menu uses.
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_context_jf_toggle_watchlist(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let tmdb_id_str = g.get_context_menu_jf_tmdb_id();
            let Ok(tmdb_id) = tmdb_id_str.parse::<i64>() else {
                warn!("seerr: on_context_jf_toggle_watchlist: bad tmdb id {tmdb_id_str:?}");
                return;
            };
            let media_type = g.get_context_menu_jf_media_type().to_string();
            let adding = !g.get_context_menu_on_watchlist();
            let title = g.get_context_menu_title().to_string();
            crate::discover::discover_toggle_watchlist(
                Arc::clone(&state),
                ww.clone(),
                rt.clone(),
                tmdb_id,
                media_type,
                title,
                adding,
                None,
            );
        });
    }

    // ── context-mark-played: toggle played state ──────────────────────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_context_mark_played(move |id, currently_played| {
            let s = state.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            drop(s);
            let id2 = id.to_string();
            // Capture series_id now (CR2-4): re-reading inside invoke_from_event_loop
            // would see whatever item the menu is open for at response time, not this one.
            let sid2 = ww
                .upgrade()
                .map(|w| AppState::get(&w).get_context_menu_series_id().to_string())
                .unwrap_or_default();
            let ww2 = ww.clone();
            let state2 = Arc::clone(&state);
            let client2 = Arc::clone(&client); // for refresh_series_next_up
            let rt2 = rt.clone(); // for refresh_series_next_up
            rt.spawn(async move {
                let result = if currently_played {
                    client.mark_unplayed(&id2).await
                } else {
                    client.mark_played(&id2).await
                };
                if let Err(e) = result {
                    warn!("mark played/unplayed failed: {e}");
                    crate::show_toast(ww2.clone(), "Couldn't update watch status".to_string());
                } else {
                    let new_played = !currently_played;
                    state2
                        .lock()
                        .unwrap()
                        .update_item_user_state(&id2, Some(new_played), None);
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(w) = ww2.upgrade() {
                            // Only update the menu display if it's still open for this item (CR-7).
                            if AppState::get(&w).get_context_menu_item_id().as_str() == id2 {
                                let g = AppState::get(&w);
                                g.set_context_menu_has_played(new_played);
                                // Resume row (0) disappears when item becomes fully played.
                                // Move focus to Play from Start (1) so Enter doesn't invoke resume.
                                if new_played && g.get_context_menu_focused() == 0 {
                                    g.set_context_menu_focused(1);
                                }
                            }
                            update_card_in_all_models(&w, &id2, Some(new_played), None);
                            if new_played {
                                // Remove from curated rows (Next Up, Continue Watching, Not
                                // Watched, series-next-up-cards). Matches card.id==id
                                // (episode/movie) and card.series_id==id (all episodes when a whole
                                // series is marked played).
                                remove_from_dynamic_rows(&w, &id2);
                            }
                            // Refresh the series Next Up row on any played-state change
                            // (mark-played OR unplayed) so the new first-unwatched episode appears
                            // immediately.
                            if !sid2.is_empty() {
                                crate::series::refresh_series_next_up(
                                    sid2.clone(),
                                    client2,
                                    ww2.clone(),
                                    rt2,
                                );
                            }
                            // Adjust unplayed badge on the parent series card if this is an
                            // episode.
                            if !sid2.is_empty() {
                                let delta = if new_played { -1 } else { 1 };
                                update_series_unplayed_count(&w, &sid2, delta);
                            }
                        }
                    });
                }
            });
        });
    }

    // ── context-toggle-fav: toggle favourite state ────────────────────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_context_toggle_fav(move |id, currently_fav| {
            if let Some(address) = ma_library::uri(&id) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::edit::favorite(&ctx, address, !currently_fav);
                return;
            }
            let s = state.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            drop(s);
            let id2 = id.to_string();
            let ww2 = ww.clone();
            let state2 = Arc::clone(&state);
            rt.spawn(async move {
                let result = if currently_fav {
                    client.unset_favorite(&id2).await
                } else {
                    client.set_favorite(&id2).await
                };
                if let Err(e) = result {
                    warn!("toggle favourite failed: {e}");
                    crate::show_toast(ww2, "Couldn't update favorite".to_string());
                    return;
                }
                let new_fav = !currently_fav;
                state2
                    .lock()
                    .unwrap()
                    .update_item_user_state(&id2, None, Some(new_fav));
                let ww3 = ww2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww2.upgrade() {
                        // Only update the menu display if it's still open for this item (CR-7).
                        if AppState::get(&w).get_context_menu_item_id().as_str() == id2 {
                            AppState::get(&w).set_context_menu_is_favorite(new_fav);
                        }
                        update_card_in_all_models(&w, &id2, None, Some(new_fav));
                    }
                });
                let rt2 = tokio::runtime::Handle::current();
                crate::home::refresh_favorites(client, ww3, rt2, state2);
            });
        });
    }

    // ── context-play-shuffled: an album, artist or playlist, from any of its songs ──
    {
        let (state, video) = (Arc::clone(&state), Arc::clone(&video));
        let (ww, rt) = (window.as_weak(), rt_handle.clone());
        AppState::get(window).on_context_play_shuffled(move |id| {
            if let Some(address) = ma_library::uri(&id) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::play::list(&ctx, address, None, Some(true));
            } else if let Some(w) = ww.upgrade() {
                let kind = AppState::get(&w).get_context_menu_item_type().to_string();
                play_song_list(id.into(), kind, true, &state, &video, &ww, &rt);
            }
        });
    }

    // ── Only something of Music Assistant's has these rows ───────────────────
    {
        let (state, ww, rt) = (Arc::clone(&state), window.as_weak(), rt_handle.clone());
        AppState::get(window).on_context_play_similar(move |id| {
            if let Some(address) = ma_library::uri(&id) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::play::similar(&ctx, address);
            }
        });
    }
    {
        let (state, ww, rt) = (Arc::clone(&state), window.as_weak(), rt_handle.clone());
        AppState::get(window).on_context_library(move |id| {
            if let (Some(w), Some(address)) = (ww.upgrade(), ma_library::uri(&id)) {
                let add = AppState::get(&w).get_context_menu_library() == 1;
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::edit::library(&ctx, address, add);
            }
        });
    }

    // ── context-play-from-start: play with no resume position ───────────────
    {
        let state = Arc::clone(&state);
        let video = Arc::clone(&video);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_context_play_from_start(move |id| {
            let id = id.to_string();
            if let Some(address) = ma_library::uri(&id) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::play::item(&ctx, address, When::Now);
                return;
            }
            let s  = state.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else { return };

            let ctype = ww.upgrade()
                .map(|w| AppState::get(&w).get_context_menu_item_type().to_string())
                .unwrap_or_default();
            // BoxSets have no stream of their own — the "Add to Queue" path already
            // guards against this (CR11-1); this entry point never got the same check,
            // so Enter on a fresh context menu (defaults to this row) played a dead URL.
            if ctype == "BoxSet" {
                crate::show_toast(ww.clone(), "Open the collection to play an item".to_string());
                return;
            }
            if is_song_list(&ctype) {
                drop(s);
                play_song_list(id, ctype, false, &state, &video, &ww, &rt);
                return;
            }

            // Series: find next-up episode and play it from the start
            if s.all_series.iter().any(|i| i.id == id) {
                let state2 = Arc::clone(&state);
                let video2 = Arc::clone(&video);
                let ww2    = ww.clone();
                let rt2    = rt.clone();
                drop(s);
                rt.spawn(async move {
                    let next = client.get_next_up_for_series(&id).await.ok().flatten();
                    if !crate::session_current(&state2, &client) {
                        return; // another profile by now
                    }
                    if let Some(next) = next {
                        let mut config = state2.lock().unwrap().player_config();
                        config.start_position_secs = None; // play from start of this episode
                        let url       = client.direct_play_url(&next.id);
                        let title     = next.display_name();
                        let ep_id     = next.id.clone();
                        let video_info = next.video_stream_info();
                        let _ = slint::invoke_from_event_loop(move || {
                            start_playback(url, ep_id, "Episode", title, config, client,
                                           Some(id), None, &video2, &ww2, &rt2,
                                           &state2, video_info);
                        });
                    } else {
                        let _ = slint::invoke_from_event_loop(move || {
                            open_series_screen(id, state2, ww2, rt2);
                        });
                    }
                });
                return;
            }

            let mut config = s.player_config();
            drop(s);
            config.start_position_secs = None;
            let play_url = client.direct_play_url(&id);
            let video2   = Arc::clone(&video);
            let ww2      = ww.clone();
            let rt2      = rt.clone();
            let state2   = Arc::clone(&state);
            rt.spawn(async move {
                let detail    = client.get_item_detail(&id).await
                    .inspect_err(|e| warn!("play-from-start: get_item_detail({id}) failed: {e:#}"))
                    .ok();
                let item_type = detail.as_ref().map(|i| i.item_type.clone()).unwrap_or_default();
                let series_id = detail.as_ref().and_then(|i| i.series_id.clone());
                if item_type == "Episode" && series_id.is_none() {
                    warn!("play-from-start: episode {} has no SeriesId — Up Next will be disabled for this session", id);
                }
                let video_info = detail.as_ref().and_then(|i| i.video_stream_info());
                let title     = detail.map(|i| i.display_name()).unwrap_or_else(|| id.clone());
                let _ = slint::invoke_from_event_loop(move || {
                    start_playback(play_url, id, &item_type, title, config, client,
                                   series_id, None, &video2, &ww2, &rt2,
                                   &state2, video_info);
                });
            });
        });
    }
}

/// An album, artist or playlist: it has no stream of its own (its id given to mpv opened the video
/// player on a dead address), so its songs are played.
fn is_song_list(item_type: &str) -> bool {
    matches!(item_type, "MusicAlbum" | "MusicArtist" | "Playlist")
}

fn play_song_list(
    id: String,
    item_type: String,
    shuffled: bool,
    state: &Arc<Mutex<FjordState>>,
    video: &Arc<Mutex<VideoState>>,
    ww: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let s = state.lock().unwrap();
    let Some(client) = s.client.as_ref().map(Arc::clone) else {
        return;
    };
    let mut config = s.player_config();
    drop(s);
    config.start_position_secs = None;
    let (state, video, ww, rt2) = (Arc::clone(state), Arc::clone(video), ww.clone(), rt.clone());
    rt.spawn(async move {
        let tracks = match music_container_tracks(&client, &id, &item_type).await {
            Ok(v) if !v.is_empty() => v,
            Ok(_) => {
                crate::show_toast(ww, "No tracks to play".to_string());
                return;
            }
            Err(e) => {
                warn!("play {item_type}: {e:#}");
                let text = "Couldn't play — check your server connection";
                crate::show_toast(ww, text.to_string());
                return;
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            crate::music::play_all(tracks, shuffled, config, client, &video, &ww, &rt2, &state);
        });
    });
}

// ── Queue helpers ─────────────────────────────────────────────────────────────

fn find_title_in_state(s: &FjordState, id: &str) -> String {
    for item in s
        .all_movies
        .iter()
        .chain(s.all_series.iter())
        .chain(s.all_albums.iter())
        .chain(s.all_artists.iter())
    {
        if item.id == id {
            return item.display_name();
        }
    }
    for eps in s.series_episode_cache.values() {
        for ep in eps {
            if ep.id == id {
                return ep.display_name();
            }
        }
    }
    id.to_string()
}

// Fallback title lookup across the visible Slint card models — episodes queued
// from home rows (Next Up, Continue Watching, …) aren't in any FjordState vec,
// so find_title_in_state fell through to the raw GUID (CR10-18).
fn find_title_in_models(g: &AppState, id: &str) -> Option<String> {
    let find = |model: ModelRc<CardItem>| -> Option<String> {
        (0..model.row_count())
            .filter_map(|i| model.row_data(i))
            .find(|c| c.id.as_str() == id)
            .map(|c| c.title.to_string())
    };
    find(g.get_continue_watching())
        .or_else(|| find(g.get_next_up()))
        .or_else(|| find(g.get_recently_added()))
        .or_else(|| find(g.get_recently_added_movies()))
        .or_else(|| find(g.get_continue_watching_movies()))
        .or_else(|| find(g.get_not_watched_movies()))
        .or_else(|| find(g.get_continue_watching_tv()))
        .or_else(|| find(g.get_recently_added_tv()))
        .or_else(|| find(g.get_not_watched_tv()))
        .or_else(|| find(g.get_library_display()))
        .or_else(|| find(g.get_series_episode_cards()))
        .or_else(|| find(g.get_series_next_up_cards()))
        .or_else(|| find(g.get_collection_items()))
        .or_else(|| find(g.get_detail_similar()))
        .or_else(|| find(g.get_detail_collection()))
        .or_else(|| find(g.get_series_similar()))
        .or_else(|| find(g.get_person_filmography()))
}

// Queue `item`: Play Next at the front of the queue, Add to Queue at its back. While an album or
// playlist plays, queued songs play before it continues and join it as they start (queue.rs
// first_queued_song / join_playlist), so Repeat All loops them and shuffle mixes them in.
fn enqueue_item(vs: &mut VideoState, item: QueueItem, play_next: bool) {
    // Upcoming order changes — drop any gapless-preloaded entry first.
    crate::playback::invalidate_preload(vs);
    if play_next {
        vs.queue.insert(0, item);
    } else {
        vs.queue.push(item);
    }
}

/// Queues fetched `items` in their order (UI thread) — nothing when another profile has come while
/// they were fetched.
fn enqueue_fetched(
    g: &AppState,
    state: &Mutex<FjordState>,
    client: &Arc<JellyfinClient>,
    video: &Mutex<VideoState>,
    items: Vec<QueueItem>,
    play_next: bool,
) {
    if !crate::session_current(state, client) {
        debug!(
            "not queueing {} item(s): their session has ended",
            items.len()
        );
        return;
    }
    let mut vs = video.lock().unwrap();
    if play_next {
        // Each goes to the queue's front — last first keeps the album's order.
        for item in items.into_iter().rev() {
            enqueue_item(&mut vs, item, true);
        }
    } else {
        for item in items {
            enqueue_item(&mut vs, item, false);
        }
    }
    crate::push_queue_display(&vs, g);
}

// Shared body for queue-add-item / queue-play-next-item. Series cards are
// resolved to their next unwatched episode first (CR10-7) — a raw series id
// has no stream, so enqueueing it verbatim produced an unplayable item.
fn queue_from_context_menu(
    g: &AppState,
    state: &Arc<Mutex<FjordState>>,
    video: &Arc<Mutex<VideoState>>,
    ww: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
    play_next: bool,
) {
    let id = g.get_context_menu_item_id().to_string();
    if let Some(address) = ma_library::uri(&id) {
        let when = if play_next { When::Next } else { When::Last };
        ma_library::play::item(&ma_library::Ctx::new(state, ww, rt), address, when);
        return;
    }
    let item_type = g.get_context_menu_item_type().to_string();
    let sid_str = g.get_context_menu_series_id().to_string();
    let series_id = if sid_str.is_empty() {
        None
    } else {
        Some(sid_str)
    };

    if item_type == "Series" {
        let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
            return;
        };
        let (video2, state2) = (Arc::clone(video), Arc::clone(state));
        let ww2 = ww.clone();
        rt.spawn(async move {
            match client.get_next_up_for_series(&id).await {
                Ok(Some(ep)) => {
                    let item = QueueItem {
                        id: ep.id.clone(),
                        item_type: "Episode".into(),
                        series_id: ep.series_id.clone().or(Some(id)),
                        title: ep.display_name(),
                        audio_meta: None,
                    };
                    let _ = slint::invoke_from_event_loop(move || {
                        let Some(w) = ww2.upgrade() else { return };
                        let g = AppState::get(&w);
                        enqueue_fetched(&g, &state2, &client, &video2, vec![item], play_next);
                    });
                }
                Ok(None) => {
                    crate::show_toast(ww2, "No unwatched episodes to queue".to_string());
                }
                Err(e) => {
                    warn!("queue series next-up failed: {e:#}");
                    crate::show_toast(
                        ww2,
                        "Couldn't queue series — check your server connection".to_string(),
                    );
                }
            }
        });
        return;
    }

    // The open site sets context-menu-title from the card/track; the state/model scans are a
    // fallback only (album tracks and dashboard albums are in neither — that showed the raw id).
    // MusicAlbum / MusicArtist expand to their Audio tracks: their own id has no stream.
    if item_type == "MusicAlbum" || item_type == "MusicArtist" || item_type == "Playlist" {
        let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
            return;
        };
        let (video2, state2) = (Arc::clone(video), Arc::clone(state));
        let ww2 = ww.clone();
        let itype2 = item_type.clone();
        rt.spawn(async move {
            let items = match music_container_tracks(&client, &id, &itype2).await {
                Ok(v) => v,
                Err(e) => {
                    warn!("queue container tracks failed: {e:#}");
                    crate::show_toast(
                        ww2,
                        "Couldn't queue — check your server connection".to_string(),
                    );
                    return;
                }
            };
            if items.is_empty() {
                crate::show_toast(ww2, "No tracks to queue".to_string());
                return;
            }
            let _ = slint::invoke_from_event_loop(move || {
                let Some(w) = ww2.upgrade() else { return };
                let g = AppState::get(&w);
                enqueue_fetched(&g, &state2, &client, &video2, items, play_next);
            });
        });
        return;
    }

    if item_type == "BoxSet" {
        crate::show_toast(ww.clone(), "Collections can't be queued".to_string());
        return;
    }

    let title = {
        let t = g.get_context_menu_title().to_string();
        if !t.is_empty() {
            t
        } else {
            let t = find_title_in_state(&state.lock().unwrap(), &id);
            if t == id {
                find_title_in_models(g, &id).unwrap_or(t)
            } else {
                t
            }
        }
    };
    let mut vs = video.lock().unwrap();
    enqueue_item(
        &mut vs,
        QueueItem {
            id,
            item_type,
            series_id,
            title,
            audio_meta: None,
        },
        play_next,
    );
    crate::push_queue_display(&vs, g); // also updates queue-count (CR10-6)
}

pub(crate) fn wire_queue_callbacks(
    window: &MainWindow,
    state: Arc<Mutex<FjordState>>,
    video: Arc<Mutex<VideoState>>,
    rt_handle: tokio::runtime::Handle,
) {
    {
        let state = Arc::clone(&state);
        let video = Arc::clone(&video);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_queue_add_item(move || {
            let Some(w) = ww.upgrade() else { return };
            queue_from_context_menu(&AppState::get(&w), &state, &video, &ww, &rt, false);
        });
    }
    {
        let state = Arc::clone(&state);
        let video = Arc::clone(&video);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_queue_play_next_item(move || {
            let Some(w) = ww.upgrade() else { return };
            queue_from_context_menu(&AppState::get(&w), &state, &video, &ww, &rt, true);
        });
    }
}

// ── Keyboard dispatch ─────────────────────────────────────────────────────────

/// Which row indices exist for the current Discover card, in on-screen (Up/Down) order — gaps
/// allowed, like the Jellyfin menu's Resume: 1 Request (not yet requested) or Edit Request
/// (requested, mine or admin), 2 Cancel Request (requested, and admin or mine+pending),
/// 3 Approve / 4 Decline (requested, admin), 6 Watchlist (always), 7 Blocklist, 5 View Request
/// (requested), 0 View Details (always, last — as in every menu). Indices are focus ids matched
/// against context_menu.slint's `row-index`, not an order. The first row gets the focus when the
/// menu opens (discover/wire.rs).
///
/// Gating follows Seerr's server/routes/request.ts: edit needs ownership or MANAGE_REQUESTS,
/// approve/decline MANAGE_REQUESTS — neither checks status; only cancel limits a non-admin
/// to PENDING (requests often auto-approve within seconds).
///
/// View Request always opens Seerr's Request Detail, even when the item is (partly) in the
/// library and the other rows redirect to the Jellyfin item (see open_discover_item_ex).
pub(crate) fn existing_discover_menu_rows(g: &AppState) -> Vec<i32> {
    let requested = !g.get_context_menu_request_id().as_str().is_empty();
    let pending = g.get_context_menu_request_pending();
    let mine = g.get_context_menu_request_mine();
    let admin = g.get_seerr_is_admin();
    let mut rows = Vec::with_capacity(8);
    if !requested || mine || admin {
        rows.push(1); // Request (not yet requested) or Edit Request
    }
    if requested && (admin || (mine && pending)) {
        rows.push(2); // Cancel Request
    }
    if requested && admin {
        rows.push(3); // Approve
        rows.push(4); // Decline
    }
    rows.push(6); // Watchlist (2026-07-18) — always visible
    // Blocklist: only for an untouched or already-blocklisted item (Seerr's own UI rule) and
    // an account with MANAGE_BLOCKLIST (separate from admin/MANAGE_REQUESTS, see
    // seerr-can-manage-blocklist).
    let availability = g.get_context_menu_availability();
    let can_blocklist = g.get_seerr_can_manage_blocklist()
        && (availability.as_str() == "" || availability.as_str() == "blocklisted");
    if can_blocklist {
        rows.push(7);
    }
    if requested {
        rows.push(5); // View Request
    }
    rows.push(0); // View Details — last in every menu
    debug!(
        "seerr: discover menu rows requested={requested} pending={pending} mine={mine} admin={admin} can_blocklist={can_blocklist} -> {rows:?}"
    );
    rows
}

/// Fixed row indices with gaps, in on-screen (Up/Down) order (like existing_discover_menu_rows):
/// 0 Resume (resume-pct > 0 && !played), 1 Play from Start, 2 Play Next, 3 Add to Queue, 4 Mark
/// Played, 5 Favourite, 7 Add to Playlist (music only), 9 Remove from Playlist (a track opened
/// from a playlist — context-menu-playlist-index), 8 Watchlist (a resolvable TMDB id + Seerr
/// connected), 6 View Details (always, last — as in every menu). A list, not a min/max range:
/// 7 can be absent while 8 is present. Something of Music Assistant's: it knows no resume position
/// and no played mark (rows 0, 4 and 8 aren't there), but 10 Play Similar Songs and 11 Add to /
/// Remove from Library; a station has no end and no page, so it's only played.
fn existing_jellyfin_menu_rows(g: &AppState) -> Vec<i32> {
    let item_type = g.get_context_menu_item_type();
    if is_music_assistants(g) {
        if item_type.as_str() == "Radio" {
            return vec![1, 5];
        }
        let mut rows = vec![1];
        if is_song_list(&item_type) {
            rows.push(12);
        }
        rows.extend([2, 3, 10, 5]);
        if is_music_type(item_type.as_str()) {
            rows.push(7);
        }
        if g.get_context_menu_playlist_index() >= 0 {
            rows.push(9);
        }
        if g.get_context_menu_library() > 0 {
            rows.push(11);
        }
        rows.push(6);
        return rows;
    }
    // A Season gets Mark Watched/Unwatched, Favourite and View Details only: it isn't playable
    // itself, and queue/playlist/watchlist don't apply. Matches the `if` exclusions on rows 1/2/3
    // in context_menu.slint (rows 0/7/8 exclude a Season by construction).
    if item_type.as_str() == "Season" {
        return vec![4, 5, 6];
    }
    // Search's.
    if item_type.as_str() == "Person" {
        return vec![6];
    }
    let mut rows = Vec::with_capacity(9);
    if g.get_context_menu_resume_pct() > 0.0 && !g.get_context_menu_has_played() {
        rows.push(0);
    }
    rows.push(1);
    if is_song_list(&item_type) {
        rows.push(12);
    }
    rows.extend([2, 3, 4, 5]);
    if is_music_type(item_type.as_str()) {
        rows.push(7);
    }
    if g.get_context_menu_playlist_index() >= 0 {
        rows.push(9); // Remove from Playlist (a track opened from a playlist)
    }
    if !g.get_context_menu_jf_tmdb_id().is_empty() && g.get_seerr_connected() {
        rows.push(8);
    }
    rows.push(6); // View Details — last in every menu
    rows
}

fn is_music_assistants(g: &AppState) -> bool {
    ma_library::uri(&g.get_context_menu_item_id()).is_some()
}

const SYMBOLS: &str = "Noto Sans Symbols 2";
/// View Details / View Request. U+1F6C8 is in Noto Sans Symbols 2; the ℹ (U+2139) it replaces is
/// in no bundled font, so the first menu searched the system fonts inside a frame (the 🗓 card's
/// 660 ms on Discover was the same thing).
const INFO: &str = "🛈";

fn menu_row(id: i32, icon: &str, icon_font: &str, label: &str) -> MenuRow {
    MenuRow {
        id,
        icon: icon.into(),
        icon_font: icon_font.into(),
        label: label.into(),
    }
}

/// The open menu's rows, top to bottom — what context_menu.slint draws (context-menu-rows, a
/// pure callback: the properties read here are tracked, so the menu follows changes while open,
/// e.g. a TMDB id resolving) and what Up/Down walk. Ids: existing_*_menu_rows.
pub(crate) fn menu_rows(g: &AppState) -> Vec<MenuRow> {
    let discover = g
        .get_context_menu_item_type()
        .as_str()
        .starts_with("Discover");
    let star = |on: bool| if on { "★" } else { "☆" };
    let watch_label = |on: bool| {
        if on {
            "Remove from Watchlist"
        } else {
            "Add to Watchlist"
        }
    };
    if discover {
        let on = g.get_context_menu_on_watchlist();
        let blocklisted = g.get_context_menu_availability().as_str() == "blocklisted";
        let requested = !g.get_context_menu_request_id().as_str().is_empty();
        existing_discover_menu_rows(g)
            .into_iter()
            .map(|id| match id {
                1 if requested => menu_row(1, "✎", SYMBOLS, "Edit Request"),
                1 => menu_row(1, "+", "", "Request"),
                2 => menu_row(2, "✕", SYMBOLS, "Cancel Request"),
                3 => menu_row(3, "✓", "Adwaita Sans", "Approve"),
                4 => menu_row(4, "✕", SYMBOLS, "Decline"),
                6 => menu_row(6, star(on), SYMBOLS, watch_label(on)),
                7 if blocklisted => menu_row(7, "✕", SYMBOLS, "Remove from Blocklist"),
                7 => menu_row(7, "⛔", SYMBOLS, "Add to Blocklist"),
                5 => menu_row(5, INFO, SYMBOLS, "View Request"),
                _ => menu_row(0, INFO, SYMBOLS, "View Details"),
            })
            .collect()
    } else {
        let played = g.get_context_menu_has_played();
        let fav = g.get_context_menu_is_favorite();
        let on = g.get_context_menu_on_watchlist();
        let theirs = is_music_assistants(g);
        let song = g.get_context_menu_item_type() == "Audio";
        let songs = is_song_list(&g.get_context_menu_item_type());
        let add = g.get_context_menu_library() == 1;
        existing_jellyfin_menu_rows(g)
            .into_iter()
            .map(|id| match id {
                0 => menu_row(0, "⏵", SYMBOLS, "Resume"),
                1 if theirs || songs => menu_row(1, "▶", SYMBOLS, "Play"),
                6 if theirs && song => menu_row(6, INFO, SYMBOLS, "View Album"),
                1 => menu_row(1, "▶", SYMBOLS, "Play from Start"),
                2 => menu_row(2, "⏭", SYMBOLS, "Play Next"),
                3 => menu_row(3, "+", "", "Add to Queue"),
                4 if played => menu_row(4, "✓", "Adwaita Sans", "Mark as Unplayed"),
                4 => menu_row(4, "○", SYMBOLS, "Mark as Played"),
                5 if fav => menu_row(5, "♥", "Adwaita Sans", "Remove from Favorites"),
                5 => menu_row(5, "♡", SYMBOLS, "Add to Favorites"),
                7 => menu_row(7, "≡", "Noto Sans Math", "Add to Playlist"),
                9 => menu_row(9, "✕", SYMBOLS, "Remove from Playlist"),
                8 => menu_row(8, star(on), SYMBOLS, watch_label(on)),
                10 => menu_row(10, "♫", "Adwaita Sans", "Play Similar Songs"),
                12 => menu_row(12, "⇌", "Noto Sans Math", "Shuffle"),
                11 if add => menu_row(11, "+", "", "Add to Library"),
                11 => menu_row(11, "✕", SYMBOLS, "Remove from Library"),
                _ => menu_row(6, INFO, SYMBOLS, "View Details"),
            })
            .collect()
    }
}

/// Run menu row `id` — Enter and a click both come here. Jellyfin rows close the menu after;
/// each Discover handler (discover's on_context_discover_*) closes it itself.
pub(crate) fn activate(g: &AppState, id: i32) {
    debug!("context menu: activate row {id}");
    g.set_context_menu_focused(id);
    let itype = g.get_context_menu_item_type();
    if itype.as_str().starts_with("Discover") {
        match id {
            0 => g.invoke_context_discover_view_details(),
            1 => {
                if g.get_context_menu_request_id().as_str().is_empty() {
                    g.invoke_context_discover_request();
                } else {
                    g.invoke_context_discover_edit_request();
                }
            }
            2 => g.invoke_context_discover_cancel_request(),
            3 => g.invoke_context_discover_approve_request(),
            4 => g.invoke_context_discover_decline_request(),
            5 => g.invoke_context_discover_view_request(),
            6 => g.invoke_context_discover_toggle_watchlist(),
            7 => g.invoke_context_discover_toggle_blocklist(),
            _ => {}
        }
        return;
    }
    let id_s = g.get_context_menu_item_id();
    match id {
        0 => g.invoke_item_play(id_s),
        1 => g.invoke_context_play_from_start(id_s),
        2 => g.invoke_queue_play_next_item(),
        3 => g.invoke_queue_add_item(),
        4 => g.invoke_context_mark_played(id_s, g.get_context_menu_has_played()),
        5 => g.invoke_context_toggle_fav(id_s, g.get_context_menu_is_favorite()),
        // The item's page by its type (open_item.rs): a season, a collection… each its own.
        6 => g.invoke_open_detail(id_s, itype),
        7 => g.invoke_open_playlist_picker(),
        8 => g.invoke_context_jf_toggle_watchlist(),
        9 => g.invoke_playlist_remove_entry(g.get_context_menu_playlist_index()),
        10 => g.invoke_context_play_similar(id_s),
        11 => g.invoke_context_library(id_s),
        12 => g.invoke_context_play_shuffled(id_s),
        _ => {}
    }
    g.set_show_context_menu(false);
}

pub(crate) fn handle_key(action: &crate::keys::Action, g: &AppState) -> bool {
    use crate::keys::Action;
    let step = |delta: i32| {
        let ids: Vec<i32> = menu_rows(g).iter().map(|r| r.id).collect();
        let pos = ids
            .iter()
            .position(|&r| r == g.get_context_menu_focused())
            .unwrap_or(0) as i32;
        let n = ids.len() as i32;
        g.set_context_menu_focused(ids[((pos + delta) % n + n) as usize % n as usize]);
    };
    match action {
        Action::Back | Action::OpenContextMenu => g.set_show_context_menu(false),
        Action::Up => step(-1),
        Action::Down => step(1),
        Action::Confirm => activate(g, g.get_context_menu_focused()),
        _ => {} // swallow all other keys while the menu is open
    }
    true
}

// ── Add-to-playlist picker ────────────────────────────────────────────────────

fn is_music_type(t: &str) -> bool {
    matches!(t, "Audio" | "MusicAlbum")
}

// Flatten a music container (MusicAlbum / MusicArtist / Playlist) into playable
// Audio QueueItems in play order. Errors on the container-level fetch bubble up;
// a single failing album inside an artist is warned and skipped.
async fn music_container_tracks(
    client: &JellyfinClient,
    id: &str,
    item_type: &str,
) -> anyhow::Result<Vec<QueueItem>> {
    if item_type == "Playlist" {
        return Ok(client
            .get_playlist_items(id)
            .await?
            .into_iter()
            .filter(|t| t.item_type == "Audio")
            .map(|t| QueueItem {
                id: t.id.clone(),
                item_type: "Audio".into(),
                series_id: None,
                title: t.name.clone(),
                audio_meta: Some((
                    t.album_artist.clone().unwrap_or_default(),
                    t.album_id.clone().unwrap_or_default(),
                )),
            })
            .collect());
    }
    let album_ids: Vec<String> = if item_type == "MusicArtist" {
        client
            .get_artist_albums(id)
            .await?
            .into_iter()
            .map(|a| a.id)
            .collect()
    } else {
        vec![id.to_string()]
    };
    let mut items = Vec::new();
    for album_id in &album_ids {
        match client.get_album_tracks(album_id).await {
            Ok(tracks) => {
                for t in tracks {
                    items.push(QueueItem {
                        id: t.id.clone(),
                        item_type: "Audio".into(),
                        series_id: None,
                        title: t.display_name(),
                        audio_meta: Some((
                            t.album_artist.clone().unwrap_or_default(),
                            album_id.clone(),
                        )),
                    });
                }
            }
            Err(e) => warn!("container tracks({album_id}): {e:#}"),
        }
    }
    Ok(items)
}

// Target items for playlist add: a track is itself; an album is its tracks.
async fn resolve_music_ids(
    client: &JellyfinClient,
    id: String,
    item_type: &str,
) -> anyhow::Result<Vec<String>> {
    if item_type == "MusicAlbum" {
        Ok(client
            .get_album_tracks(&id)
            .await?
            .into_iter()
            .map(|t| t.id)
            .collect())
    } else {
        Ok(vec![id])
    }
}

fn playlist_items_model(playlists: &[fjord_api::models::MediaItem]) -> ModelRc<CardItem> {
    let items: Vec<CardItem> = playlists
        .iter()
        .map(|p| CardItem {
            id: p.id.as_str().into(),
            item_type: "Playlist".into(),
            title: p.name.as_str().into(),
            subtitle: p.card_subtitle().as_str().into(),
            ..Default::default()
        })
        .collect();
    ModelRc::new(VecModel::from(items))
}

// Background refresh of the playlist list after create/add (ChildCount changed,
// new playlist appeared): updates FjordState + disk cache + all-playlists model
// + the open library grid + the picker list if it is still open.
fn refresh_playlists(
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
    mutated_id: Option<String>,
) {
    let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
        return;
    };
    let user_id = client.user_id.clone();
    let rt_task = rt.clone();
    rt.spawn(async move {
        match client.get_all_playlists().await {
            Ok(playlists) => {
                {
                    let mut s = state.lock().unwrap();
                    s.all_playlists = playlists.clone();
                    s.playlists_fetched = true;
                }
                crate::home::save_playlists_cache(&user_id, &playlists);
                // Posters for the Music dashboard's Playlists row, so a just-
                // created playlist shows up there with its art right away
                // (disk-cache hits for the ones already shown).
                let posters = crate::poster::fetch_posters_for_delta(&client, &playlists).await;
                let state2 = Arc::clone(&state);
                let ww2 = ww.clone();
                let rt2 = rt_task.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(w) = ww.upgrade() else { return };
                    let g = AppState::get(&w);
                    g.set_all_playlists(crate::items_to_model(
                        &playlists,
                        &std::collections::HashSet::new(),
                    ));
                    // Music dashboard "Playlists" row (HomeData.playlists — the same
                    // get_all_playlists list). Without this it only caught up via
                    // the WS LibraryChanged → delta refresh, which Jellyfin sends
                    // ~30 s after a playlist is created (seen live on the HTPC).
                    let row = crate::home::refresh_row_preserving_posters(
                        &g.get_music_playlists(),
                        &playlists,
                    );
                    for i in 0..row.row_count() {
                        let Some(mut card) = row.row_data(i) else {
                            continue;
                        };
                        if card.has_poster {
                            continue;
                        }
                        if let Some(buf) = posters.get(card.id.as_str()) {
                            card.poster = slint::Image::from_rgba8(buf.clone());
                            card.has_poster = true;
                            row.set_row_data(i, card);
                        }
                    }
                    g.set_music_playlists(row);
                    if g.get_show_playlist_picker() {
                        g.set_playlist_picker_items(playlist_items_model(&playlists));
                    }
                    if g.get_show_library()
                        && g.get_active_nav() == 4
                        && g.get_library_music_view() == 2
                    {
                        crate::browse::refresh_library_display(&w);
                    }
                    // The open playlist detail screen isn't covered by any model
                    // above — reopen it so its tracklist reflects the change (CR11-7).
                    if let Some(id) = mutated_id
                        && g.get_show_album()
                        && g.get_album_is_playlist()
                        && g.get_album_id() == id.as_str()
                    {
                        let title = g.get_album_title().to_string();
                        // Invalidate container_tracks_cache first — without this the
                        // "reopen" below just re-serves the pre-mutation cached
                        // tracklist (open_music_screen skips its network fetch on a
                        // cache hit), silently defeating the whole point of this
                        // reopen: the track the user just added stays invisible on
                        // the exact screen they're looking at.
                        state2.lock().unwrap().container_tracks_cache.remove(&id);
                        crate::album::open_playlist_screen(id, title, state2, ww2, rt2);
                    }
                });
            }
            Err(e) => warn!("refresh_playlists: {e:#}"),
        }
    });
}

pub(crate) fn wire_playlist_picker(
    window: &MainWindow,
    state: Arc<Mutex<FjordState>>,
    rt_handle: tokio::runtime::Handle,
) {
    // ── open: populate from FjordState, refresh in background ────────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_open_playlist_picker(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            if is_music_assistants(&g) {
                g.set_playlist_picker_items(ModelRc::default());
                g.set_playlist_picker_cursor(0);
                g.set_playlist_picker_naming(false);
                g.set_playlist_picker_name("".into());
                g.set_show_playlist_picker(true);
                ma_library::edit::open_picker(&ma_library::Ctx::new(&state, &ww, &rt));
                return;
            }
            let playlists = state.lock().unwrap().all_playlists.clone();
            g.set_playlist_picker_items(playlist_items_model(&playlists));
            g.set_playlist_picker_cursor(if playlists.is_empty() { 0 } else { 1 });
            g.set_playlist_picker_naming(false);
            g.set_playlist_picker_name("".into());
            g.set_show_playlist_picker(true);
            // The list may be stale (grid never opened this session) — refresh.
            refresh_playlists(Arc::clone(&state), ww.clone(), rt.clone(), None);
        });
    }

    // ── naming: insert/backspace at the caret (text_field::PLAYLIST_NAME), shared by the
    // on-screen keyboard and handle_playlist_picker's physical typing (keys.rs).
    {
        let ww = window.as_weak();
        AppState::get(window).on_playlist_picker_name_append(move |c| {
            let Some(w) = ww.upgrade() else { return };
            crate::text_field::PLAYLIST_NAME.insert(&AppState::get(&w), &c);
        });
    }
    {
        let ww = window.as_weak();
        AppState::get(window).on_playlist_picker_name_backspace(move || {
            let Some(w) = ww.upgrade() else { return };
            crate::text_field::PLAYLIST_NAME.backspace(&AppState::get(&w));
        });
    }

    // ── select: add the context-menu item to an existing playlist ────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_playlist_picker_select(move |idx| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let Some(pl) = g.get_playlist_picker_items().row_data(idx as usize) else {
                return;
            };
            let pl_id = pl.id.to_string();
            let pl_name = pl.title.to_string();
            let target = g.get_context_menu_item_id().to_string();
            let item_type = g.get_context_menu_item_type().to_string();
            g.set_show_playlist_picker(false);
            if let Some(address) = ma_library::uri(&target) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::edit::add_to(&ctx, &pl_id, pl_name, address);
                return;
            }
            let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
                return;
            };
            let state2 = Arc::clone(&state);
            let ww2 = ww.clone();
            let rt2 = rt.clone();
            rt.spawn(async move {
                let ids = match resolve_music_ids(&client, target, &item_type).await {
                    Ok(v) if !v.is_empty() => v,
                    Ok(_) => {
                        crate::show_toast(ww2, "Nothing to add".to_string());
                        return;
                    }
                    Err(e) => {
                        warn!("playlist add resolve: {e:#}");
                        crate::show_toast(
                            ww2,
                            "Couldn't add to playlist — check your server connection".to_string(),
                        );
                        return;
                    }
                };
                match client.add_to_playlist(&pl_id, &ids).await {
                    Ok(()) => {
                        crate::show_toast(ww2.clone(), format!("Added to {pl_name}"));
                        refresh_playlists(state2, ww2, rt2, Some(pl_id));
                    }
                    Err(e) => {
                        warn!("add_to_playlist: {e:#}");
                        crate::show_toast(
                            ww2,
                            "Couldn't add to playlist — check your server connection".to_string(),
                        );
                    }
                }
            });
        });
    }

    // ── create: new playlist named playlist-picker-name with the item ────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        let rt = rt_handle.clone();
        AppState::get(window).on_playlist_picker_create(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let name = g.get_playlist_picker_name().trim().to_string();
            if name.is_empty() {
                crate::show_toast(ww.clone(), "Enter a playlist name".to_string());
                return;
            }
            let target = g.get_context_menu_item_id().to_string();
            let item_type = g.get_context_menu_item_type().to_string();
            g.set_show_playlist_picker(false);
            if let Some(address) = ma_library::uri(&target) {
                let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                ma_library::edit::create_with(&ctx, name, address);
                return;
            }
            let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
                return;
            };
            let state2 = Arc::clone(&state);
            let ww2 = ww.clone();
            let rt2 = rt.clone();
            rt.spawn(async move {
                let ids = match resolve_music_ids(&client, target, &item_type).await {
                    Ok(v) if !v.is_empty() => v,
                    Ok(_) => {
                        crate::show_toast(ww2, "Nothing to add".to_string());
                        return;
                    }
                    Err(e) => {
                        warn!("playlist create resolve: {e:#}");
                        crate::show_toast(
                            ww2,
                            "Couldn't create playlist — check your server connection".to_string(),
                        );
                        return;
                    }
                };
                match client.create_playlist(&name, &ids).await {
                    Ok(_) => {
                        crate::show_toast(ww2.clone(), format!("Created playlist {name}"));
                        refresh_playlists(state2, ww2, rt2, None);
                    }
                    Err(e) => {
                        warn!("create_playlist: {e:#}");
                        crate::show_toast(
                            ww2,
                            "Couldn't create playlist — check your server connection".to_string(),
                        );
                    }
                }
            });
        });
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// Add to Queue / Play Next on an album: its songs in order, before or after what's queued —
    /// and none of them when the profile was switched while they were fetched.
    #[test]
    fn fetched_songs_join_only_their_own_profiles_queue() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let client = |user: &str| {
            let url = "http://jellyfin.invalid".parse().unwrap();
            let c = fjord_api::JellyfinClient::new(url, user.into(), "t".into(), "d".into());
            Arc::new(c.unwrap())
        };
        let songs = |ids: &[&str]| -> Vec<QueueItem> {
            ids.iter()
                .map(|id| QueueItem {
                    id: id.to_string(),
                    item_type: "Audio".into(),
                    series_id: None,
                    title: id.to_string(),
                    audio_meta: None,
                })
                .collect()
        };
        let (old, new) = (client("a"), client("b"));
        let state = Mutex::new(FjordState::new());
        state.lock().unwrap().client = Some(Arc::clone(&new));
        let video = Mutex::new(VideoState::default());
        let queue = || -> Vec<String> {
            let vs = video.lock().unwrap();
            vs.queue.iter().map(|i| i.id.clone()).collect()
        };
        enqueue_fetched(&g, &state, &new, &video, songs(&["1", "2"]), false);
        enqueue_fetched(&g, &state, &new, &video, songs(&["3", "4"]), true);
        assert_eq!(queue(), ["3", "4", "1", "2"]);
        for play_next in [false, true] {
            enqueue_fetched(&g, &state, &old, &video, songs(&["late"]), play_next);
        }
        assert_eq!(queue(), ["3", "4", "1", "2"]);
    }
}

#[cfg(test)]
mod menu_tests {
    use super::*;

    /// Something of Music Assistant's: only what that server can do.
    #[test]
    fn music_assistants_things_have_their_own_rows() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let labels = |id: &str, kind: &str, in_playlist: bool| -> Vec<String> {
            g.set_context_menu_item_id(id.into());
            g.set_context_menu_item_type(kind.into());
            g.set_context_menu_playlist_index(if in_playlist { 0 } else { -1 });
            let rows = menu_rows(&g);
            rows.iter().map(|r| r.label.to_string()).collect()
        };
        let start = [
            "Play",
            "Play Next",
            "Add to Queue",
            "Play Similar Songs",
            "Add to Favorites",
        ];
        let with = |more: &[&str]| -> Vec<String> {
            let all = start.iter().chain(more);
            all.map(|s| s.to_string()).collect()
        };
        let shuffled = |more: &[&str]| -> Vec<String> {
            let mut all = with(more);
            all.insert(1, "Shuffle".into());
            all
        };
        assert_eq!(
            labels("ma:library://track/1", "Audio", false),
            with(&["Add to Playlist", "View Album"])
        );
        assert_eq!(
            labels("ma:library://track/1", "Audio", true),
            with(&["Add to Playlist", "Remove from Playlist", "View Album"])
        );
        assert_eq!(
            labels("ma:library://album/1", "MusicAlbum", false),
            shuffled(&["Add to Playlist", "View Details"])
        );
        for (state, row) in [(1, "Add to Library"), (2, "Remove from Library")] {
            g.set_context_menu_library(state);
            assert_eq!(
                labels("ma:x://album/1", "MusicAlbum", false),
                shuffled(&["Add to Playlist", row, "View Details"])
            );
        }
        g.set_context_menu_library(0);
        for kind in ["MusicArtist", "Playlist"] {
            assert!(!labels("ma:library://x/1", kind, false).contains(&"Mark as Played".into()));
        }
        assert_eq!(
            labels("ma:library://radio/1", "Radio", false),
            ["Play", "Add to Favorites"]
        );
        // A Jellyfin album keeps its own.
        let theirs = labels("0123", "MusicAlbum", false);
        assert!(theirs.contains(&"Mark as Played".into()), "{theirs:?}");
    }

    #[test]
    fn a_list_of_songs_can_be_shuffled() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        for id in ["0123", "ma:library://x/1"] {
            g.set_context_menu_item_id(id.into());
            for (kind, shuffle) in [
                ("MusicAlbum", true),
                ("MusicArtist", true),
                ("Playlist", true),
                ("Audio", false),
                ("Radio", false),
            ] {
                g.set_context_menu_item_type(kind.into());
                let rows = menu_rows(&g);
                assert_eq!(rows[0].id, 1, "{kind}");
                let second = rows[1].label.as_str();
                assert_eq!(second == "Shuffle", shuffle, "{id} {kind}: {second}");
            }
        }
    }
}
