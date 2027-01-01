// ── fjord-app · detail.rs ────────────────────────────────────────────────────
//   DetailCtx           shared context for the detail fetch tasks; cached_detail = a screen-open
//                       cache hit; revalidate = the background re-fetch after a hit (patches in
//                       place)
//     spawn_main        metadata + poster in parallel (get_item_with_position; no call on a cache hit),
//                       backdrop, cast portraits; one commit shows the page fully loaded; caches
//                       the detail in item_detail_cache; starts the Trailer check for a movie.
//                       Session-guarded; not shown after a cancel (page_open.rs), a failure ends
//                       only its own loading overlay
//     spawn_similar     "More Like This" (similar_items_cache)
//     spawn_collection  BoxSet siblings (boxset_items_cache); wait_for_collection = the film's
//                       collection, waiting while movie_collections is still being fetched
//     spawn_recommended "Recommended": Seerr/TMDB recommendations not in the library
//   open_detail         routes by item_type ("Series" → open_series_screen); resets UI state;
//                       loading overlay only on an item_detail_cache miss; page shown after
//                       spawn_main; spawns the DetailCtx tasks
//   existing_detail_buttons / fix_trailer_focus  the header buttons Left/Right step through (Resume,
//                       Play, Series →, Trailer when "ok", ♥, ✓) — read from AppState.detail-buttons,
//                       the list detail.slint mounts them by; a focused button that went away
//                       moves to the one before it (keys::settle). main_button: Resume when there's
//                       a position, else Play — the page opens on it
//   refresh_open_page   runs refresh_user_data when the Detail page is open: after a stop report
//                       (do_stop_playback and the natural end), and from ws.rs when the item
//                       changed on the server; an open series page's Play button too
//   DetailUserData      the page's progress (resume point/label/bar, end time, played, favorite) from
//                       an item's detail — one place for open_detail and refresh_user_data
//   refresh_user_data   (refresh_open_page) resume position/label/progress, end time, played,
//                       favorite from the server, so the page doesn't resume from where the item
//                       was when it opened
//   handle_key          rows: 0 header, 1 cast, 2 collection, 3 similar, 4 recommended (only
//                       which row has focus — detail.slint scrolls to it from its real position);
//                       Left from the first header button → Back (-1), Right from Back → the first
//   fetch_card_posters  async: parallel poster fetch for a slice of MediaItems → pixel buffers
//   items_to_cards      Vec<CardItem> from items + pre-fetched buffers (UI thread)
//   (open-detail is open_item.rs's router — it calls open_detail for movies, episodes, …)
//   wire_detail_play    callbacks moved from main() (0.5.0 step 3): detail page play / resume /
//                       close
//   wire_detail_toggles callbacks moved from main() (0.5.0 step 3): detail page favourite / played
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::{Arc, Mutex};

use slint::{Global, Model, ModelRc, VecModel};
use tokio::task::JoinSet;
use tracing::{debug, warn};

use crate::AppState;
use crate::config::{FjordState, fmt_resume_label};
use crate::keys::StackScreen;
use crate::page_open;
use crate::poster::{
    decode_backdrop_buffer, decode_poster_buffer, fetch_backdrop_cached_tagged,
    fetch_poster_cached, fetch_poster_cached_tagged,
};
use crate::series::open_series_screen;
use crate::{CardItem, CastMember, MainWindow};

// ── Shared helpers ────────────────────────────────────────────────────────────

/// How often wait_for_collection looks, 500 ms apart: 30 s, for a server whose disks are asleep.
const COLLECTION_MAP_TRIES: u32 = 60;

/// The collection (id, name) a film belongs to. The map (FjordState.movie_collections) is fetched
/// after every login, one request per collection: a page opened before it's there waits for it. The
/// caller's commit checks that the page is still the film's — this runs on a Tokio worker, where
/// the window can't be asked (`Weak::upgrade()` is None).
async fn wait_for_collection(
    state: &Mutex<FjordState>,
    client: &Arc<fjord_api::JellyfinClient>,
    id: &str,
) -> Option<(String, String)> {
    for _ in 0..COLLECTION_MAP_TRIES {
        if !crate::session_current(state, client) {
            return None;
        }
        {
            // Both under one lock: the map can be filled between two.
            let s = state.lock().unwrap();
            let found = s.movie_collections.get(id).cloned();
            if found.is_some() || !s.movie_collections.is_empty() {
                return found;
            }
        }
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    }
    None
}

/// Fetch poster images for `items` in parallel (up to 6 concurrent).
/// Returns one entry per item; `None` means no image or decode failed.
pub(crate) async fn fetch_card_posters(
    client: &Arc<fjord_api::JellyfinClient>,
    items: &[fjord_api::models::MediaItem],
) -> Vec<Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>> {
    let sem = Arc::new(tokio::sync::Semaphore::new(6));
    let mut tasks: JoinSet<(usize, Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>)> =
        JoinSet::new();
    for (idx, item) in items.iter().enumerate() {
        let c = client.clone();
        let s = sem.clone();
        let iid = item.id.clone();
        let tag = item.primary_image_tag().map(str::to_string);
        tasks.spawn(async move {
            let _permit = s.acquire_owned().await.ok();
            let bytes = fetch_poster_cached_tagged(&c, &iid, tag.as_deref()).await;
            (idx, bytes.as_deref().and_then(decode_poster_buffer))
        });
    }
    let mut bufs = vec![None; items.len()];
    while let Some(res) = tasks.join_next().await {
        if let Ok((idx, buf)) = res {
            bufs[idx] = buf;
        }
    }
    bufs
}

/// Build `Vec<CardItem>` from items + pre-fetched pixel buffers. Call on the UI thread.
pub(crate) fn items_to_cards(
    items: &[fjord_api::models::MediaItem],
    bufs: Vec<Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>>,
) -> Vec<CardItem> {
    items
        .iter()
        .zip(bufs)
        .map(|(i, buf)| {
            let mut c = CardItem {
                id: i.id.as_str().into(),
                item_type: i.item_type.as_str().into(),
                series_id: i.series_id.as_deref().unwrap_or("").into(),
                title: i.card_title().as_str().into(),
                subtitle: i.card_subtitle().as_str().into(),
                year: i.production_year.unwrap_or(0) as i32,
                has_played: i.user_data.played,
                is_favorite: i.user_data.is_favorite,
                resume_pct: i.resume_pct(),
                unplayed_count: i.user_data.unplayed_item_count,
                ..Default::default()
            };
            if let Some(spb) = buf {
                c.poster = slint::Image::from_rgba8(spb);
                c.has_poster = true;
            }
            c
        })
        .collect()
}

// ── DetailCtx — shared context for the three parallel fetch tasks ─────────────

struct DetailCtx {
    id: String,
    client: Arc<fjord_api::JellyfinClient>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
    state: Arc<Mutex<FjordState>>,
    cached_detail: Option<fjord_api::models::MediaItem>,
    // Background self-heal: Jellyfin only sends LibraryChanged to the most recently connected
    // client of a shared session (JELLYFIN.md), so a cache hit is followed by this second
    // call: `revalidate=true` always fetches fresh (cached_detail None) and patches fields in
    // place, without touching show-detail/app-content-loading/app-loading-progress.
    revalidate: bool,
    // This open's page_open ticket (not asked on a revalidate: it only patches a shown page).
    ticket: i32,
}

impl DetailCtx {
    fn spawn_main(&self) {
        let id = self.id.clone();
        let client = Arc::clone(&self.client);
        let ww = self.ww.clone();
        let state = Arc::clone(&self.state);
        let rt = self.rt.clone();
        let cached = self.cached_detail.clone();
        let (revalidate, ticket) = (self.revalidate, self.ticket);
        let rt_trailer = rt.clone();
        rt.spawn(async move {
            // Fetch metadata and poster in parallel; skip the network call for
            // metadata when a recent cached copy exists (Part 2 screen-open cache).
            let detail_fut = async {
                if let Some(d) = cached {
                    return Ok(d);
                }
                client.get_item_with_position(&id).await
            };
            let (detail_res, poster_bytes) =
                tokio::join!(detail_fut, fetch_poster_cached(&client, &id),);
            let detail = match detail_res {
                Ok(d) => d,
                Err(e) => {
                    warn!("get_item_with_position {}: {:#}", id, e);
                    if !revalidate {
                        let ww_err = ww.clone();
                        let id_err = id.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            let Some(w) = ww_err.upgrade() else { return };
                            let g = AppState::get(&w);
                            if g.get_detail_id().as_str() == id_err {
                                page_open::failed(&g, StackScreen::Detail, ticket);
                            }
                        });
                        if crate::is_not_found(&e) {
                            crate::purge_deleted_item(&state, &ww, &id);
                        }
                    }
                    return;
                }
            };
            // Per-user data must not land in a new session's cache after a mid-fetch sign-out or
            // switch (the original open and a revalidate alike).
            if !crate::session_current(&state, &client) {
                return;
            }
            state
                .lock()
                .unwrap()
                .item_detail_cache
                .insert(id.clone(), detail.clone());
            debug!(
                "detail fetched: {} | genres={:?} | people={}",
                detail.name,
                detail.genres,
                detail.people.len()
            );

            let backdrop_bytes = if detail.backdrop_image_tags.is_empty() {
                None
            } else {
                fetch_backdrop_cached_tagged(
                    &client,
                    &id,
                    detail.backdrop_image_tags.first().map(String::as_str),
                )
                .await
            };

            // Build crew+cast as (id, name, role_label) — directors first, writers, then actors.
            // Vec<CastMember> is !Send because image is !Send so we carry raw tuples here.
            let mut seen_ids: std::collections::HashSet<String> = Default::default();
            let mut cast_data: Vec<(String, String, String)> = vec![];
            for p in detail
                .people
                .iter()
                .filter(|p| p.person_type == "Director")
                .take(2)
            {
                if seen_ids.insert(p.id.clone()) {
                    cast_data.push((p.id.clone(), p.name.clone(), "Director".to_string()));
                }
            }
            for p in detail
                .people
                .iter()
                .filter(|p| p.person_type == "Writer")
                .take(3)
            {
                if seen_ids.insert(p.id.clone()) {
                    cast_data.push((p.id.clone(), p.name.clone(), "Writer".to_string()));
                }
            }
            for p in detail
                .people
                .iter()
                .filter(|p| p.person_type == "Actor" || p.person_type == "GuestStar")
                .take(12)
            {
                if seen_ids.insert(p.id.clone()) {
                    cast_data.push((p.id.clone(), p.name.clone(), p.role.clone()));
                }
            }
            let person_ids: Vec<(usize, String)> = cast_data
                .iter()
                .enumerate()
                .filter(|(_, (pid, _, _))| !pid.is_empty())
                .map(|(idx, (pid, _, _))| (idx, pid.clone()))
                .collect();

            let tagline = detail.taglines.first().cloned().unwrap_or_default();
            let studio = detail
                .studios
                .first()
                .map(|s| s.name.clone())
                .unwrap_or_default();

            let user_data = DetailUserData::from_detail(&detail);

            let mut meta_parts: Vec<String> = vec![];
            if let Some(y) = detail.production_year {
                meta_parts.push(y.to_string());
            }
            if let Some(ref r) = detail.official_rating {
                meta_parts.push(r.clone());
            }
            if let Some(ref rt_str) = detail.runtime_string() {
                meta_parts.push(rt_str.clone());
            }
            let meta = meta_parts.join(" • ");

            let genres = detail.genres.join(", ");
            let overview =
                crate::strip_html_to_text(detail.overview.clone().unwrap_or_default().trim());
            let rating_label = detail
                .community_rating
                .map(|r| format!("★ {:.1}", r))
                .unwrap_or_default();
            let (series_label, series_id_for_detail) = if detail.item_type == "Episode" {
                let s = detail.parent_index_number.unwrap_or(0);
                let e = detail.index_number.unwrap_or(0);
                let series = detail.series_name.as_deref().unwrap_or("");
                let label = format!("{} — S{:02}E{:02}", series, s, e);
                let sid = detail.series_id.clone().unwrap_or_default();
                (label, sid)
            } else {
                (String::new(), String::new())
            };

            // Metadata + images ready — emit 50% progress so the bar shows movement.
            // Skipped on a background revalidate: no loading bar is showing.
            if !revalidate {
                let ww2 = ww.clone();
                let id_c = id.clone();
                slint::invoke_from_event_loop(move || {
                    let Some(w) = ww2.upgrade() else { return };
                    if AppState::get(&w).get_detail_id().as_str() != id_c {
                        return;
                    }
                    AppState::get(&w).set_app_loading_progress(0.5);
                })
                .ok();
            }

            // Fetch all cast portraits before showing the page so they never trickle in.
            let sem = Arc::new(tokio::sync::Semaphore::new(6));
            let mut portrait_tasks: JoinSet<(
                usize,
                Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>,
            )> = JoinSet::new();
            for (model_idx, pid) in &person_ids {
                let c2 = client.clone();
                let s2 = sem.clone();
                let pid_c = pid.clone();
                let midx = *model_idx;
                portrait_tasks.spawn(async move {
                    let _permit = s2.acquire_owned().await.ok();
                    let bytes = fetch_poster_cached(&c2, &pid_c).await;
                    (midx, bytes.as_deref().and_then(decode_poster_buffer))
                });
            }
            let mut portrait_bufs: Vec<Option<slint::SharedPixelBuffer<slint::Rgba8Pixel>>> =
                vec![None; cast_data.len()];
            while let Some(res) = portrait_tasks.join_next().await {
                let Ok((idx, buf)) = res else { continue };
                portrait_bufs[idx] = buf;
            }

            // All data ready — show the detail page in a single event-loop call.
            let id_c = id.clone();
            let ww2 = ww.clone();
            slint::invoke_from_event_loop(move || {
                let Some(w) = ww2.upgrade() else { return };
                if AppState::get(&w).get_detail_id().as_str() != id_c
                    || (!revalidate && !page_open::wanted(ticket))
                {
                    return;
                }
                // Session guard: the id check above misses the same id reopened under a new
                // profile, and the earlier session_current check ran before this closure was
                // scheduled.
                if !crate::session_current(&state, &client) {
                    return;
                }
                let g = AppState::get(&w);
                g.set_detail_title(detail.name.as_str().into());
                g.set_detail_series_label(series_label.as_str().into());
                g.set_detail_series_id(series_id_for_detail.as_str().into());
                g.set_detail_meta(meta.as_str().into());
                g.set_detail_genres(genres.as_str().into());
                g.set_detail_overview(overview.as_str().into());
                g.set_detail_rating_label(rating_label.as_str().into());
                g.set_detail_item_type(detail.item_type.as_str().into());
                user_data.apply(&g);
                // Build cast with portraits already fetched — no trickle-in.
                let cast: Vec<CastMember> = cast_data
                    .into_iter()
                    .zip(portrait_bufs)
                    .map(|((cid, name, role), buf)| {
                        let (photo, has_photo) = if let Some(b) = buf {
                            (slint::Image::from_rgba8(b), true)
                        } else {
                            (Default::default(), false)
                        };
                        CastMember {
                            id: cid.as_str().into(),
                            name: name.as_str().into(),
                            role: role.as_str().into(),
                            photo,
                            has_photo,
                        }
                    })
                    .collect();
                g.set_detail_cast(ModelRc::new(VecModel::from(cast)));
                g.set_detail_tagline(tagline.as_str().into());
                g.set_detail_studio(studio.as_str().into());
                g.set_detail_loading(false);
                if let Some(bytes) = poster_bytes
                    && let Some(buf) = decode_poster_buffer(&bytes)
                {
                    g.set_detail_poster(slint::Image::from_rgba8(buf));
                    g.set_detail_has_poster(true);
                }
                if let Some(bytes) = backdrop_bytes
                    && let Some(buf) = decode_backdrop_buffer(&bytes)
                {
                    g.set_detail_backdrop(slint::Image::from_rgba8(buf));
                    g.set_detail_has_backdrop(true);
                }
                // Show the detail page and clear the loading overlay.
                if !revalidate {
                    crate::keys::open_screen(&g, StackScreen::Detail);
                    g.set_app_content_loading(false);
                    g.set_app_loading_progress(0.0);
                    w.invoke_grab_keyboard_focus();
                }
                // Trailer button (movies only). On a revalidate only when the first pass found
                // none — the fresh item may list trailers an older cached copy didn't.
                if detail.item_type == "Movie"
                    && (!revalidate || g.get_detail_trailer_state() == "none")
                {
                    crate::discover::start_library_trailer_check(
                        crate::discover::TrailerScreen::Detail,
                        &detail,
                        &client,
                        &state,
                        &ww2,
                        &rt_trailer,
                    );
                }
            })
            .ok();
        });
    }

    fn spawn_similar(&self) {
        let id = self.id.clone();
        let client = Arc::clone(&self.client);
        let ww = self.ww.clone();
        let state = Arc::clone(&self.state);
        let cached = state.lock().unwrap().similar_items_cache.get(&id);
        let is_hit = cached.is_some();
        let ww2 = self.ww.clone();
        self.rt.spawn(async move {
            let similar = match cached {
                Some(v) => v,
                None => match client.get_similar_items(&id).await {
                    Ok(v) => v,
                    Err(e) => {
                        warn!("get_similar_items {}: {:#}", id, e);
                        return;
                    }
                },
            };
            if !crate::session_current(&state, &client) {
                return;
            }
            state
                .lock()
                .unwrap()
                .similar_items_cache
                .insert(id.clone(), similar.clone());
            if !similar.is_empty() {
                let bufs = fetch_card_posters(&client, &similar).await;
                let id_c = id.clone();
                slint::invoke_from_event_loop(move || {
                    let Some(w) = ww.upgrade() else { return };
                    if AppState::get(&w).get_detail_id().as_str() != id_c {
                        return;
                    }
                    let g = AppState::get(&w);
                    let fresh = items_to_cards(&similar, bufs);
                    g.set_detail_similar(crate::apply_cards_preserving_identity(
                        &g.get_detail_similar(),
                        fresh,
                    ));
                })
                .ok();
            }
            // Cache-hit only: shown instantly above from cached data; silently
            // revalidate in the background and patch if it changed. Closes the
            // staleness gap Jellyfin's own WebSocket can leave when it only
            // delivers LibraryChanged to the most-recently-connected client
            // (JELLYFIN.md).
            if is_hit && let Ok(fresh_similar) = client.get_similar_items(&id).await {
                if !crate::session_current(&state, &client) {
                    return;
                }
                state
                    .lock()
                    .unwrap()
                    .similar_items_cache
                    .insert(id.clone(), fresh_similar.clone());
                let bufs = fetch_card_posters(&client, &fresh_similar).await;
                let id_c = id.clone();
                slint::invoke_from_event_loop(move || {
                    let Some(w) = ww2.upgrade() else { return };
                    if AppState::get(&w).get_detail_id().as_str() != id_c {
                        return;
                    }
                    let g = AppState::get(&w);
                    let fresh = items_to_cards(&fresh_similar, bufs);
                    g.set_detail_similar(crate::apply_cards_preserving_identity(
                        &g.get_detail_similar(),
                        fresh,
                    ));
                })
                .ok();
            }
        });
    }

    fn spawn_collection(&self) {
        let id = self.id.clone();
        let client = Arc::clone(&self.client);
        let ww = self.ww.clone();
        let state = Arc::clone(&self.state);
        self.rt.spawn(async move {
            let Some((bs_id, bs_name)) = wait_for_collection(&state, &client, &id).await else {
                return;
            };
            let cached = state.lock().unwrap().boxset_items_cache.get(&bs_id);
            let is_hit = cached.is_some();
            let items = match cached {
                Some(v) => v,
                None => match client.get_boxset_items(&bs_id).await {
                    Ok(v) => v,
                    Err(e) => {
                        warn!("get_boxset_items {}: {:#}", bs_id, e);
                        return;
                    }
                },
            };
            if !crate::session_current(&state, &client) {
                return;
            }
            state
                .lock()
                .unwrap()
                .boxset_items_cache
                .insert(bs_id.clone(), items.clone());
            let items: Vec<_> = items.into_iter().filter(|i| i.id != id).collect();
            if !items.is_empty() {
                let bufs = fetch_card_posters(&client, &items).await;
                let id_c = id.clone();
                let bs_name_c = bs_name.clone();
                let ww2 = ww.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(w) = ww2.upgrade() else { return };
                    if AppState::get(&w).get_detail_id().as_str() != id_c {
                        return;
                    }
                    let g = AppState::get(&w);
                    g.set_detail_collection_title(bs_name_c.as_str().into());
                    let fresh = items_to_cards(&items, bufs);
                    g.set_detail_collection(crate::apply_cards_preserving_identity(
                        &g.get_detail_collection(),
                        fresh,
                    ));
                });
            }
            // Cache-hit only: shown instantly above; silently revalidate and
            // patch if changed (see spawn_similar's identical comment above).
            if is_hit && let Ok(fresh_items) = client.get_boxset_items(&bs_id).await {
                if !crate::session_current(&state, &client) {
                    return;
                }
                state
                    .lock()
                    .unwrap()
                    .boxset_items_cache
                    .insert(bs_id.clone(), fresh_items.clone());
                let fresh_items: Vec<_> = fresh_items.into_iter().filter(|i| i.id != id).collect();
                let bufs = fetch_card_posters(&client, &fresh_items).await;
                let id_c = id.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(w) = ww.upgrade() else { return };
                    if AppState::get(&w).get_detail_id().as_str() != id_c {
                        return;
                    }
                    let g = AppState::get(&w);
                    g.set_detail_collection_title(bs_name.as_str().into());
                    let fresh = items_to_cards(&fresh_items, bufs);
                    g.set_detail_collection(crate::apply_cards_preserving_identity(
                        &g.get_detail_collection(),
                        fresh,
                    ));
                });
            }
        });
    }

    /// "Recommended" row: TMDB recommendations via Seerr minus what's in the library
    /// (resolve_and_fetch_discovery_row), below "More Like This". Independent of
    /// spawn_similar/spawn_collection; does nothing without Seerr or a resolvable TMDB id.
    fn spawn_recommended(&self) {
        let id = self.id.clone();
        let state = Arc::clone(&self.state);
        let ww = self.ww.clone();
        let Some(seerr) = state.lock().unwrap().seerr_client.clone() else {
            return;
        };
        self.rt.spawn(async move {
            let resolved = {
                let s = state.lock().unwrap();
                crate::context_menu::resolve_tmdb_for_jellyfin_item(&s, &id, "Movie")
            };
            let Some((tmdb_id_str, _)) = resolved else {
                debug!("detail spawn_recommended({id}): no tmdb id resolved — row will not show");
                return;
            };
            let Ok(tmdb_id) = tmdb_id_str.parse::<i64>() else { return };
            let resp = match seerr.get_movie_recommendations(tmdb_id, 1).await {
                Ok(r)  => r,
                Err(e) => { warn!("seerr: get_movie_recommendations({tmdb_id}): {e:#}"); return; }
            };
            let metas = crate::discover::build_filtered_metas(&resp.results);
            let ready = crate::discover::resolve_and_fetch_discovery_row(&state, metas, 20).await;
            debug!("detail spawn_recommended({id}): tmdb={tmdb_id} -> {} recommendation(s) after owned-filter", ready.len());
            let _ = slint::invoke_from_event_loop(move || {
                let Some(w) = ww.upgrade() else { return };
                if AppState::get(&w).get_detail_id().as_str() != id { return; }
                let g = AppState::get(&w);
                let cards = crate::discover::discover_cards_from(ready);
                g.set_detail_recommended(crate::apply_cards_preserving_identity(&g.get_detail_recommended(), cards));
            });
        });
    }
}

pub(crate) fn open_detail(
    id: String,
    item_type: String,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt_handle: tokio::runtime::Handle,
) {
    let s = state.lock().unwrap();
    let Some(client) = s.client.as_ref().map(Arc::clone) else {
        return;
    };

    if item_type == "Series" {
        drop(s);
        open_series_screen(id, state, ww, rt_handle);
        return;
    }
    // Screen-open cache (Part 2): if this item's detail was fetched recently in
    // this session, spawn_main skips the get_item_with_position network call — and the
    // loading spinner is skipped entirely here, since the remaining work (poster/
    // backdrop/cast-portrait fetch) is disk-cached and fast enough to feel instant.
    let cached_detail = s.item_detail_cache.get(&id);
    drop(s);
    debug!("open_detail({id}): cache_hit={}", cached_detail.is_some());

    let mut ticket = 0;
    if let Some(w) = ww.upgrade() {
        let g = AppState::get(&w);
        // Don't show the detail page yet — spawn_main will set show_detail=true
        // and clear app-content-loading once metadata + poster + backdrop are ready.
        ticket = page_open::begin(&g, StackScreen::Detail, cached_detail.is_none());
        g.set_detail_id(id.as_str().into());
        g.set_detail_scroll(0.0);
        g.set_detail_item_type("".into());
        g.set_detail_series_id("".into());
        g.set_detail_loading(true);
        g.set_detail_has_backdrop(false);
        g.set_detail_has_poster(false);
        g.set_detail_can_resume(false); // the last page's: apply() moves the focus to Resume
        g.set_detail_focused_btn(0);
        g.set_detail_trailer_state("".into());
        g.set_detail_trailer_url("".into());
        g.set_detail_overview_expanded(false);
        g.set_detail_cast(ModelRc::new(VecModel::<CastMember>::default()));
        g.set_detail_focused_row(0);
        g.set_detail_cast_focused(-1);
        g.set_detail_collection_focused(-1);
        g.set_detail_similar_focused(-1);
        g.set_detail_recommended_focused(-1);
        g.set_detail_tagline("".into());
        g.set_detail_studio("".into());
        g.set_detail_is_favorite(false);
        g.set_detail_has_played(false);
        g.set_detail_resume_pct(0.0);
        g.set_detail_ends_at("".into());
        g.set_detail_similar(ModelRc::new(VecModel::<CardItem>::default()));
        g.set_detail_collection_title("".into());
        g.set_detail_collection(ModelRc::new(VecModel::<CardItem>::default()));
        g.set_detail_recommended(ModelRc::new(VecModel::<CardItem>::default()));
    }

    let is_detail_cache_hit = cached_detail.is_some();
    let ctx = DetailCtx {
        id: id.clone(),
        client: Arc::clone(&client),
        ww: ww.clone(),
        rt: rt_handle.clone(),
        state: Arc::clone(&state),
        cached_detail,
        revalidate: false,
        ticket,
    };
    ctx.spawn_main();
    ctx.spawn_similar();
    ctx.spawn_collection();
    ctx.spawn_recommended();

    if is_detail_cache_hit && crate::should_revalidate(&state, &id) {
        let revalidate_ctx = DetailCtx {
            id,
            client,
            ww,
            rt: rt_handle,
            state,
            cached_detail: None,
            revalidate: true,
            ticket,
        };
        revalidate_ctx.spawn_main();
    }
}

// ── Keyboard dispatch ─────────────────────────────────────────────────────────

/// The header buttons Left/Right step through, in on-screen order (detail-focused-btn ids):
/// 1 Resume, 0 Play, 2 Series →, 6 Trailer (only when "ok" — greyed isn't a stop), 3 ♥,
/// 4 ✓ — AppState.detail-buttons, built from the conditions detail.slint mounts them by.
fn existing_detail_buttons(g: &AppState) -> Vec<i32> {
    crate::keys::stops(&g.get_detail_buttons())
}

/// The page's main button: Resume where there's a position, else Play.
pub(crate) fn main_button(g: &AppState) -> i32 {
    existing_detail_buttons(g).first().copied().unwrap_or(0)
}

/// The focused header button stopped being a D-pad stop (the Trailer checking again / none, Resume
/// after the film was watched to the end): move focus to the button before it (keys::settle).
pub(crate) fn fix_trailer_focus(g: &AppState) {
    g.set_detail_focused_btn(crate::keys::settle(
        &g.get_detail_buttons(),
        g.get_detail_focused_btn(),
    ));
}

/// refresh_user_data for the Detail page if it's open, and the show page's Play button if that one
/// is: after a playback's stop report — a stop (do_stop_playback) or the end of the file
/// (on_natural_end) — and when the item changed on the server, or may have while the WebSocket was
/// away (ws.rs). From any thread; the page check runs on the UI thread.
pub(crate) fn refresh_open_page(
    client: Arc<fjord_api::JellyfinClient>,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
) {
    let _ = slint::invoke_from_event_loop(move || {
        let Some(w) = ww.upgrade() else { return };
        let g = AppState::get(&w);
        let detail_id = g.get_detail_id().to_string();
        let series_id = g.get_series_id().to_string();
        if g.get_show_series() && !series_id.is_empty() {
            crate::series::refresh_series_next_up(
                series_id,
                Arc::clone(&client),
                ww.clone(),
                rt.clone(),
            );
        }
        if g.get_show_detail() && !detail_id.is_empty() {
            rt.spawn(refresh_user_data(client, state, ww, detail_id));
        }
    });
}

/// The Detail page's resume position, played/favorite and end time again from the server. They're
/// read when the page opens, so a page shown again after playback, or open while the item was
/// watched in another app, offered "Resume from" the old position. From refresh_open_page; only
/// while that page still shows `id`. Session-guarded.
pub(crate) async fn refresh_user_data(
    client: Arc<fjord_api::JellyfinClient>,
    state: Arc<Mutex<FjordState>>,
    ww: slint::Weak<MainWindow>,
    id: String,
) {
    let detail = match client.get_item_with_position(&id).await {
        Ok(d) => d,
        Err(e) => {
            warn!("detail: couldn't refresh {id}: {e:#}");
            return;
        }
    };
    if !crate::session_current(&state, &client) {
        return;
    }
    state
        .lock()
        .unwrap()
        .item_detail_cache
        .insert(id.clone(), detail.clone());
    let user_data = DetailUserData::from_detail(&detail);
    let _ = slint::invoke_from_event_loop(move || {
        let Some(w) = ww.upgrade() else { return };
        let g = AppState::get(&w);
        if g.get_detail_id().as_str() != id {
            return;
        }
        user_data.apply(&g);
        fix_trailer_focus(&g);
        debug!(
            "detail: refreshed {id} — resume {:.0}s, played={}, focus {}",
            user_data.resume_secs,
            user_data.played,
            g.get_detail_focused_btn()
        );
    });
}

/// What the Detail page shows of the viewer's progress — resume point (+ label, bar), end time,
/// played, favorite. Built from the item's detail off the UI thread, applied on it: by open_detail
/// and by refresh_user_data after playback, so the page shows the same either way.
struct DetailUserData {
    resume_secs: f64,
    resume_pct: f32,
    ends_at: String,
    played: bool,
    favorite: bool,
}

impl DetailUserData {
    fn from_detail(detail: &fjord_api::models::MediaItem) -> Self {
        let resume_secs = detail.resume_position_secs().unwrap_or(0.0);
        let runtime_secs = detail.run_time_ticks.unwrap_or(0) as f64 / 10_000_000.0;
        let remaining = if resume_secs > 0.0 {
            runtime_secs - resume_secs
        } else {
            runtime_secs
        };
        Self {
            resume_secs,
            resume_pct: detail.resume_pct(),
            ends_at: crate::playback::fmt_ends_at(remaining).to_string(),
            played: detail.user_data.played,
            favorite: detail.user_data.is_favorite,
        }
    }

    fn apply(&self, g: &AppState) {
        // The focus stays on the main button when Resume comes or goes.
        let on_main = g.get_detail_focused_btn() == main_button(g);
        g.set_detail_resume_secs(self.resume_secs as f32);
        g.set_detail_can_resume(self.resume_secs > 0.0);
        g.set_detail_resume_label(fmt_resume_label(self.resume_secs).into());
        g.set_detail_resume_pct(self.resume_pct);
        g.set_detail_ends_at(self.ends_at.as_str().into());
        g.set_detail_has_played(self.played);
        g.set_detail_is_favorite(self.favorite);
        if on_main {
            g.set_detail_focused_btn(main_button(g));
        }
    }
}

pub(crate) fn handle_key(action: &crate::keys::Action, g: &AppState) -> bool {
    use crate::keys::Action;
    let cast_len = g.get_detail_cast().row_count() as i32;
    let coll_len = g.get_detail_collection().row_count() as i32;
    let sim_len = g.get_detail_similar().row_count() as i32;
    let rec_len = g.get_detail_recommended().row_count() as i32;
    let row = g.get_detail_focused_row();
    let bg = g.get_has_background_player();

    match action {
        Action::Back => {
            if bg {
                g.set_playback_from_detail(false);
            }
            g.set_detail_focused_row(0);
            g.set_detail_cast_focused(-1);
            g.set_detail_collection_focused(-1);
            g.set_detail_similar_focused(-1);
            g.set_detail_recommended_focused(-1);
            g.set_detail_scroll(0.0);
            g.set_detail_focused_btn(0);
            g.set_detail_overview_expanded(false);
            g.set_detail_collection_title("".into());
            g.set_detail_collection(ModelRc::new(VecModel::<CardItem>::default()));
            g.set_detail_similar(ModelRc::new(VecModel::<CardItem>::default()));
            g.set_detail_recommended(ModelRc::new(VecModel::<CardItem>::default()));
            g.invoke_close_detail();
            true
        }
        Action::Up => {
            match row {
                0 => {
                    match g.get_detail_focused_btn() {
                        -1 => {
                            return false;
                        } // Back button — let focus_bar_on_up handle it
                        5 => {
                            g.set_detail_focused_btn(main_button(g));
                        } // the story → Resume / Play
                        _ => {
                            g.set_detail_focused_btn(-1);
                        }
                    }
                }
                1 => {
                    g.set_detail_focused_row(0);
                    g.set_detail_cast_focused(-1);
                    g.set_detail_scroll(0.0);
                }
                2 => {
                    g.set_detail_collection_focused(-1);
                    if cast_len > 0 {
                        g.set_detail_focused_row(1);
                        g.set_detail_cast_focused(0);
                    } else {
                        g.set_detail_focused_row(0);
                    }
                    g.set_detail_scroll(0.0);
                }
                3 => {
                    g.set_detail_similar_focused(-1);
                    if coll_len > 0 {
                        g.set_detail_focused_row(2);
                        g.set_detail_collection_focused(0);
                    } else if cast_len > 0 {
                        g.set_detail_focused_row(1);
                        g.set_detail_cast_focused(0);
                    } else {
                        g.set_detail_focused_row(0);
                    }
                    g.set_detail_scroll(0.0);
                }
                _ => {
                    g.set_detail_recommended_focused(-1);
                    if sim_len > 0 {
                        g.set_detail_focused_row(3);
                        g.set_detail_similar_focused(0);
                    } else if coll_len > 0 {
                        g.set_detail_focused_row(2);
                        g.set_detail_collection_focused(0);
                    } else if cast_len > 0 {
                        g.set_detail_focused_row(1);
                        g.set_detail_cast_focused(0);
                    } else {
                        g.set_detail_focused_row(0);
                    }
                    g.set_detail_scroll(0.0);
                }
            }
            true
        }
        Action::Down => {
            let old_row = row;
            match row {
                0 if g.get_detail_focused_btn() == -1 => {
                    // Back focused — return to the main button
                    g.set_detail_focused_btn(main_button(g));
                }
                0 if g.get_detail_focused_btn() == 5 => {
                    // Overview focused → proceed to content below (btn stays 5 so Up from cast
                    // returns here)
                    if cast_len > 0 {
                        g.set_detail_focused_row(1);
                        g.set_detail_cast_focused(0);
                    } else if coll_len > 0 {
                        g.set_detail_focused_row(2);
                        g.set_detail_collection_focused(0);
                    } else if sim_len > 0 {
                        g.set_detail_focused_row(3);
                        g.set_detail_similar_focused(0);
                    } else if rec_len > 0 {
                        g.set_detail_focused_row(4);
                        g.set_detail_recommended_focused(0);
                    }
                }
                0 => {
                    let has_ov = !g.get_detail_overview().is_empty();
                    if has_ov {
                        g.set_detail_focused_btn(5);
                    } else if cast_len > 0 {
                        g.set_detail_focused_row(1);
                        g.set_detail_cast_focused(0);
                    } else if coll_len > 0 {
                        g.set_detail_focused_row(2);
                        g.set_detail_collection_focused(0);
                    } else if sim_len > 0 {
                        g.set_detail_focused_row(3);
                        g.set_detail_similar_focused(0);
                    } else if rec_len > 0 {
                        g.set_detail_focused_row(4);
                        g.set_detail_recommended_focused(0);
                    } else {
                        g.set_detail_scroll(g.get_detail_scroll() + 120.0);
                    }
                }
                1 => {
                    if coll_len > 0 {
                        g.set_detail_cast_focused(-1);
                        g.set_detail_focused_row(2);
                        g.set_detail_collection_focused(0);
                    } else if sim_len > 0 {
                        g.set_detail_cast_focused(-1);
                        g.set_detail_focused_row(3);
                        g.set_detail_similar_focused(0);
                    } else if rec_len > 0 {
                        g.set_detail_cast_focused(-1);
                        g.set_detail_focused_row(4);
                        g.set_detail_recommended_focused(0);
                    }
                    // else: nowhere to go; stay in cast row with current focus intact
                }
                2 => {
                    if sim_len > 0 {
                        g.set_detail_focused_row(3);
                        g.set_detail_similar_focused(0);
                        g.set_detail_collection_focused(-1);
                    } else if rec_len > 0 {
                        g.set_detail_focused_row(4);
                        g.set_detail_recommended_focused(0);
                        g.set_detail_collection_focused(-1);
                    }
                }
                3 if rec_len > 0 => {
                    g.set_detail_focused_row(4);
                    g.set_detail_recommended_focused(0);
                    g.set_detail_similar_focused(-1);
                }
                _ => {} // already at bottom
            }
            if g.get_detail_focused_row() != old_row {
                g.set_detail_scroll(0.0);
            }
            true
        }
        Action::Left | Action::Right => {
            let dir = if *action == Action::Right { 1i32 } else { -1 };
            match row {
                0 => {
                    // -1=Back: Up from the buttons, Left from the first one (like Series/Season —
                    // Back sits top-left); Right from it → the first button. 5=Overview: Up/Down.
                    let cur = g.get_detail_focused_btn();
                    if cur < 0 {
                        if dir > 0 {
                            g.set_detail_focused_btn(main_button(g));
                        }
                        return true;
                    }
                    if cur == 5 {
                        // Overview focused: Left returns to Watched, Right is no-op
                        if dir < 0 {
                            g.set_detail_focused_btn(4);
                        }
                        return true;
                    }
                    let slots = existing_detail_buttons(g);
                    let pos = slots.iter().position(|&b| b == cur).unwrap_or(0) as i32;
                    if pos == 0 && dir < 0 {
                        g.set_detail_focused_btn(-1);
                        return true;
                    }
                    let next = (pos + dir).clamp(0, slots.len() as i32 - 1);
                    g.set_detail_focused_btn(slots[next as usize]);
                }
                1 => {
                    let fi = g.get_detail_cast_focused();
                    g.set_detail_cast_focused((fi + dir).clamp(0, cast_len - 1));
                }
                2 => {
                    let fi = g.get_detail_collection_focused();
                    g.set_detail_collection_focused((fi + dir).clamp(0, coll_len - 1));
                }
                3 => {
                    let fi = g.get_detail_similar_focused();
                    g.set_detail_similar_focused((fi + dir).clamp(0, sim_len - 1));
                }
                4 => {
                    let fi = g.get_detail_recommended_focused();
                    g.set_detail_recommended_focused((fi + dir).clamp(0, rec_len - 1));
                }
                _ => {}
            }
            true
        }
        Action::Confirm | Action::OpenDetail => {
            match row {
                0 => {
                    match g.get_detail_focused_btn() {
                        -1 => {
                            // Back button — same as Action::Back
                            if g.get_has_background_player() {
                                g.set_playback_from_detail(false);
                            }
                            g.set_detail_focused_row(0);
                            g.set_detail_cast_focused(-1);
                            g.set_detail_collection_focused(-1);
                            g.set_detail_similar_focused(-1);
                            g.set_detail_recommended_focused(-1);
                            g.set_detail_scroll(0.0);
                            g.set_detail_focused_btn(0);
                            g.set_detail_collection_title("".into());
                            g.set_detail_collection(ModelRc::new(VecModel::<CardItem>::default()));
                            g.set_detail_similar(ModelRc::new(VecModel::<CardItem>::default()));
                            g.set_detail_recommended(ModelRc::new(VecModel::<CardItem>::default()));
                            g.invoke_close_detail();
                        }
                        1 if g.get_detail_btn_resume() => {
                            g.invoke_resume_detail();
                        }
                        2 if g.get_detail_btn_series() => {
                            let sid = g.get_detail_series_id().to_string();
                            g.set_detail_focused_row(0);
                            g.set_detail_cast_focused(-1);
                            g.set_detail_collection_focused(-1);
                            g.set_detail_similar_focused(-1);
                            g.set_detail_recommended_focused(-1);
                            g.set_detail_scroll(0.0);
                            g.set_detail_focused_btn(0);
                            g.invoke_close_detail();
                            g.invoke_open_series(sid.as_str().into());
                        }
                        3 => {
                            g.invoke_toggle_detail_fav();
                        }
                        4 => {
                            g.invoke_toggle_detail_played();
                        }
                        5 => {
                            g.set_detail_overview_expanded(!g.get_detail_overview_expanded());
                        }
                        6 if g.get_detail_btn_trailer_stop() => {
                            g.invoke_play_detail_trailer();
                        }
                        _ => {
                            g.invoke_play_detail();
                        }
                    }
                }
                1 => {
                    let idx = g.get_detail_cast_focused();
                    if idx >= 0
                        && let Some(c) = g.get_detail_cast().row_data(idx as usize)
                    {
                        g.invoke_open_person(c.id, c.name);
                    }
                }
                2 => {
                    let fi = g.get_detail_collection_focused();
                    if fi >= 0 && fi < coll_len {
                        let card = g.get_detail_collection().row_data(fi as usize).unwrap();
                        g.invoke_open_detail(card.id, card.item_type);
                    }
                }
                3 => {
                    let fi = g.get_detail_similar_focused();
                    if fi >= 0 && fi < sim_len {
                        let card = g.get_detail_similar().row_data(fi as usize).unwrap();
                        g.invoke_open_detail(card.id, card.item_type);
                    }
                }
                4 => {
                    let fi = g.get_detail_recommended_focused();
                    if fi >= 0 && fi < rec_len {
                        let card = g.get_detail_recommended().row_data(fi as usize).unwrap();
                        let media_type = if card.item_type == "DiscoverMovie" {
                            "movie"
                        } else {
                            "tv"
                        };
                        g.invoke_open_discover_item(media_type.into(), card.id);
                    }
                }
                _ => {}
            }
            true
        }
        Action::OpenContextMenu => {
            match row {
                2 => {
                    let fi = g.get_detail_collection_focused();
                    if fi >= 0 && fi < coll_len {
                        let card = g.get_detail_collection().row_data(fi as usize).unwrap();
                        g.set_context_menu_title(card.title.clone());
                        g.invoke_open_context_menu(
                            card.id,
                            card.has_played,
                            card.is_favorite,
                            card.resume_pct,
                            card.item_type,
                            card.series_id,
                        );
                    }
                }
                3 => {
                    let fi = g.get_detail_similar_focused();
                    if fi >= 0 && fi < sim_len {
                        let card = g.get_detail_similar().row_data(fi as usize).unwrap();
                        g.set_context_menu_title(card.title.clone());
                        g.invoke_open_context_menu(
                            card.id,
                            card.has_played,
                            card.is_favorite,
                            card.resume_pct,
                            card.item_type,
                            card.series_id,
                        );
                    }
                }
                4 => {
                    let fi = g.get_detail_recommended_focused();
                    if fi >= 0 && fi < rec_len {
                        let card = g.get_detail_recommended().row_data(fi as usize).unwrap();
                        g.invoke_open_context_menu_discover(card);
                    }
                }
                _ => {}
            }
            true
        }
        Action::ResumePlayer => {
            if bg {
                g.invoke_resume_player();
            } else if g.get_detail_can_resume() {
                g.invoke_resume_detail();
            }
            true
        }
        Action::Fullscreen => {
            g.invoke_toggle_fullscreen();
            true
        }
        Action::Quit => {
            g.invoke_quit();
            true
        }
        _ => false,
    }
}

// ── wire_detail_play (moved from main(), 0.5.0 step 3) ───────────────────
/// Wires detail page play / resume / close: play_detail, resume_detail, close_detail.
pub(crate) fn wire_detail_play(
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
        let state_pd = Arc::clone(&state);
        let ww = window.as_weak();
        let video_pd = Arc::clone(&video);
        let rt_handle = rt.handle().clone();
        AppState::get(&window).on_play_detail(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let id = g.get_detail_id().to_string();
            if id.is_empty() || g.get_detail_loading() {
                return;
            }
            let item_type = g.get_detail_item_type().to_string();
            let series_id = g.get_detail_series_id().to_string();
            let series_id = if series_id.is_empty() {
                None
            } else {
                Some(series_id)
            };
            let title = g.get_detail_title().to_string();
            // Flag that this play came from the detail page so start_playback keeps it
            // alive (hidden by !is-playing condition) and reset_playback_ui restores it.
            video_pd.lock().unwrap().from_detail = true;
            let s = state_pd.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let mut config = s.player_config();
            config.start_position_secs = None;
            drop(s);
            let play_url = client.direct_play_url(&id);
            info!("play_detail: {}", id);
            start_playback(
                play_url, id, &item_type, title, config, client, series_id, None, &video_pd, &ww,
                &rt_handle, &state_pd, None,
            );
        });
    }
    {
        let state_rd = Arc::clone(&state);
        let ww = window.as_weak();
        let video_rd = Arc::clone(&video);
        let rt_handle = rt.handle().clone();
        AppState::get(&window).on_resume_detail(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let id = g.get_detail_id().to_string();
            if id.is_empty() || g.get_detail_loading() {
                return;
            }
            let item_type = g.get_detail_item_type().to_string();
            let series_id = g.get_detail_series_id().to_string();
            let series_id = if series_id.is_empty() {
                None
            } else {
                Some(series_id)
            };
            let title = g.get_detail_title().to_string();
            let resume_pos = g.get_detail_resume_secs();
            video_rd.lock().unwrap().from_detail = true;
            let s = state_rd.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let mut config = s.player_config();
            config.start_position_secs = if resume_pos > 0.0 {
                Some(resume_pos as f64)
            } else {
                None
            };
            drop(s);
            let play_url = client.direct_play_url(&id);
            info!(
                "resume_detail: {} from {:?}s",
                id, config.start_position_secs
            );
            start_playback(
                play_url, id, &item_type, title, config, client, series_id, None, &video_rd, &ww,
                &rt_handle, &state_rd, None,
            );
        });
    }
    {
        let ww = window.as_weak();
        AppState::get(&window).on_close_detail(move || {
            if let Some(w) = ww.upgrade() {
                let g = AppState::get(&w);
                g.set_detail_scroll(0.0);
                g.set_show_detail(false);
                g.set_detail_id("".into());
            }
        });
    }
}

// ── wire_detail_toggles (moved from main(), 0.5.0 step 3) ────────────────
/// Wires detail page favourite / played: toggle_detail_fav, toggle_detail_played.
pub(crate) fn wire_detail_toggles(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    // ── detail page: toggle-fav / toggle-played ───────────────────────────────
    {
        let state2 = Arc::clone(&state);
        let ww2 = window.as_weak();
        let rt2 = rt.handle().clone();
        AppState::get(&window).on_toggle_detail_fav(move || {
            let Some(w) = ww2.upgrade() else { return };
            let id = AppState::get(&w).get_detail_id().to_string();
            let cur_fav = AppState::get(&w).get_detail_is_favorite();
            let s = state2.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            drop(s);
            let ww3 = ww2.clone();
            let state3 = Arc::clone(&state2);
            rt2.spawn(async move {
                let result = if cur_fav {
                    client.unset_favorite(&id).await
                } else {
                    client.set_favorite(&id).await
                };
                if let Err(e) = result {
                    warn!("toggle-detail-fav: {e}");
                    return;
                }
                let new_fav = !cur_fav;
                state3
                    .lock()
                    .unwrap()
                    .update_item_user_state(&id, None, Some(new_fav));
                let ww4 = ww3.clone();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww4.upgrade() {
                        if AppState::get(&w).get_detail_id().as_str() == id {
                            AppState::get(&w).set_detail_is_favorite(new_fav);
                        }
                        context_menu::update_card_in_all_models(&w, &id, None, Some(new_fav));
                    }
                });
                let rt3 = tokio::runtime::Handle::current();
                crate::home::refresh_favorites(client, ww3, rt3, state3);
            });
        });
    }
    {
        let state2 = Arc::clone(&state);
        let ww2 = window.as_weak();
        let rt2 = rt.handle().clone();
        AppState::get(&window).on_toggle_detail_played(move || {
            let Some(w) = ww2.upgrade() else { return };
            let id = AppState::get(&w).get_detail_id().to_string();
            let cur_play = AppState::get(&w).get_detail_has_played();
            // Capture series_id now (episode detail only); empty for movies.
            let sid = AppState::get(&w).get_detail_series_id().to_string();
            let s = state2.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            drop(s);
            let ww3 = ww2.clone();
            let state3 = Arc::clone(&state2);
            let rt3 = rt2.clone();
            rt2.spawn(async move {
                let result = if cur_play {
                    client.mark_unplayed(&id).await
                } else {
                    client.mark_played(&id).await
                };
                if let Err(e) = result {
                    warn!("toggle-detail-played: {e}");
                    return;
                }
                let new_play = !cur_play;
                state3
                    .lock()
                    .unwrap()
                    .update_item_user_state(&id, Some(new_play), None);
                let client2 = Arc::clone(&client);
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(w) = ww3.upgrade() {
                        if AppState::get(&w).get_detail_id().as_str() == id {
                            AppState::get(&w).set_detail_has_played(new_play);
                        }
                        context_menu::update_card_in_all_models(&w, &id, Some(new_play), None);
                        if new_play {
                            context_menu::remove_from_dynamic_rows(&w, &id);
                        }
                        if !sid.is_empty() {
                            crate::series::refresh_series_next_up(
                                sid.clone(),
                                client2,
                                ww3.clone(),
                                rt3,
                            );
                            let delta = if new_play { -1 } else { 1 };
                            context_menu::update_series_unplayed_count(&w, &sid, delta);
                        }
                    }
                });
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The header's D-pad stops follow the same conditions detail.slint shows the buttons by.
    #[test]
    fn header_stops_follow_the_shown_buttons() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        assert_eq!(existing_detail_buttons(&g), vec![0, 3, 4]);
        g.set_detail_can_resume(true);
        g.set_detail_series_id("s".into());
        assert_eq!(existing_detail_buttons(&g), vec![1, 0, 2, 3, 4]);
        // A trailer being checked is shown greyed (with yt-dlp) but isn't a stop; "ok" is.
        g.set_yt_dlp_available(true);
        g.set_detail_trailer_state("checking".into());
        assert!(g.get_detail_btn_trailer_shown() && !g.get_detail_btn_trailer_stop());
        assert_eq!(existing_detail_buttons(&g), vec![1, 0, 2, 3, 4]);
        g.set_detail_trailer_state("ok".into());
        assert_eq!(existing_detail_buttons(&g), vec![1, 0, 2, 6, 3, 4]);
        // Focus on the Trailer when it stops being a stop → the button before it.
        g.set_detail_focused_btn(6);
        g.set_detail_trailer_state("none".into());
        fix_trailer_focus(&g);
        assert_eq!(g.get_detail_focused_btn(), 2);
        // Resume gone after watching to the end → Play, the main button then; a stop stays put.
        g.set_detail_focused_btn(1);
        g.set_detail_can_resume(false);
        fix_trailer_focus(&g);
        assert_eq!(g.get_detail_focused_btn(), 0);
        g.set_detail_focused_btn(4);
        fix_trailer_focus(&g);
        assert_eq!(g.get_detail_focused_btn(), 4);
        // ← Back (-1) and the Overview (5) aren't header buttons: the trailer check finishing
        // while they're focused leaves them alone (it moved the focus to Play).
        for outside in [-1, 5] {
            g.set_detail_focused_btn(outside);
            g.set_detail_trailer_state("error".into());
            fix_trailer_focus(&g);
            assert_eq!(g.get_detail_focused_btn(), outside);
        }
    }

    /// A film opened right after the start: its collection is found once the map is there, however
    /// long that takes (it used to give up after the first half second). A film without one is
    /// known at once, and a sign-out ends the wait.
    #[test]
    fn a_film_waits_for_the_collections() {
        let client = |user: &str| {
            let url = "http://jellyfin.invalid".parse().unwrap();
            let c = fjord_api::JellyfinClient::new(url, user.into(), "t".into(), "d".into());
            Arc::new(c.unwrap())
        };
        let jf = client("a");
        let state = Arc::new(Mutex::new(FjordState::new()));
        state.lock().unwrap().client = Some(Arc::clone(&jf));
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let wait = |id: &'static str| {
                let (state, jf) = (Arc::clone(&state), Arc::clone(&jf));
                tokio::spawn(async move { wait_for_collection(&state, &jf, id).await })
            };
            let found = wait("film");
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            assert!(!found.is_finished());
            let set = ("set".to_string(), "A collection".to_string());
            state
                .lock()
                .unwrap()
                .movie_collections
                .insert("film".into(), set.clone());
            assert_eq!(found.await.unwrap(), Some(set));
            assert_eq!(wait("another").await.unwrap(), None);

            state.lock().unwrap().movie_collections.clear();
            let gone = wait("film");
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            state.lock().unwrap().client = Some(client("b"));
            assert_eq!(gone.await.unwrap(), None);
        });
    }
}
