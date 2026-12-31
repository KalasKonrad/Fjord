// ── fjord-app · browse.rs ────────────────────────────────────────────────────
//   refresh_library_display  the type's list narrowed to one server library (libraries.rs's
//                            view_filter), or Music Assistant's (ma_library/grid.rs), + current sort +
//                            filter + query (albums: the artist too; songs: also the album), then what the
//                            music services have for it → library-display
//                            (preserving identity; empty when there's nothing) +
//                            alpha-offsets; #[track_caller] logs the caller
//   refresh_library_in_place  the same for a change behind the open grid: the focus follows its card
//   build_alpha_offsets      [i32; 27] first flat index for A–Z + # in the display model
//   pseudo_shuffle / SHUFFLE_SEED / reseed_shuffle  deterministic Fisher-Yates; the Shuffle
//                            sort's seed changes only when a sort is applied or a grid opens
//   update_library_filter    set library-query, then refresh_library_display (#[track_caller]); the music
//                            services are asked too (ma_library::grid::search)
//   find_videos              Search's films and shows as cards (signed in to Music Assistant: rows)
//   populate_browse_async    filter all_movies + all_series off the UI thread
//   wire_browse              browse + library-search + sort + jump callbacks (edits at the caret
//                            via text_field.rs); Browse All built once per session
//                            (browse_populated), first build debounced
//   focus_field / leave_field_down / enter_results / first_result_or_field  Search's places: the field,
//                            and below it the list or what was found (AppState.browse-rows)
//   clear_browse_results     on leaving Browse All (from discover's on_nav_selected): rebuild only
//                            after a search, reset the search field focus
//   handle_key               keyboard dispatch for the browse list / sidebar
//   NavStop / next_stop      the sidebar's rows as shown (Home's dashboards and Library's entries
//                            — AppState.library-entries, Grid(i) — always; Library's heading
//                            passed by; Discover only with Seerr enabled) — unit-tested
//   sidebar_nav              sidebar Up/Down: next_stop, then AppState.sidebar-open-nav / -open-grid
//                            (the functions the clicks use) or Search; a grid reached by a quick
//                            step (< QUICK_STEP after the last) only waits (library-waiting)
//   wire_grid_wait / wait_for_grid / open_waiting_grid / cancel_grid_wait  the waiting grid: built
//                            GRID_SETTLE after the cursor stops on it, at once on Right/Enter;
//                            any real open-library or a step off the grids drops the wait
//   wire_play_item           callbacks moved from main() (0.5.0 step 3): play from the Browse list
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::{Cell, RefCell};
use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use slint::{ComponentHandle, Global, Model, ModelRc, Timer, TimerMode, VecModel};
use tracing::debug;

use crate::AppState;
use crate::config::FjordState;
use crate::{CardItem, MainWindow, display_names, ma_library, to_slint_model};

// ── Sort helpers ──────────────────────────────────────────────────────────────

/// The Shuffle sort's seed. Kept until a sort is applied or a library grid opens
/// (reseed_shuffle), so other refreshes — poster batches, typing a search — keep the order.
static SHUFFLE_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(42);

/// A new random order for the Shuffle sort.
pub(crate) fn reseed_shuffle() {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(42);
    SHUFFLE_SEED.store(seed, std::sync::atomic::Ordering::Relaxed);
}

fn pseudo_shuffle(items: &mut [CardItem], seed: u64) {
    let n = items.len();
    if n <= 1 {
        return;
    }
    let mut rng = seed;
    for i in (1..n).rev() {
        rng = rng
            .wrapping_mul(6364136223846793005u64)
            .wrapping_add(1442695040888963407u64);
        let j = (rng >> 33) as usize % (i + 1);
        items.swap(i, j);
    }
}

// Returns a 27-element Vec: index 0=#, 1=A..26=Z.
// Value = flat item index of the first title starting with that letter/symbol; -1 if none.
pub(crate) fn build_alpha_offsets(model: &ModelRc<CardItem>) -> Vec<i32> {
    let mut offsets = vec![-1i32; 27];
    for i in 0..model.row_count() {
        let card = model.row_data(i).unwrap();
        let first = card.title.to_lowercase().chars().next().unwrap_or(' ');
        let bucket: usize = if first.is_ascii_alphabetic() {
            (first as u8 - b'a') as usize + 1 // A=1..Z=26
        } else {
            0 // # = non-alpha/numeric, at top
        };
        if offsets[bucket] < 0 {
            offsets[bucket] = i as i32;
        }
    }
    offsets
}

// ── Core refresh ─────────────────────────────────────────────────────────────

/// Rebuild library-display from current sort/filter/query and update alpha offsets.
/// Must be called on the UI thread.
/// `#[track_caller]`: the diagnostic log below names which of the ~15 call sites triggered a
/// refresh (an intermittent post-open flash is still being traced).
#[track_caller]
pub(crate) fn refresh_library_display(w: &MainWindow) {
    let g = AppState::get(w);
    let nav = g.get_active_nav();
    let sort = g.get_library_sort();
    let fw = g.get_library_filter_unwatched();
    let ff = g.get_library_filter_favorites();
    let query = g.get_library_query().to_string();

    let source: ModelRc<CardItem> = match nav {
        2 => g.get_all_movies(),
        1 => g.get_all_series(),
        3 => g.get_all_collections(),
        4 if g.get_library_music_assistant() => crate::ma_library::grid::cards(&g),
        4 => match g.get_library_music_view() {
            1 => g.get_all_albums(),
            2 => g.get_all_playlists(),
            _ => g.get_all_artists(),
        },
        _ => g.get_all_series(),
    };
    // What the music services have for the search, behind the library's own (ma_library/grid.rs).
    let more: Vec<CardItem> = if g.get_library_music_assistant() && !query.is_empty() && !ff {
        g.get_ma_library_more().iter().collect()
    } else {
        Vec::new()
    };
    g.set_library_more(more.len() as i32);
    if source.row_count() == 0 && more.is_empty() {
        // Nothing loaded yet, or the server has none: an empty grid — never the cards of the grid
        // shown before.
        g.set_library_alpha_offsets(ModelRc::new(VecModel::from(vec![-1i32; 27])));
        if g.get_library_display().row_count() > 0 {
            g.set_library_display(ModelRc::default());
        }
        return;
    }

    let mut items: Vec<CardItem> = (0..source.row_count())
        .filter_map(|i| source.row_data(i))
        .collect();

    // One of the server's libraries (Settings → Interface → Library shows): only its own items —
    // none while their ids load (libraries.rs).
    if let Some(ids) = crate::libraries::view_filter(&g) {
        items.retain(|c| ids.contains(c.id.as_str()));
    }

    // The filters the grid's bar shows: none for Collections, only Favorites for Music.
    if fw && nav != 3 && nav != 4 {
        items.retain(|c| !c.has_played);
    }
    if ff && nav != 3 {
        items.retain(|c| c.is_favorite);
    }

    // Sort
    match sort {
        0 => items.sort_by_key(|a| a.title.as_str().to_lowercase()),
        1 => items.sort_by_key(|b| std::cmp::Reverse(b.title.as_str().to_lowercase())),
        2 => items.sort_by(|a, b| {
            b.year.cmp(&a.year).then(
                a.title
                    .as_str()
                    .to_lowercase()
                    .cmp(&b.title.as_str().to_lowercase()),
            )
        }),
        3 => items.sort_by(|a, b| {
            a.year.cmp(&b.year).then(
                a.title
                    .as_str()
                    .to_lowercase()
                    .cmp(&b.title.as_str().to_lowercase()),
            )
        }),
        4 => pseudo_shuffle(
            &mut items,
            SHUFFLE_SEED.load(std::sync::atomic::Ordering::Relaxed),
        ),
        _ => {}
    }

    // Search query on top of sort
    let mut final_items: Vec<CardItem> = if query.is_empty() {
        items
    } else {
        let q = query.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(q.as_str());
        // An album or a song is found by its artist too, a song also by its album.
        let by = nav == 4 && matches!(g.get_library_music_view(), 1 | 3);
        items
            .into_iter()
            .filter(|c| has(&c.title) || (by && (has(&c.subtitle) || has(&c.album))))
            .collect()
    };
    final_items.extend(more);

    // Applied preserving identity: this runs on every grid open, fetch landing and poster decode,
    // and library-display (what the grid renders) would otherwise flash every card. Only really
    // different content/order (e.g. Shuffle) rebuilds.
    let caller = std::panic::Location::caller();
    tracing::debug!(
        "refresh_library_display[nav={nav} sort={sort}]: applying {} card(s), called from {}:{}",
        final_items.len(),
        caller.file(),
        caller.line()
    );
    let display = crate::apply_cards_preserving_identity(&g.get_library_display(), final_items);

    // Alpha offsets: only meaningful for Name A-Z sort with no active query/filter
    let alpha = if sort == 0 && query.is_empty() && !fw && !ff {
        build_alpha_offsets(&display)
    } else {
        vec![-1i32; 27]
    };

    g.set_library_display(display);
    g.set_library_alpha_offsets(ModelRc::new(VecModel::from(alpha)));
}

/// refresh_library_display for a change behind the open grid: the focus stays on its card, or on
/// one that's there.
#[track_caller]
pub(crate) fn refresh_library_in_place(w: &MainWindow) {
    let g = AppState::get(w);
    let at = g.get_library_focused();
    let focused = g.get_library_display().row_data(at.max(0) as usize);
    refresh_library_display(w);
    let Some(focused) = focused else { return };
    let display = g.get_library_display();
    let kept = crate::context_menu::reanchor_focus(&display, &focused.id);
    let last = (display.row_count() as i32 - 1).max(0);
    g.set_library_focused(kept.map_or(at.clamp(0, last), |i| i as i32));
}

#[track_caller]
fn update_library_filter(ctx: &ma_library::Ctx, w: &MainWindow, query: &str) {
    let caller = std::panic::Location::caller();
    tracing::debug!(
        "update_library_filter: query={query:?}, called from {}:{}",
        caller.file(),
        caller.line()
    );
    AppState::get(w).set_library_query(query.into());
    refresh_library_display(w);
    ma_library::grid::search(ctx);
}

/// Of the films and shows a search finds.
const MOST_VIDEOS: usize = 40;

/// The films and shows with these words in their title, the ones that begin with them first, as cards
/// (AppState.found-videos). Posters that aren't loaded yet — the grids do that when they first open —
/// come once typing pauses.
fn find_videos(ctx: &ma_library::Ctx, w: &MainWindow, query: &str) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    let turn = TURN.fetch_add(1, Ordering::Relaxed) + 1;
    let g = AppState::get(w);
    let words = query.trim().to_lowercase();
    let mut found: Vec<(bool, String, CardItem)> = Vec::new();
    if !words.is_empty() {
        for card in g.get_all_movies().iter().chain(g.get_all_series().iter()) {
            let title = card.title.to_lowercase();
            if title.contains(&words) {
                found.push((!title.starts_with(&words), title, card));
            }
        }
    }
    found.sort_by(|a, b| (a.0, &a.1).cmp(&(b.0, &b.1)));
    found.truncate(MOST_VIDEOS);
    let cards: Vec<CardItem> = found.into_iter().map(|(.., card)| card).collect();
    let bare: Vec<String> = cards
        .iter()
        .filter(|c| !c.has_poster)
        .map(|c| c.id.to_string())
        .collect();
    g.set_found_videos(crate::apply_cards_preserving_identity(
        &g.get_found_videos(),
        cards,
    ));
    if bare.is_empty() {
        return;
    }
    let (client, items) = {
        let s = ctx.state.lock().unwrap();
        let Some(client) = s.client.clone() else {
            return;
        };
        let all = s.all_movies.iter().chain(s.all_series.iter());
        let items: Vec<_> = all.filter(|i| bare.contains(&i.id)).cloned().collect();
        (client, items)
    };
    let ctx = ctx.clone();
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if TURN.load(Ordering::Relaxed) != turn {
            return;
        }
        let posters = crate::poster::fetch_posters_for_delta(&client, &items).await;
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            if !crate::session_current(&ctx.state, &client) {
                return;
            }
            let g = AppState::get(&w);
            let models = [g.get_found_videos(), g.get_all_movies(), g.get_all_series()];
            ma_library::rows::patch(&models, |card| {
                if let Some(pixels) = posters.get(card.id.as_str())
                    && !card.has_poster
                {
                    card.poster = slint::Image::from_rgba8(pixels.clone());
                    card.has_poster = true;
                }
            });
        });
    });
}

/// Nothing found: the films and shows, and the music.
fn clear_found(g: &AppState) {
    g.set_found_videos(ModelRc::default());
    ma_library::search::clear(g);
}

// ── Browse async populate ─────────────────────────────────────────────────────

// Snapshot → tokio task (filter + display_names) → invoke_from_event_loop (set model).
// A generation counter discards results from superseded queries.
fn populate_browse_async(
    ww: slint::Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    query: String,
    generation: Arc<AtomicU64>,
    rt_handle: &tokio::runtime::Handle,
) {
    let my_gen = generation.fetch_add(1, Ordering::Relaxed) + 1;
    let started = std::time::Instant::now();

    let all: Vec<_> = {
        let lock = state.lock().unwrap();
        lock.all_movies
            .iter()
            .chain(lock.all_series.iter())
            .cloned()
            .collect()
    };
    debug!(
        "populate_browse_async: generation={my_gen} starting with {} source item(s) (query={query:?})",
        all.len()
    );

    let is_full_list = query.is_empty();
    rt_handle.spawn(async move {
        let filtered: Vec<_> = if is_full_list {
            all
        } else {
            let q = query.to_lowercase();
            all.into_iter()
                .filter(|i| i.display_name().to_lowercase().contains(&q))
                .collect()
        };
        let names = display_names(&filtered);

        slint::invoke_from_event_loop(move || {
            debug!("populate_browse_async: generation={my_gen} landed after {:.3}s, current_gen={} (stale={})",
                started.elapsed().as_secs_f64(), generation.load(Ordering::Relaxed), generation.load(Ordering::Relaxed) != my_gen);
            if generation.load(Ordering::Relaxed) != my_gen { return; }
            {
                let mut s = state.lock().unwrap();
                s.filtered_items = filtered;
                // Only the unfiltered build marks Browse All as populated for the session (a search
                // result is a transient view).
                if is_full_list { s.browse_populated = true; }
            }
            if let Some(w) = ww.upgrade() {
                AppState::get(&w).set_media_items(to_slint_model(names));
            }
        }).ok();
    });
}

// ── Wire callbacks ────────────────────────────────────────────────────────────

pub(crate) fn wire_browse(
    window: &MainWindow,
    state: Arc<Mutex<FjordState>>,
    rt_handle: tokio::runtime::Handle,
) {
    let browse_gen = Arc::new(AtomicU64::new(0));
    wire_grid_wait(window);

    // ── Browse list: client-side filter over all_movies + all_series ─────────
    {
        let state = Arc::clone(&state);
        let generation = Arc::clone(&browse_gen);
        let rt = rt_handle.clone();
        let ww = window.as_weak();
        AppState::get(window).on_filter_changed(move |query| {
            if let Some(w) = ww.upgrade() {
                let g = AppState::get(&w);
                if g.get_browse_rows() {
                    let ctx = ma_library::Ctx::new(&state, &ww, &rt);
                    find_videos(&ctx, &w, &query);
                    ma_library::search::find(&ctx, &query);
                    return;
                }
                clear_found(&g);
            }
            populate_browse_async(
                ww.clone(),
                Arc::clone(&state),
                query.to_string(),
                Arc::clone(&generation),
                &rt,
            );
        });
    }
    // ── Browse search: keyboard-driven append / backspace / clear ────────────
    {
        let ww = window.as_weak();
        AppState::get(window).on_browse_search_append(move |ch| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let q = crate::text_field::BROWSE_SEARCH.insert(&g, ch.as_str());
            g.invoke_filter_changed(q.as_str().into());
        });
    }
    {
        let ww = window.as_weak();
        AppState::get(window).on_browse_search_backspace(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            if let Some(q) = crate::text_field::BROWSE_SEARCH.backspace(&g) {
                g.invoke_filter_changed(q.as_str().into());
            }
        });
    }
    // Delete key (2026-10-05): the letter after the caret.
    {
        let ww = window.as_weak();
        AppState::get(window).on_browse_search_delete(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            if let Some(q) = crate::text_field::BROWSE_SEARCH.delete(&g) {
                g.invoke_filter_changed(q.as_str().into());
            }
        });
    }
    {
        let state = Arc::clone(&state);
        let generation = Arc::clone(&browse_gen);
        let rt = rt_handle.clone();
        let ww = window.as_weak();
        AppState::get(window).on_browse_search_clear(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            // Only a search in the list left just what it found there.
            let searched = !g.get_browse_query().is_empty() && !g.get_browse_rows();
            g.set_browse_query("".into());
            g.set_current_item(-1);
            clear_found(&g);
            // Built once per session (until a WS LibraryChanged invalidates it, see ws.rs):
            // media_items already holds the list, so arriving again rebuilds nothing (like
            // discover_landing_fetched) — unless a search left only what it found there.
            {
                let mut s = state.lock().unwrap();
                if searched {
                    s.browse_populated = false;
                }
                if s.browse_populated {
                    return;
                }
            }
            // Debounced: this fires whenever the sidebar cursor lands on Browse All, also when just
            // passing through. Rebuilding the ~800-item list model lands on the UI thread and
            // stuttered the next key's transition; waiting for the cursor to settle means a
            // pass-through never starts it. Only the first arrival per session gets here (see the
            // check above).
            let ww2 = ww.clone();
            let state2 = Arc::clone(&state);
            let gen2 = Arc::clone(&generation);
            let rt2 = rt.clone();
            rt.spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                // ww.upgrade() only succeeds on the Slint UI thread (silently
                // returns None otherwise, per this codebase's own documented
                // history) — the settle check and the populate_browse_async
                // call both have to happen inside invoke_from_event_loop, not
                // out here on the Tokio worker thread.
                let _ = slint::invoke_from_event_loop(move || {
                    let Some(w) = ww2.upgrade() else { return };
                    let g = AppState::get(&w);
                    if g.get_active_nav() != 5 || !g.get_show_browse() {
                        return;
                    }
                    populate_browse_async(ww2, state2, String::new(), gen2, &rt2);
                });
            });
        });
    }
    // ── Library grid: client-side filter over loaded movies/series ───────────
    let ctx = ma_library::Ctx::new(&state, &window.as_weak(), &rt_handle);
    {
        let ctx = ctx.clone();
        AppState::get(window).on_library_activate(move |i| {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            let Ok(at) = usize::try_from(i) else { return };
            let Some(card) = g.get_library_display().row_data(at) else {
                return;
            };
            match ma_library::uri(&card.id) {
                Some(address) => ma_library::play::library_press(&ctx, &g, at, address),
                // The item's page by its type (open_item.rs) — a BoxSet opens the collection.
                None => g.invoke_open_detail(card.id, card.item_type),
            }
        });
    }
    {
        let ctx = ctx.clone();
        AppState::get(window).on_library_search_append(move |ch| {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            let q = crate::text_field::LIBRARY_SEARCH.insert(&AppState::get(&w), ch.as_str());
            update_library_filter(&ctx, &w, &q);
        });
    }
    {
        let ctx = ctx.clone();
        AppState::get(window).on_library_search_backspace(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            if let Some(q) = crate::text_field::LIBRARY_SEARCH.backspace(&AppState::get(&w)) {
                update_library_filter(&ctx, &w, &q);
            }
        });
    }
    // Delete key (2026-10-05): the letter after the caret.
    {
        let ctx = ctx.clone();
        AppState::get(window).on_library_search_delete(move || {
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            if let Some(q) = crate::text_field::LIBRARY_SEARCH.delete(&AppState::get(&w)) {
                update_library_filter(&ctx, &w, &q);
            }
        });
    }
    AppState::get(window).on_library_search_clear(move || {
        let Some(w) = ctx.window.upgrade() else {
            return;
        };
        update_library_filter(&ctx, &w, "");
    });
    // ── Library sort: apply new sort/filter, persist to Config ───────────────
    {
        let state = Arc::clone(&state);
        let ww = window.as_weak();
        AppState::get(window).on_library_sort_apply(move |sort, fw, ff| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let nav = g.get_active_nav();
            reseed_shuffle();
            g.set_library_sort(sort);
            g.set_library_filter_unwatched(fw);
            g.set_library_filter_favorites(ff);
            g.set_library_focused(0);
            g.set_library_focused_row(0);
            let cfg = {
                let mut s = state.lock().unwrap();
                let cp = s.config.active_mut();
                match nav {
                    2 => cp.library_movies_sort = sort.clamp(0, 4) as u8,
                    1 => cp.library_series_sort = sort.clamp(0, 4) as u8,
                    3 => cp.library_collections_sort = sort.clamp(0, 4) as u8,
                    4 => *cp.music_sort_mut(g.get_library_music_view()) = sort.clamp(0, 4) as u8,
                    _ => {}
                }
                s.config.clone()
            };
            crate::config::save_config(&cfg);
            refresh_library_display(&w);
        });
    }
    // ── Library alpha-jump: set focused card to first item for that letter ────
    {
        let ww = window.as_weak();
        AppState::get(window).on_library_jump_to_letter(move |letter_idx| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let cols = g.get_library_columns();
            let offsets = g.get_library_alpha_offsets();
            if let Some(flat_idx) = offsets.row_data(letter_idx as usize)
                && flat_idx >= 0
            {
                g.set_library_focused(flat_idx);
                g.set_library_focused_row(flat_idx / cols);
            }
        });
    }
    // ── Library grid scroll: update scrubber cursor to reflect visible letter ─
    {
        let ww = window.as_weak();
        AppState::get(window).on_library_grid_scrolled(move |top_card| {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let offsets = g.get_library_alpha_offsets();
            let mut letter = 0i32;
            for i in 0..27usize {
                if let Some(off) = offsets.row_data(i)
                    && off >= 0
                    && off <= top_card
                {
                    letter = i as i32;
                }
            }
            g.set_library_scrubber_cursor(letter);
        });
    }
    // Nav-selected clearing lives in `clear_browse_results` below, called
    // from `discover::wire_discover`'s own `on_nav_selected` registration —
    // see that function's doc comment for why a second registration here
    // would just be silently overwritten rather than adding a second listener.
}

// Clear browse results on nav change (skipped for nav 5 — browse is opening). Called from
// discover's on_nav_selected handler: a Slint callback has one handler, so a second
// registration would replace the first.
pub(crate) fn clear_browse_results(state: &Arc<Mutex<FjordState>>, g: &AppState, nav: i32) {
    if nav == 5 {
        return;
    }
    // Leave media-items/filtered_items alone in the common case: the full list is built only
    // once per session (browse_populated), so wiping it here left Browse All empty on every
    // later visit. Only after leaving mid-search, rebuild the full list synchronously (cheap)
    // from all_movies/all_series — the query resets to "" below and a filtered subset would
    // stay.
    if !g.get_browse_query().is_empty() && !g.get_browse_rows() {
        let mut s = state.lock().unwrap();
        let all: Vec<_> = s
            .all_movies
            .iter()
            .chain(s.all_series.iter())
            .cloned()
            .collect();
        let names = display_names(&all);
        s.filtered_items = all;
        drop(s);
        g.set_media_items(to_slint_model(names));
    }
    g.set_current_item(-1);
    g.set_browse_query("".into());
    // Reset browse-header-focused on every way of leaving Browse All (mouse or keys): a stale
    // true made keys.rs's raw-key pre-dispatch send arrows to handle_browse_search on the next
    // visit, so Up/Left/Right did nothing.
    g.set_browse_header_focused(false);
    clear_found(g);
}

// ── Keyboard dispatch ─────────────────────────────────────────────────────────
// Search, top to bottom: the field, then the list, or the rows of what was found (keys/mod.rs gives
// those to dispatch_dashboard).

/// Also Up from the first result.
pub(crate) fn focus_field(g: &AppState) {
    g.set_current_item(-1);
    g.set_focused_section(-1);
    g.set_browse_header_focused(true);
}

/// Into the first result; false when there is none.
fn enter_results(g: &AppState) -> bool {
    if g.get_browse_rows() {
        let first = g.invoke_find_first_section();
        if first < 0 || g.invoke_section_len(first) == 0 {
            return false;
        }
        g.set_focused_section(first);
        g.set_focused_card(0);
    } else {
        if g.get_media_items().row_count() == 0 {
            return false;
        }
        g.set_current_item(0);
    }
    g.set_browse_header_focused(false);
    true
}

/// The row the keys were in is gone.
pub(crate) fn first_result_or_field(g: &AppState) {
    if !enter_results(g) {
        focus_field(g);
    }
}

/// Down from the search field; the keys are the sidebar's when there's nothing below it.
pub(crate) fn leave_field_down(g: &AppState) {
    g.set_browse_header_focused(false);
    enter_results(g);
}

pub(crate) fn handle_key(action: &crate::keys::Action, g: &AppState) -> bool {
    use crate::keys::Action;
    let ci = g.get_current_item();
    debug!(
        "browse::handle_key: action={action:?} current_item={ci} media_items_len={} active_nav={}",
        g.get_media_items().row_count(),
        g.get_active_nav()
    );
    match action {
        Action::Back => {
            g.invoke_browse_close();
            g.invoke_refocus();
            true
        }
        Action::SearchJump if ci >= 0 || g.get_focused_section() >= 0 => {
            focus_field(g);
            true
        }
        Action::Confirm | Action::Right if ci < 0 => {
            // Nothing below yet: there's something to type first.
            if !enter_results(g) {
                focus_field(g);
            }
            true
        }
        Action::Up if ci < 0 => {
            sidebar_nav(g, -1);
            true
        }
        Action::Down if ci < 0 => {
            sidebar_nav(g, 1);
            true
        }
        Action::Up if ci >= 0 => {
            if ci > 0 {
                g.set_current_item(ci - 1);
            } else {
                focus_field(g);
            }
            true
        }
        Action::Down if ci >= 0 => {
            if ci < g.get_media_items().row_count() as i32 - 1 {
                g.set_current_item(ci + 1);
                true
            } else {
                false // at last item — let focus_bar_on_down handle it
            }
        }
        Action::Left if ci >= 0 => {
            g.set_current_item(-1);
            true
        }
        Action::Confirm if ci >= 0 => {
            g.invoke_play_item(ci);
            true
        }
        Action::OpenContextMenu if ci >= 0 => {
            g.invoke_open_context_menu_browse(ci);
            true
        }
        _ => false,
    }
}

/// A place the sidebar cursor can be — the rows layout.slint draws. Home's dashboards and Library's
/// entries (AppState.library-entries: Fjord's four types or the server's libraries) are always
/// shown; Library's heading is not a place of its own (the cursor goes from Music's dashboard
/// straight to the first entry and back).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NavStop {
    Home,
    /// A dashboard, nav 1–4.
    Dashboard(i32),
    /// Library entry `i` (0-based): its grid — show-library + library-entry.
    Grid(i32),
    Search,
    Discover,
    Profile,
    Settings,
    Quit,
}

impl NavStop {
    /// Where the cursor is, from active-nav, show-library and library-entry.
    pub(crate) fn current(nav: i32, show_library: bool, entry: i32) -> Self {
        match nav {
            1..=4 if show_library => Self::Grid(entry.max(0)),
            1..=4 => Self::Dashboard(nav),
            5 => Self::Search,
            6 => Self::Discover,
            7 => Self::Profile,
            10 => Self::Settings,
            11 => Self::Quit,
            _ => Self::Home,
        }
    }

    /// Its active-nav; None for a Library entry (its nav is the entry's).
    pub(crate) fn nav(self) -> Option<i32> {
        Some(match self {
            Self::Home => 0,
            Self::Dashboard(n) => n,
            Self::Grid(_) => return None,
            Self::Search => 5,
            Self::Discover => 6,
            Self::Profile => 7,
            Self::Settings => 10,
            Self::Quit => 11,
        })
    }
}

/// The sidebar's rows the cursor can stop on, top to bottom (Discover only with Seerr enabled — a
/// hidden tab can't take the cursor).
fn visible_stops(seerr_on: bool, entries: usize) -> Vec<NavStop> {
    let mut rows = vec![NavStop::Home];
    rows.extend((1..=4).map(NavStop::Dashboard));
    rows.extend((0..entries as i32).map(NavStop::Grid));
    rows.push(NavStop::Search);
    if seerr_on {
        rows.push(NavStop::Discover);
    }
    rows.extend([NavStop::Profile, NavStop::Settings, NavStop::Quit]);
    rows
}

/// The row above (`dir` < 0) or below `at`, wrapping at the ends.
pub(crate) fn next_stop(at: NavStop, dir: i32, seerr_on: bool, entries: usize) -> NavStop {
    let rows = visible_stops(seerr_on, entries);
    let at_row = rows.iter().position(|r| *r == at).unwrap_or(0) as i32;
    rows[(at_row + dir.signum()).rem_euclid(rows.len() as i32) as usize]
}

/// Sidebar Up/Down: moves to the next row (next_stop) and opens it — a dashboard or page through
/// AppState.sidebar-open-nav, a library grid through sidebar-open-grid (shown at once, the keys
/// stay here), Search like before.
pub(crate) fn sidebar_nav(g: &AppState, dir: i32) {
    let now = Instant::now();
    let quick = LAST_STEP
        .with(|last| last.replace(Some(now)))
        .is_some_and(|t| now.duration_since(t) < QUICK_STEP);
    let at = NavStop::current(
        g.get_active_nav(),
        g.get_show_library(),
        g.get_library_entry(),
    );
    g.set_show_library(false);
    g.set_library_sidebar_focused(false);
    g.set_show_browse(false);
    g.set_settings_section("".into());
    g.set_settings_focused("".into());
    g.set_settings_dropdown_open(false);
    g.set_keybinding_focused(-1);

    // Up from the topmost sidebar item: focus the mini-player bar when it is visible.
    if dir < 0 && at == NavStop::Home && g.get_has_background_player() && !g.get_is_playing() {
        g.set_float_card_focused(0);
        return;
    }

    let seerr_on = g.get_settings_seerr_enabled();
    let next = next_stop(at, dir, seerr_on, g.get_library_entries().row_count());
    debug!(
        "sidebar_nav: dir={dir} {at:?} -> {next:?} seerr_on={seerr_on} current_item={}",
        g.get_current_item()
    );
    match next {
        // Passing through: the grid shows its name now and its cards once the cursor stops.
        NavStop::Grid(i) if quick => {
            g.invoke_sidebar_select_grid(i);
            g.set_library_waiting(true);
            wait_for_grid(i);
        }
        NavStop::Grid(i) => g.invoke_sidebar_open_grid(i),
        NavStop::Search => {
            cancel_grid_wait(g);
            g.set_active_nav(5);
            g.set_show_browse(true);
            g.invoke_browse_search_clear();
            g.invoke_nav_selected(5);
        }
        stop => {
            cancel_grid_wait(g);
            g.invoke_sidebar_open_nav(stop.nav().unwrap_or(0));
        }
    }
}

// ── The waiting grid ──────────────────────────────────────────────────────
// A grid builds a card for every item (619 for a big film library): 50–105 ms frames on the HTPC
// per switch. Passing over the Library's entries with quick presses or a held key would build
// each one; now only the one the cursor stops on is.

/// Sidebar steps closer together than this are the cursor passing through.
const QUICK_STEP: Duration = Duration::from_millis(300);
/// How long a grid reached by a quick step waits before it's built; each step restarts it.
const GRID_SETTLE: Duration = Duration::from_millis(180);

struct GridWait {
    timer: Timer,
    window: slint::Weak<MainWindow>,
    /// The Library entry whose grid waits to be built, -1 for none.
    entry: Cell<i32>,
}

thread_local! {
    static LAST_STEP: Cell<Option<Instant>> = const { Cell::new(None) };
    static GRID_WAIT: RefCell<Option<GridWait>> = const { RefCell::new(None) };
}

/// Gives the waiting grid's timer the window (from wire_browse; tests call it themselves).
pub(crate) fn wire_grid_wait(window: &MainWindow) {
    GRID_WAIT.with(|gw| {
        *gw.borrow_mut() = Some(GridWait {
            timer: Timer::default(),
            window: window.as_weak(),
            entry: Cell::new(-1),
        });
    });
}

/// (Re)starts the wait for Library entry `entry`'s grid.
fn wait_for_grid(entry: i32) {
    GRID_WAIT.with(|gw| {
        let gw = gw.borrow();
        let Some(gw) = gw.as_ref() else { return };
        gw.entry.set(entry);
        let ww = gw.window.clone();
        gw.timer.start(TimerMode::SingleShot, GRID_SETTLE, move || {
            if let Some(w) = ww.upgrade() {
                open_waiting_grid(&AppState::get(&w));
            }
        });
    });
}

/// Builds the waiting grid now (its timer ran out, or Right/Enter/search went into it) if the
/// cursor is still on it; nothing when no grid waits.
pub(crate) fn open_waiting_grid(g: &AppState) {
    let entry = take_waiting_grid();
    if entry < 0 {
        return;
    }
    g.set_library_waiting(false);
    if g.get_show_library() && g.get_library_entry() == entry {
        let nav = g.get_active_nav();
        debug!("sidebar: the cursor stopped on Library entry {entry} (grid {nav}) — building it");
        g.invoke_open_library(nav);
    }
}

/// Drops the wait: a real open-library, a step off the grids, a sign-out.
pub(crate) fn cancel_grid_wait(g: &AppState) {
    take_waiting_grid();
    g.set_library_waiting(false);
}

fn take_waiting_grid() -> i32 {
    GRID_WAIT.with(|gw| {
        gw.borrow().as_ref().map_or(-1, |gw| {
            gw.timer.stop();
            gw.entry.replace(-1)
        })
    })
}

/// The next sidebar step counts as a single press, whenever it comes.
#[cfg(test)]
pub(crate) fn forget_last_step() {
    LAST_STEP.with(|last| last.set(None));
}

// ── wire_play_item (moved from main(), 0.5.0 step 3) ─────────────────────
/// Wires play from the Browse list: play_item.
pub(crate) fn wire_play_item(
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
    // ── play from browse list ─────────────────────────────────────────────────
    {
        let state = Arc::clone(&state);
        let video2 = Arc::clone(&video);
        let window_weak = window.as_weak();
        let rt_handle = rt.handle().clone();

        AppState::get(&window).on_play_item(move |idx| {
            let s = state.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let Some(item) = s.filtered_items.get(idx as usize) else {
                return;
            };
            let item_id = item.id.clone();
            let item_title = item.display_name();
            if item.item_type == "Series" {
                let state2 = state.clone();
                let ww2 = window_weak.clone();
                let rt_handle2 = rt_handle.clone();
                drop(s);
                open_series_screen(item_id, state2, ww2, rt_handle2);
                return;
            }
            let play_url = client.direct_play_url(&item_id);
            let mut config = s.player_config();
            let item_type = item.item_type.clone();
            let series_id = item.series_id.clone();
            drop(s);
            let video2b = Arc::clone(&video2);
            let ww2 = window_weak.clone();
            let rth2 = rt_handle.clone();
            let state2b = Arc::clone(&state);
            rt_handle.spawn(async move {
                let detail = client.get_item_with_position(&item_id).await.ok();
                let video_info = detail.as_ref().and_then(|i| i.video_stream_info());
                config.start_position_secs = detail.and_then(|i| i.resume_position_secs());
                let _ = slint::invoke_from_event_loop(move || {
                    start_playback(
                        play_url, item_id, &item_type, item_title, config, client, series_id, None,
                        &video2b, &ww2, &rth2, &state2b, video_info,
                    );
                });
            });
        });
    }
}

#[cfg(test)]
mod sidebar_tests {
    use super::{NavStop, next_stop};
    use NavStop::*;

    /// Up/Down follow the rows as shown: both groups' entries always, Library's heading passed by,
    /// Discover only with Seerr, wrapping at the ends.
    #[test]
    fn the_sidebar_moves_through_the_rows_it_shows() {
        let down = |at| next_stop(at, 1, true, 4);
        let up = |at| next_stop(at, -1, true, 4);
        assert_eq!(down(Home), Dashboard(1));
        assert_eq!(down(Dashboard(1)), Dashboard(2));
        assert_eq!(down(Dashboard(4)), Grid(0));
        assert_eq!(down(Grid(0)), Grid(1));
        assert_eq!(down(Grid(3)), Search);
        assert_eq!(down(Search), Discover);
        assert_eq!(down(Discover), Profile);
        assert_eq!(down(Profile), Settings);
        assert_eq!(down(Settings), Quit);
        assert_eq!(down(Quit), Home);

        assert_eq!(up(Home), Quit);
        assert_eq!(up(Dashboard(1)), Home);
        assert_eq!(up(Dashboard(2)), Dashboard(1));
        assert_eq!(up(Grid(0)), Dashboard(4));
        assert_eq!(up(Grid(1)), Grid(0));
        assert_eq!(up(Search), Grid(3));
        assert_eq!(up(Discover), Search);
        assert_eq!(up(Profile), Discover);

        // Without Seerr there's no Discover row.
        assert_eq!(next_stop(Search, 1, false, 4), Profile);
        assert_eq!(next_stop(Profile, -1, false, 4), Search);
        assert_eq!(next_stop(Settings, -1, false, 4), Profile);
        assert_eq!(next_stop(Quit, 1, false, 4), Home);

        // The server's libraries: as many entries as it has; none, and Music's dashboard is next
        // to Search.
        assert_eq!(next_stop(Grid(5), 1, true, 6), Search);
        assert_eq!(next_stop(Search, -1, true, 6), Grid(5));
        assert_eq!(next_stop(Dashboard(4), 1, true, 0), Search);
        assert_eq!(next_stop(Search, -1, true, 0), Dashboard(4));
    }

    #[test]
    fn the_cursor_position_comes_from_the_nav_and_the_grid_flag() {
        assert_eq!(NavStop::current(0, false, -1), Home);
        assert_eq!(NavStop::current(2, false, 1), Dashboard(2));
        assert_eq!(NavStop::current(2, true, 1), Grid(1));
        assert_eq!(
            NavStop::current(2, true, 5),
            Grid(5),
            "a second film library"
        );
        assert_eq!(NavStop::current(5, false, -1), Search);
        assert_eq!(NavStop::current(10, false, -1), Settings);
        assert_eq!(Grid(2).nav(), None);
        for stop in [
            Home,
            Dashboard(3),
            Search,
            Discover,
            Profile,
            Settings,
            Quit,
        ] {
            assert_eq!(NavStop::current(stop.nav().unwrap(), false, -1), stop);
        }
    }
}
