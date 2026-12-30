// ── fjord-app · album.rs ──────────────────────────────────────────────────────
//   place_tracks          each row's row_y_px and its disc_header ("" or "Disc N" on a disc's first
//                         track): album.slint's scroll math reads them by index
//   media_items_to_tracks  MediaItem → TrackItem, placed (also the artist page's Tracks; quality = the
//                         song's format/quality, AudioQuality::short)
//   open_album_screen     → open_music_screen(is_playlist=false)
//   open_playlist_screen  → open_music_screen(is_playlist=true): AlbumScreen reused —
//                         get_playlist_items, position numbering, entry-id per row, artist line
//                         "Playlist", non-audio entries filtered out
//   open_music_screen     reset the album props, bump album-open-gen, check container_tracks_cache
//                         (the title comes from the fetched detail's Name — callers may only know the id)
//                         + item_detail_cache (loading overlay only on a miss); tracks + cover in
//                         parallel; generation-, session- and page_open-guarded (a cancelled open
//                         neither shows nor reports an error) commit shows the page (and sets
//                         album-loaded — the empty-playlist line); a cache hit revalidates
//   handle_key            header (← Back / ▶ + ♥ / bio: keys::header_keys, shared with the artist
//                         page) / track list; Up from track 0 → keys::list_up_to_header; C →
//                         context menu; Delete → playlist-remove-entry (playlists); Enter →
//                         play-album-track; Down at the last track → false
//   play_tracks           Enter on a track: the whole list becomes the playlist from that track (album/
//                         playlist page, the artist page's Tracks)
//   Music Assistant's albums and playlists ("ma:" ids) are filled in by ma_library::pages; the
//   callbacks below hand them to ma_library.
//   wire_album            callbacks moved from main() (0.5.0 step 3): album / playlist screen (the
//                         page is opened through open_item.rs's router — no open-album callback)
//   wire_album_play_all   callbacks moved from main() (0.5.0 step 3): Play all on the album screen
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::{Arc, Mutex};

use slint::{Global, Model, ModelRc, VecModel};
use tracing::warn;

use crate::config::FjordState;
use crate::keys::StackScreen;
use crate::page_open;
use crate::playback::fmt_secs;
use crate::poster::{decode_poster_buffer, fetch_poster_cached};
use crate::{AppState, MainWindow};

// ── TrackItem helper ──────────────────────────────────────────────────────────

// Must match album.slint's own `track-h`/`sep-h` literals exactly — no shared
// source of truth between the two files (same dual-side-constant caveat this
// codebase already has for e.g. keys.rs's PIN_VALS vs. VirtualKeyboard's own
// key layout). `SEP_H_PX` matches `SectionHeader`'s own fixed 28px height
// (widgets.slint), which the disc-separator label reuses directly.
const TRACK_ROW_H_PX: f32 = 48.0;
const DISC_SEP_H_PX: f32 = 28.0;

/// Each row's place in the list, and the "Disc N" label above the first song of a disc. `discs`: the
/// rows' discs, in the songs' order; empty = a list without discs. An album with one disc gets no
/// label. Computed here so album.slint's kb-track-y reads one indexed value instead of summing
/// separators per keystroke.
pub(crate) fn place_tracks(rows: &mut [crate::TrackItem], discs: &[u32]) {
    let labelled = discs.iter().any(|d| *d != discs[0]);
    let mut y = 0.0f32;
    let mut last = None;
    for (i, row) in rows.iter_mut().enumerate() {
        let disc = discs.get(i).copied().filter(|_| labelled);
        row.disc_header = match disc {
            Some(d) if last != disc => {
                y += DISC_SEP_H_PX;
                format!("Disc {d}").into()
            }
            _ => "".into(),
        };
        last = disc;
        row.row_y_px = y;
        y += TRACK_ROW_H_PX;
    }
}

/// MediaItem → TrackItem, placed (`place_tracks`; get_album_tracks is already in disc/track order).
pub(crate) fn media_items_to_tracks(
    items: &[fjord_api::models::MediaItem],
    is_playlist: bool,
) -> Vec<crate::TrackItem> {
    let mut rows: Vec<crate::TrackItem> = items
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let duration_secs = m
                .run_time_ticks
                .map(|t| (t / 10_000_000) as f64)
                .unwrap_or(0.0);
            crate::TrackItem {
                id: m.id.as_str().into(),
                title: m.name.as_str().into(),
                artist: m.album_artist.as_deref().unwrap_or("").into(),
                duration: if duration_secs > 0.0 {
                    fmt_secs(duration_secs)
                } else {
                    "".into()
                },
                // Playlists show position, not the track's album-side number.
                track_number: if is_playlist {
                    (i + 1) as i32
                } else {
                    m.index_number.unwrap_or(0) as i32
                },
                has_played: m.user_data.played,
                is_favorite: m.user_data.is_favorite,
                resume_pct: m.resume_pct(),
                entry_id: m.playlist_item_id.as_deref().unwrap_or("").into(),
                album_id: m.album_id.as_deref().unwrap_or("").into(),
                quality: m
                    .audio_quality()
                    .map(|q| q.short())
                    .unwrap_or_default()
                    .into(),
                ..Default::default()
            }
        })
        .collect();
    // Playlists have no disc concept: ParentIndexNumber (if present at all) is the song's place on
    // its own album.
    let discs: Vec<u32> = if is_playlist {
        Vec::new()
    } else {
        items
            .iter()
            .map(|m| m.parent_index_number.unwrap_or(1))
            .collect()
    };
    place_tracks(&mut rows, &discs);
    rows
}

// ── open_album_screen ─────────────────────────────────────────────────────────

pub(crate) fn open_album_screen(
    id: String,
    title: String,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
) {
    open_music_screen(id, title, state, ww, rt, false);
}

// Playlist detail reuses the AlbumScreen (single source of truth): position
// numbering, per-row ✕ remove + Delete key, "Playlist" artist line.
pub(crate) fn open_playlist_screen(
    id: String,
    title: String,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
) {
    open_music_screen(id, title, state, ww, rt, true);
}

fn open_music_screen(
    id: String,
    title: String,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
    is_playlist: bool,
) {
    // Screen-open cache (Part 2): skip the loading spinner when both the track
    // list and detail are cached — the remaining work (cover-art fetch) is
    // disk-cached and fast enough to feel instant.
    let (client, cached_tracks, cached_detail) = {
        let s = state.lock().unwrap();
        let Some(c) = s.client.as_ref().map(Arc::clone) else {
            return;
        };
        (
            c,
            s.container_tracks_cache.get(&id),
            s.item_detail_cache.get(&id),
        )
    };
    let is_cache_hit = cached_tracks.is_some() && cached_detail.is_some();
    tracing::debug!("open_music_screen({id}): cache_hit={is_cache_hit}");

    let (generation, ticket) = if let Some(w) = ww.upgrade() {
        let g = AppState::get(&w);
        let ticket = page_open::begin(&g, StackScreen::Album, !is_cache_hit);
        g.set_album_id(id.as_str().into());
        g.set_album_title(title.as_str().into());
        g.set_album_is_playlist(is_playlist);
        g.set_album_artist("".into());
        g.set_album_meta("".into());
        g.set_album_overview("".into());
        g.set_album_has_poster(false);
        g.set_album_is_favorite(false);
        g.set_album_has_played(false);
        g.set_album_btn_focused(-1);
        g.set_album_overview_expanded(false);
        g.set_album_tracks(ModelRc::new(VecModel::default()));
        g.set_album_loaded(false);
        g.set_album_focused_track(0);
        g.set_album_back_focused(false);
        let next = g.get_album_open_gen() + 1;
        g.set_album_open_gen(next);
        (next, ticket)
    } else {
        (-1, 0)
    };

    let id2 = id.clone();
    let ww2 = ww.clone();
    let id_revalidate = id.clone();
    let state_revalidate = Arc::clone(&state);
    let ww_revalidate = ww.clone();
    let rt_revalidate = rt.clone();
    let state_task = state;
    rt.spawn(async move {
        let tracks_fut = async {
            if let Some(v) = cached_tracks {
                return Ok(v);
            }
            if is_playlist {
                client.get_playlist_items(&id2).await
            } else {
                client.get_album_tracks(&id2).await
            }
        };
        let detail_fut = async {
            if let Some(d) = cached_detail {
                return Ok(d);
            }
            client.get_item_detail(&id2).await
        };
        let (tracks_res, poster_bytes, detail_res) =
            tokio::join!(tracks_fut, fetch_poster_cached(&client, &id2), detail_fut,);
        if let Ok(d) = &detail_res {
            state_task
                .lock()
                .unwrap()
                .item_detail_cache
                .insert(id2.clone(), d.clone());
        }

        // Deleted album: the ParentId track query returns an empty 200 — the
        // ghost is only visible on the detail fetch's 404 (S4).
        if let Err(e) = &detail_res
            && crate::is_not_found(e)
        {
            let ww_err = ww2.clone();
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(w) = ww_err.upgrade() {
                    let g = AppState::get(&w);
                    if g.get_album_open_gen() == generation {
                        page_open::failed(&g, StackScreen::Album, ticket);
                    }
                }
            });
            crate::purge_deleted_item(&state_task, &ww2, &id2);
            return;
        }

        let tracks = match tracks_res {
            Ok(v) => v,
            Err(e) => {
                warn!("open_music_screen tracks fetch({}): {:#}", id2, e);
                let ww_err = ww2.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww_err.upgrade() {
                        let g = AppState::get(&w);
                        if g.get_album_open_gen() == generation
                            && page_open::failed(&g, StackScreen::Album, ticket)
                        {
                            let what = if is_playlist { "playlist" } else { "album" };
                            crate::show_toast(
                                ww_err,
                                format!("Couldn't load {what} — check your server connection"),
                            );
                        }
                    }
                });
                return;
            }
        };
        state_task
            .lock()
            .unwrap()
            .container_tracks_cache
            .insert(id2.clone(), tracks.clone());

        // Playlists can contain non-audio entries on mixed servers — drop them.
        let tracks: Vec<_> = if is_playlist {
            tracks
                .into_iter()
                .filter(|t| t.item_type == "Audio")
                .collect()
        } else {
            tracks
        };
        let track_items = media_items_to_tracks(&tracks, is_playlist);

        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ww2.upgrade() else { return };
            let g = AppState::get(&w);
            if g.get_album_open_gen() != generation || !page_open::wanted(ticket) {
                return;
            }
            // Session guard: the generation counter doesn't catch a sign-out/switch after this
            // screen was left (see collection.rs's open_collection_screen).
            if !crate::session_current(&state_task, &client) {
                return;
            }

            if let Ok(d) = &detail_res {
                // The server's name: a caller that only knew the id (e.g. View Details on a
                // dashboard card before the library list was loaded) passed the id as title.
                if !d.name.is_empty() {
                    g.set_album_title(d.name.as_str().into());
                }
                // Metadata line: year · N tracks · duration (playlists have no year)
                let year = if is_playlist {
                    String::new()
                } else {
                    d.production_year.map(|y| y.to_string()).unwrap_or_default()
                };
                let n_tracks = track_items.len();
                let total_secs: f64 = tracks
                    .iter()
                    .filter_map(|t| t.run_time_ticks)
                    .map(|t| (t / 10_000_000) as f64)
                    .sum();
                let meta = if year.is_empty() {
                    format!(
                        "{} · {}",
                        crate::plural(n_tracks as u64, "track", "tracks"),
                        fmt_secs(total_secs)
                    )
                } else {
                    format!(
                        "{} · {} · {}",
                        year,
                        crate::plural(n_tracks as u64, "track", "tracks"),
                        fmt_secs(total_secs)
                    )
                };
                g.set_album_meta(meta.as_str().into());
                g.set_album_artist(if is_playlist {
                    "Playlist".into()
                } else {
                    d.album_artist.as_deref().unwrap_or("").into()
                });
                g.set_album_overview(
                    crate::strip_html_to_text(d.overview.clone().unwrap_or_default().trim()).into(),
                );
                g.set_album_is_favorite(d.user_data.is_favorite);
                g.set_album_has_played(d.user_data.played);
            }

            if let Some(bytes) = poster_bytes
                && let Some(spb) = decode_poster_buffer(&bytes)
            {
                g.set_album_poster(slint::Image::from_rgba8(spb));
                g.set_album_has_poster(true);
            }

            g.set_album_tracks(ModelRc::new(VecModel::from(track_items)));
            g.set_album_loaded(true);
            g.set_album_focused_track(0);
            g.set_album_back_focused(false);
            g.set_app_content_loading(false);
            crate::keys::open_screen(&g, StackScreen::Album);
            w.invoke_grab_keyboard_focus();
        });
    });

    // Cache hit: the screen already showed from cache. Revalidate what's on screen — Jellyfin
    // only sends LibraryChanged to the most recently connected client of a shared session
    // (JELLYFIN.md).
    if is_cache_hit {
        spawn_album_revalidate(
            id_revalidate,
            generation,
            state_revalidate,
            ww_revalidate,
            rt_revalidate,
            is_playlist,
        );
    }
}

fn spawn_album_revalidate(
    id: String,
    generation: i32,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
    is_playlist: bool,
) {
    if !crate::should_revalidate(&state, &id) {
        return;
    }
    let Some(client) = state.lock().unwrap().client.as_ref().map(Arc::clone) else {
        return;
    };
    rt.spawn(async move {
        let tracks_res = if is_playlist {
            client.get_playlist_items(&id).await
        } else {
            client.get_album_tracks(&id).await
        };
        let detail_res = client.get_item_detail(&id).await;
        let (Ok(tracks), Ok(detail)) = (tracks_res, detail_res) else {
            return;
        };
        // Per-user data must not land in a new session's cache after a mid-fetch sign-out or
        // switch.
        if !crate::session_current(&state, &client) {
            return;
        }
        {
            let mut s = state.lock().unwrap();
            s.container_tracks_cache.insert(id.clone(), tracks.clone());
            s.item_detail_cache.insert(id.clone(), detail.clone());
        }
        let tracks: Vec<_> = if is_playlist {
            tracks
                .into_iter()
                .filter(|t| t.item_type == "Audio")
                .collect()
        } else {
            tracks
        };
        let track_items = media_items_to_tracks(&tracks, is_playlist);
        let year = if is_playlist {
            String::new()
        } else {
            detail
                .production_year
                .map(|y| y.to_string())
                .unwrap_or_default()
        };
        let n_tracks = track_items.len();
        let total_secs: f64 = tracks
            .iter()
            .filter_map(|t| t.run_time_ticks)
            .map(|t| (t / 10_000_000) as f64)
            .sum();
        let meta = if year.is_empty() {
            format!(
                "{} · {}",
                crate::plural(n_tracks as u64, "track", "tracks"),
                fmt_secs(total_secs)
            )
        } else {
            format!(
                "{} · {} · {}",
                year,
                crate::plural(n_tracks as u64, "track", "tracks"),
                fmt_secs(total_secs)
            )
        };
        let artist = if is_playlist {
            "Playlist".to_string()
        } else {
            detail.album_artist.clone().unwrap_or_default()
        };
        let overview =
            crate::strip_html_to_text(detail.overview.clone().unwrap_or_default().trim());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            if g.get_album_open_gen() != generation {
                return;
            }
            if !detail.name.is_empty() {
                g.set_album_title(detail.name.as_str().into());
            }
            g.set_album_meta(meta.as_str().into());
            g.set_album_artist(artist.as_str().into());
            g.set_album_overview(overview.as_str().into());
            g.set_album_is_favorite(detail.user_data.is_favorite);
            g.set_album_has_played(detail.user_data.played);
            g.set_album_tracks(ModelRc::new(VecModel::from(track_items)));
            g.set_album_loaded(true);
        });
    });
}

// ── handle_key ────────────────────────────────────────────────────────────────

pub(crate) fn handle_key(action: &crate::keys::Action, g: &AppState) -> bool {
    use crate::keys::Action;

    // ── Header: ← Back / ▶ Play All + ♥ / bio (shared with the artist page) ──────
    if let Some(handled) = crate::keys::header_keys(crate::keys::MusicPage::Album, action, g) {
        return handled;
    }

    // ── Track list ─────────────────────────────────────────────────────────────
    let f = g.get_album_focused_track();
    let len = g.get_album_tracks().row_count() as i32;

    match action {
        Action::Back => {
            g.set_show_album(false);
            true
        }
        Action::Up => {
            if f > 0 {
                g.set_album_focused_track(f - 1);
            } else {
                crate::keys::list_up_to_header(crate::keys::MusicPage::Album, g);
            }
            true
        }
        Action::Down => {
            if f + 1 < len {
                g.set_album_focused_track(f + 1);
                true
            } else {
                false // at last track — let focus_bar_on_down handle it
            }
        }
        Action::Left | Action::Right => true, // absorb
        Action::Confirm => {
            if f < len {
                let track = g.get_album_tracks().row_data(f as usize).unwrap();
                g.invoke_play_album_track(track.id);
            }
            true
        }
        Action::DeleteItem => {
            if g.get_album_is_playlist() && f < len {
                g.invoke_playlist_remove_entry(f);
            }
            true
        }
        Action::OpenContextMenu => {
            if f < len {
                let track = g.get_album_tracks().row_data(f as usize).unwrap();
                g.set_context_menu_title(track.title.clone());
                g.invoke_open_context_menu(
                    track.id.clone(),
                    track.has_played,
                    track.is_favorite,
                    track.resume_pct,
                    "Audio".into(),
                    "".into(),
                );
                // After the open (which clears it): offers "Remove from Playlist" — the remote has
                // no Delete key.
                if !track.entry_id.is_empty() {
                    g.set_context_menu_playlist_index(f);
                }
            }
            true
        }
        _ => false,
    }
}

// ── play_tracks ───────────────────────────────────────────────────────────────

/// Spotify-style: Enter on a track plays the WHOLE list from that track — the visible track list
/// becomes the playlist and the rest follows (gapless applies); the queue is kept. Rows with no
/// artist / album of their own take `fallback_artist` / `fallback_album_id` (the music bar's
/// artist line and art). The album/playlist page and the artist page's Tracks.
#[allow(clippy::too_many_arguments)]
pub(crate) fn play_tracks(
    g: &AppState,
    tracks: ModelRc<crate::TrackItem>,
    track_id: &str,
    fallback_artist: String,
    fallback_album_id: String,
    state: &Arc<Mutex<FjordState>>,
    video: &Arc<Mutex<crate::playback::VideoState>>,
    ww: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let count = tracks.row_count();
    if count == 0 {
        return;
    }
    let s = state.lock().unwrap();
    let Some(client) = s.client.as_ref().map(Arc::clone) else {
        return;
    };
    let mut config = s.player_config();
    drop(s);
    config.start_position_secs = None;
    let meta = |t: &crate::TrackItem| {
        let artist = if t.artist.is_empty() {
            fallback_artist.clone()
        } else {
            t.artist.to_string()
        };
        let album = if t.album_id.is_empty() {
            fallback_album_id.clone()
        } else {
            t.album_id.to_string()
        };
        (artist, album)
    };
    let mut start_idx = 0usize;
    {
        let mut vs = video.lock().unwrap();
        // Rebuild the playlist but keep vs.queue (Phase 56).
        vs.playlist.clear();
        vs.shuffle_order.clear();
        for i in 0..count {
            if let Some(t) = tracks.row_data(i) {
                if t.id.as_str() == track_id {
                    start_idx = i;
                }
                vs.playlist.push(crate::playback::QueueItem {
                    id: t.id.to_string(),
                    item_type: "Audio".into(),
                    series_id: None,
                    title: t.title.to_string(),
                    audio_meta: Some(meta(&t)),
                });
            }
        }
        vs.playlist_index = start_idx;
        crate::playback::rebuild_shuffle_order(&mut vs);
        crate::push_queue_display(&vs, g);
    }
    if let Some(t) = tracks.row_data(start_idx) {
        let url = client.direct_play_url(track_id);
        crate::playback::start_playback(
            url,
            track_id.to_string(),
            "Audio",
            t.title.to_string(),
            config,
            client,
            None,
            Some(meta(&t)),
            video,
            ww,
            rt,
            state,
            None,
        );
    }
}

// ── wire_album (moved from main(), 0.5.0 step 3) ─────────────────────────
/// Wires album / playlist screen (opened through open_item.rs): close_album, play_album_track, playlist_remove_entry,
/// toggle_album_fav, toggle_album_played.
pub(crate) fn wire_album(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    video: &std::sync::Arc<std::sync::Mutex<crate::playback::VideoState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    let video = std::sync::Arc::clone(video);
    // ── album screen ──────────────────────────────────────────────────────────
    {
        let ww_ca = window.as_weak();
        AppState::get(&window).on_close_album(move || {
            if let Some(w) = ww_ca.upgrade() {
                AppState::get(&w).set_show_album(false);
            }
        });
    }
    {
        let state_pt = Arc::clone(&state);
        let video_pt = Arc::clone(&video);
        let ww = window.as_weak();
        let rt_handle = rt.handle().clone();
        AppState::get(&window).on_play_album_track(move |track_id| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            if let Some(list) = ma_library::uri(&g.get_album_id()) {
                let ctx = ma_library::Ctx::new(&state_pt, &ww, &rt_handle);
                ma_library::play::list(&ctx, list, ma_library::uri(&track_id));
                return;
            }
            play_tracks(
                &g,
                g.get_album_tracks(),
                &track_id,
                g.get_album_artist().to_string(),
                g.get_album_id().to_string(),
                &state_pt,
                &video_pt,
                &ww,
                &rt_handle,
            );
        });
    }
    {
        let state_pr = Arc::clone(&state);
        let ww_pr = window.as_weak();
        let rt_pr = rt.handle().clone();
        AppState::get(&window).on_playlist_remove_entry(move |idx| {
            let Some(w) = ww_pr.upgrade() else { return };
            let g = AppState::get(&w);
            if !g.get_album_is_playlist() {
                return;
            }
            if ma_library::uri(&g.get_album_id()).is_some() {
                let ctx = ma_library::Ctx::new(&state_pr, &ww_pr, &rt_pr);
                ma_library::edit::remove_entry(&ctx, &g, idx as usize);
                return;
            }
            let Some(t) = g.get_album_tracks().row_data(idx as usize) else {
                return;
            };
            let entry_id = t.entry_id.to_string();
            if entry_id.is_empty() {
                return;
            }
            let playlist_id = g.get_album_id().to_string();
            let s = state_pr.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            drop(s);
            let ww2 = ww_pr.clone();
            let state_pr2 = Arc::clone(&state_pr);
            rt_pr.spawn(async move {
                let eid = entry_id.clone();
                if let Err(e) = client.remove_from_playlist(&playlist_id, &[eid]).await {
                    warn!("remove_from_playlist: {e:#}");
                    crate::show_toast(ww2, "Couldn't remove from playlist".to_string());
                    return;
                }
                // Invalidate this playlist's cached track list, or reopening it shows the removed
                // track again.
                state_pr2
                    .lock()
                    .unwrap()
                    .container_tracks_cache
                    .remove(&playlist_id);
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(w) = ww2.upgrade() else { return };
                    let g = AppState::get(&w);
                    // Only mutate if the same playlist is still open.
                    if !g.get_album_is_playlist() || g.get_album_id().as_str() != playlist_id {
                        return;
                    }
                    let model = g.get_album_tracks();
                    let mut kept: Vec<crate::TrackItem> = (0..model.row_count())
                        .filter_map(|i| model.row_data(i))
                        .filter(|t| t.entry_id.as_str() != entry_id)
                        .collect();
                    for (i, t) in kept.iter_mut().enumerate() {
                        t.track_number = (i + 1) as i32;
                    }
                    let len = kept.len() as i32;
                    g.set_album_tracks(slint::ModelRc::new(slint::VecModel::from(kept)));
                    if g.get_album_focused_track() >= len && len > 0 {
                        g.set_album_focused_track(len - 1);
                    }
                });
            });
        });
    }
    {
        let state_tf = Arc::clone(&state);
        let ww_tf = window.as_weak();
        let rt_tf = rt.handle().clone();
        AppState::get(&window).on_toggle_album_fav(move || {
            let Some(w) = ww_tf.upgrade() else { return };
            let g = AppState::get(&w);
            let id = g.get_album_id().to_string();
            let new_fav = !g.get_album_is_favorite();
            g.set_album_is_favorite(new_fav);
            if let Some(address) = ma_library::uri(&id) {
                let ctx = ma_library::Ctx::new(&state_tf, &ww_tf, &rt_tf);
                ma_library::edit::favorite(&ctx, address, new_fav);
                return;
            }
            let s = state_tf.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let ww3 = ww_tf.clone();
            drop(s);
            let rth = rt_tf.clone();
            let state_rf = Arc::clone(&state_tf);
            rt_tf.spawn(async move {
                let result = if new_fav {
                    client.set_favorite(&id).await
                } else {
                    client.unset_favorite(&id).await
                };
                if let Err(e) = result {
                    warn!("toggle_album_fav: {e}");
                    crate::show_toast(
                        ww3,
                        format!("Couldn't update favorite — {}", crate::short_error(&e)),
                    );
                    return;
                }
                let ww4 = ww3.clone();
                let id2 = id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww4.upgrade() {
                        crate::context_menu::update_card_in_all_models(
                            &w,
                            &id2,
                            None,
                            Some(new_fav),
                        );
                    }
                });
                crate::home::refresh_favorites(client, ww3, rth, state_rf);
            });
        });
    }
    {
        let state_tp = Arc::clone(&state);
        let ww_tp = window.as_weak();
        let rt_tp = rt.handle().clone();
        AppState::get(&window).on_toggle_album_played(move || {
            let Some(w) = ww_tp.upgrade() else { return };
            let g = AppState::get(&w);
            let id = g.get_album_id().to_string();
            let new_played = !g.get_album_has_played();
            g.set_album_has_played(new_played);
            let s = state_tp.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let ww3 = ww_tp.clone();
            drop(s);
            rt_tp.spawn(async move {
                let result = if new_played {
                    client.mark_played(&id).await
                } else {
                    client.mark_unplayed(&id).await
                };
                if let Err(e) = result {
                    warn!("toggle_album_played: {e}");
                    crate::show_toast(
                        ww3,
                        format!("Couldn't update watched state — {}", crate::short_error(&e)),
                    );
                }
            });
        });
    }
}

// ── wire_album_play_all (moved from main(), 0.5.0 step 3) ────────────────
/// Wires Play all on the album screen: play_album_all.
pub(crate) fn wire_album_play_all(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    video: &std::sync::Arc<std::sync::Mutex<crate::playback::VideoState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    let video = std::sync::Arc::clone(video);
    {
        let state_pa = Arc::clone(&state);
        let video_pa = Arc::clone(&video);
        let ww_pa = window.as_weak();
        let rt_pa = rt.handle().clone();
        AppState::get(&window).on_play_album_all(move || {
            let Some(w) = ww_pa.upgrade() else { return };
            let g = AppState::get(&w);
            let tracks = g.get_album_tracks();
            let count = tracks.row_count();
            if count == 0 {
                return;
            }
            if let Some(list) = ma_library::uri(&g.get_album_id()) {
                let ctx = ma_library::Ctx::new(&state_pa, &ww_pa, &rt_pa);
                ma_library::play::list(&ctx, list, None);
                return;
            }
            let s = state_pa.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let mut config = s.player_config();
            drop(s);
            let album_id = g.get_album_id().to_string();
            let artist = g.get_album_artist().to_string();
            // Populate the full playlist (all tracks) before starting track 0.
            {
                let mut vs = video_pa.lock().unwrap();
                // Rebuild the playlist but keep vs.queue (Phase 56).
                vs.playlist.clear();
                vs.playlist_index = 0;
                vs.shuffle_order.clear();
                for i in 0..count {
                    if let Some(t) = tracks.row_data(i) {
                        // Playlist rows carry their own artist + owning album id
                        // (music-bar art); album rows fall back to screen context.
                        let t_art = if t.artist.is_empty() {
                            artist.clone()
                        } else {
                            t.artist.to_string()
                        };
                        let t_alb = if t.album_id.is_empty() {
                            album_id.clone()
                        } else {
                            t.album_id.to_string()
                        };
                        vs.playlist.push(crate::playback::QueueItem {
                            id: t.id.to_string(),
                            item_type: "Audio".into(),
                            series_id: None,
                            title: t.title.to_string(),
                            audio_meta: Some((t_art, t_alb)),
                        });
                    }
                }
                crate::playback::rebuild_shuffle_order(&mut vs);
                push_queue_display(&vs, &g);
            }
            if let Some(t) = tracks.row_data(0) {
                let track_id = t.id.to_string();
                let title = t.title.to_string();
                let url = client.direct_play_url(&track_id);
                let t_art = if t.artist.is_empty() {
                    artist
                } else {
                    t.artist.to_string()
                };
                let t_alb = if t.album_id.is_empty() {
                    album_id
                } else {
                    t.album_id.to_string()
                };
                let audio_meta = Some((t_art, t_alb));
                config.start_position_secs = None;
                start_playback(
                    url, track_id, "Audio", title, config, client, None, audio_meta, &video_pa,
                    &ww_pa, &rt_pa, &state_pa, None,
                );
            }
        });
    }
}
