// ── fjord-app · discover/search.rs ──────────────────────────────────────────
//   DISCOVER_AUTOFILL_ROWS / _PAGES, allow_autofill / maybe_autofill_grid  load more pages until the
//                              grid looks full, at most so many in a row (a narrow filter)
//   Carry / show_in_grid       discover-results from metas (search, filters, filtered browse): the
//                              old cards hand on their posters or themselves; a longer list grows in
//                              place
//   mark_card / mark_grid_cards  a card's request + watchlist state from the session's caches; again
//                              for the whole grid when a cache lands after the cards
//   PosterJob / poster_jobs / fetch_and_patch_posters / set_poster  the posters a list still needs,
//                              fetched a few at a time and set by id (a filter moves the rows)
//   SearchPage / commit_search_page  a page of results into FjordState + the grid (through the
//                              filters); fill_search_grid autofills and keeps the spinner on while an
//                              empty grid still loads
//   refilter_search            the grid again after a filter change
//   spawn_discover_search      debounced (300 ms), generation-guarded search (page 1): text cards at
//                              once, posters patched as they arrive; cleared with filters on → the
//                              filtered browse
//   spawn_discover_search_more next page — via discover-load-more (Down at the grid's last row);
//                              no-op without a next page / while busy
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use super::*;

// ── Autofill ─────────────────────────────────────────────────────────────────

/// Rough row count for "the grid looks full" — a fixed estimate, not a viewport
/// computation (that needs a new geometry property from `MainWindow::sync_layout()`).
/// One TMDB page (~20 results, fewer without people) often doesn't fill the window,
/// so without autofill nearly every search needed a load-more.
const DISCOVER_AUTOFILL_ROWS: i32 = 6;

/// Pages the autofill loads in a row at most: with a narrow filter the grid can stay short through
/// a common word's hundreds of pages.
const DISCOVER_AUTOFILL_PAGES: u32 = 10;

thread_local! {
    /// Pages the autofill may still load (UI thread only).
    static AUTOFILL_LEFT: Cell<u32> = const { Cell::new(0) };
}

/// A new list, a changed filter or Down at the last row: the autofill may load pages again.
pub(crate) fn allow_autofill() {
    AUTOFILL_LEFT.set(DISCOVER_AUTOFILL_PAGES);
}

/// Called on the UI thread right after `discover-results` was set. If the grid still has fewer
/// rows than `DISCOVER_AUTOFILL_ROWS` would need, fires the same `discover-load-more` callback as
/// Down at the last row — its guards (no next page / already loading) make this safe to call
/// unconditionally. Each page's own commit re-checks, so it goes on until the grid is full, the
/// pages run out or `DISCOVER_AUTOFILL_PAGES` were loaded.
pub(crate) fn maybe_autofill_grid(g: &AppState) {
    let cols = g.get_library_cols().max(1);
    let target = cols * DISCOVER_AUTOFILL_ROWS;
    let left = AUTOFILL_LEFT.get();
    if left > 0 && (g.get_discover_results().row_count() as i32) < target {
        AUTOFILL_LEFT.set(left - 1);
        g.invoke_discover_load_more();
    }
}

// ── The grid ─────────────────────────────────────────────────────────────────

/// What the grid's old cards hand on to the same titles' new ones.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Carry {
    /// A new answer from the server: only the decoded poster.
    Poster,
    /// The same answers arranged anew: the whole card, with what changed on it since (a request
    /// made, the watchlist star).
    Card,
}

/// A TMDB id is only unique per type: a film and a show can share one.
fn card_key(c: &CardItem) -> (String, String) {
    (c.id.to_string(), c.item_type.to_string())
}

/// Shows `items` in `discover-results` (UI thread).
pub(crate) fn show_in_grid(
    state: &Arc<Mutex<FjordState>>,
    g: &AppState,
    items: &[FilteredRowItem],
    carry: Carry,
) {
    let old = g.get_discover_results();
    let old_cards: HashMap<(String, String), CardItem> =
        old.iter().map(|c| (card_key(&c), c)).collect();
    let mut cards: Vec<CardItem> = items
        .iter()
        .map(|(m, _)| {
            let mut card = m.clone().into_card_item();
            match old_cards.get(&card_key(&card)) {
                Some(c) if carry == Carry::Card => card = c.clone(),
                Some(c) => {
                    card.poster = c.poster.clone();
                    card.has_poster = c.has_poster;
                }
                None => {}
            }
            card
        })
        .collect();
    {
        let s = state.lock().unwrap();
        cards.iter_mut().for_each(|c| mark_card(&s, c));
    }
    // The same cards with more after them (a further page): the model grows in place — a new one
    // re-creates every card already on screen.
    let shown = old.row_count();
    if (1..cards.len()).contains(&shown)
        && old
            .iter()
            .zip(&cards)
            .all(|(a, b)| a.id == b.id && a.item_type == b.item_type)
        && let Some(vm) = old.as_any().downcast_ref::<VecModel<CardItem>>()
    {
        let more = cards.split_off(shown);
        crate::apply_cards_preserving_identity(&old, cards);
        vm.extend(more);
        return;
    }
    // Consecutive keystrokes often return the same results in the same order: no new model then.
    g.set_discover_results(crate::apply_cards_preserving_identity(&old, cards));
}

/// A card's request (Edit/Cancel instead of Request in its menu) and watchlist star, from the
/// session's caches. The one with the requests holds the newest only: one it doesn't know takes
/// nothing off the card.
fn mark_card(s: &FjordState, card: &mut CardItem) {
    let item_type = if card.item_type == "DiscoverMovie" {
        "DiscoverMovie"
    } else {
        "DiscoverTv"
    };
    let key = (item_type, card.id.to_string());
    if let Some(k) = s.discover_known_requests.get(&key) {
        card.request_id = k.request_id.as_str().into();
        card.request_pending = k.pending;
        card.request_mine = k.mine;
    }
    card.on_watchlist = s.discover_watchlist_ids.contains(&key);
}

/// The caches `mark_card` reads were just filled: with filters saved from last time, the grid's
/// cards can be there first (UI thread).
pub(crate) fn mark_grid_cards(state: &Arc<Mutex<FjordState>>, g: &AppState) {
    let model = g.get_discover_results();
    let changed: Vec<(usize, CardItem)> = {
        let s = state.lock().unwrap();
        model
            .iter()
            .enumerate()
            .filter_map(|(i, old)| {
                let mut card = old.clone();
                mark_card(&s, &mut card);
                (card != old).then_some((i, card))
            })
            .collect()
    };
    for (i, card) in changed {
        model.set_row_data(i, card);
    }
}

// ── Posters ──────────────────────────────────────────────────────────────────

/// A poster to fetch for a card in `discover-results`.
pub(crate) struct PosterJob {
    item_type: &'static str,
    id: String,
    path: String,
}

/// The posters to fetch for `items`: of those in the grid, the ones without a picture (UI thread).
pub(crate) fn poster_jobs(g: &AppState, items: &[FilteredRowItem]) -> Vec<PosterJob> {
    let without: HashSet<(String, String)> = g
        .get_discover_results()
        .iter()
        .filter(|c| !c.has_poster)
        .map(|c| card_key(&c))
        .collect();
    items
        .iter()
        .filter(|(m, _)| without.contains(&(m.id.clone(), m.item_type.to_string())))
        .filter_map(|(m, path)| {
            Some(PosterJob {
                item_type: m.item_type,
                id: m.id.clone(),
                path: path.clone()?,
            })
        })
        .collect()
}

/// Bounded-concurrency TMDB poster fetch + in-place patch into `discover-results`, for the search
/// and the filtered browse.
pub(crate) async fn fetch_and_patch_posters(
    ww: Weak<MainWindow>,
    generation: Arc<AtomicU64>,
    my_gen: u64,
    jobs: Vec<PosterJob>,
) {
    if jobs.is_empty() {
        return;
    }
    let Ok(http) = reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .build()
    else {
        return;
    };
    let sem = Arc::new(tokio::sync::Semaphore::new(8));
    let mut set = tokio::task::JoinSet::new();
    for job in jobs {
        let http = http.clone();
        let sem = Arc::clone(&sem);
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let cache_key = format!(
                "{}-{}",
                if job.item_type == "DiscoverMovie" {
                    "movie"
                } else {
                    "tv"
                },
                job.id
            );
            let bytes = fetch_tmdb_image(&http, TMDB_POSTER_BASE, &job.path, &cache_key).await?;
            let buf = decode_poster_buffer(&bytes)?;
            Some((job, buf))
        });
    }
    // Commit each poster the moment it arrives (no batching): the "flashing" while posters
    // trickle in came from MediaCard's per-poster fade (removed in widgets.slint), not from
    // the commits — `set_row_data(idx, …)` is a single-row patch.
    while let Some(res) = set.join_next().await {
        let Ok(Some((job, buf))) = res else {
            continue;
        };
        if generation.load(Ordering::SeqCst) != my_gen {
            break; // a newer search superseded this one
        }
        let ww2 = ww.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ww2.upgrade() else { return };
            set_poster(
                &AppState::get(&w),
                &job.id,
                job.item_type,
                &slint::Image::from_rgba8(buf),
            );
        });
    }
}

/// Sets a poster on its card, wherever the filters and the sort order have put it by now. (TMDB's
/// pages can overlap: a title listed twice gets it twice.)
fn set_poster(g: &AppState, id: &str, item_type: &str, poster: &slint::Image) {
    let model = g.get_discover_results();
    for i in 0..model.row_count() {
        if let Some(mut card) = model.row_data(i)
            && card.id.as_str() == id
            && card.item_type.as_str() == item_type
        {
            card.poster = poster.clone();
            card.has_poster = true;
            model.set_row_data(i, card);
        }
    }
}

// ── Search ───────────────────────────────────────────────────────────────────

/// One page of the server's answer.
struct SearchPage {
    number: u32,
    total_pages: u32,
    items: Vec<FilteredRowItem>,
}

/// Puts a page of results in the grid, through the filters (UI thread; the caller has checked the
/// generation). Page 1 starts a new list. Returns the posters to fetch.
fn commit_search_page(
    state: &Arc<Mutex<FjordState>>,
    g: &AppState,
    page: SearchPage,
) -> Vec<PosterJob> {
    let first = page.number == 1;
    {
        let mut s = state.lock().unwrap();
        s.discover_search_page = page.number;
        s.discover_search_total_pages = page.total_pages;
        s.discover_search_loading_more = false;
        if first {
            s.discover_search_metas.clear();
        }
        s.discover_search_metas.extend(page.items.iter().cloned());
    }
    show_search_results(state, g, if first { Carry::Poster } else { Carry::Card });
    if first {
        g.set_discover_focused(0);
        g.set_discover_focused_row(0);
        allow_autofill();
    }
    let jobs = poster_jobs(g, &page.items);
    fill_search_grid(state, g);
    jobs
}

/// The grid again after a filter pill changed, from the results already fetched (UI thread): from
/// the top, like a filtered browse. Returns the posters to fetch: a card a filter had hidden comes
/// back without its picture.
pub(crate) fn refilter_search(state: &Arc<Mutex<FjordState>>, g: &AppState) -> Vec<PosterJob> {
    show_search_results(state, g, Carry::Card);
    g.set_discover_focused(0);
    g.set_discover_focused_row(0);
    let jobs = poster_jobs(g, &state.lock().unwrap().discover_search_metas);
    // A search still on its way keeps its spinner.
    let searching = g.get_discover_searching();
    allow_autofill();
    fill_search_grid(state, g);
    if searching {
        g.set_discover_searching(true);
    }
    jobs
}

/// The fetched results the filters let through, in the grid.
fn show_search_results(state: &Arc<Mutex<FjordState>>, g: &AppState, carry: Carry) {
    let (shown, fetched) = {
        let s = state.lock().unwrap();
        (filtered_search_results(&s), s.discover_search_metas.len())
    };
    debug!(
        "seerr: search grid: {} of {fetched} result(s) fit the filters",
        shown.len()
    );
    show_in_grid(state, g, &shown, carry);
}

/// Loads more pages while the grid is short. While it's still empty the spinner stays on: "No
/// results" only once no further page is coming.
fn fill_search_grid(state: &Arc<Mutex<FjordState>>, g: &AppState) {
    maybe_autofill_grid(g);
    let more = state.lock().unwrap().discover_search_loading_more;
    g.set_discover_searching(more && g.get_discover_results().row_count() == 0);
}

pub(crate) fn spawn_discover_search(
    ww: Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    query: String,
    generation: Arc<AtomicU64>,
    rt: &tokio::runtime::Handle,
) {
    let my_gen = generation.fetch_add(1, Ordering::SeqCst) + 1;
    // No page to add to until this search's first one is in: Down at the last row or the autofill
    // would add the new query's next page to the old results.
    let filters_active = {
        let mut s = state.lock().unwrap();
        s.discover_search_page = 0;
        s.discover_search_total_pages = 0;
        s.discover_search_loading_more = false;
        discover_filters_active(s.config.active())
    };

    if query.trim().is_empty() {
        state.lock().unwrap().discover_search_metas.clear();
        let ww2 = ww.clone();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(w) = ww2.upgrade() {
                let g = AppState::get(&w);
                g.set_discover_results(ModelRc::new(VecModel::from(Vec::<CardItem>::new())));
                g.set_discover_searching(false);
            }
        });
        // Without a query the filters stand for themselves (else: the landing rows).
        if query.is_empty() && filters_active {
            spawn_discover_filtered_browse(ww, state, generation, rt);
        }
        return;
    }

    let Some(client) = state.lock().unwrap().seerr_client.clone() else {
        // A search with no client looked exactly like "no results" — log it.
        warn!("seerr: search dispatched with no seerr_client set — not connected?");
        show_toast(
            ww,
            "Not connected to Seerr — check Settings → Integrations".into(),
        );
        return;
    };

    // Set searching=true NOW, before the 300 ms debounce: otherwise the "No results for
    // X" empty state (gated on !discover-searching) showed during the debounce, replacing
    // the landing rows on the first keystroke. A superseded task never touches the flag;
    // only the winning task's commit or error clears it.
    let ww_searching = ww.clone();
    let _ = slint::invoke_from_event_loop(move || {
        if let Some(w) = ww_searching.upgrade() {
            AppState::get(&w).set_discover_searching(true);
        }
    });

    rt.spawn(async move {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if generation.load(Ordering::SeqCst) != my_gen {
            return; // superseded by a newer keystroke before the debounce elapsed
        }
        debug!("seerr: searching for {query:?}");
        fetch_search_page(ww, state, client, query, 1, generation, my_gen).await;
    });
}

/// Fetches the next page of the *current* search and adds it to the grid (a common word has
/// hundreds). Fired by Down at the grid's last row and by the autofill, through the
/// `discover-load-more` callback: `keys.rs::handle_key` holds no `state`/`rt`. Does nothing —
/// no error, no toast — when there's no next page, one is already on its way, or no search has
/// landed yet: all normal on any Down press.
pub(crate) fn spawn_discover_search_more(
    ww: Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    query: String,
    generation: Arc<AtomicU64>,
    rt: &tokio::runtime::Handle,
) {
    let my_gen = generation.load(Ordering::SeqCst);
    let (client, next_page) = {
        let mut s = state.lock().unwrap();
        if s.discover_search_loading_more {
            return;
        }
        if s.discover_search_page == 0 || s.discover_search_page >= s.discover_search_total_pages {
            return;
        }
        let Some(client) = s.seerr_client.clone() else {
            return;
        };
        s.discover_search_loading_more = true;
        (client, s.discover_search_page + 1)
    };
    rt.spawn(async move {
        debug!("seerr: loading more results for {query:?}, page {next_page}");
        fetch_search_page(ww, state, client, query, next_page, generation, my_gen).await;
    });
}

/// Fetches page `number` of `query`, puts it in the grid and fetches its posters. All of it on the
/// UI thread except the requests: that's where a newer search starts, so the generation check there
/// is exact (and the grid can't be touched from a worker — `Weak::upgrade()` is None).
async fn fetch_search_page(
    ww: Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    client: Arc<fjord_seerr::SeerrClient>,
    query: String,
    number: u32,
    generation: Arc<AtomicU64>,
    my_gen: u64,
) {
    let response = match client.search(&query, number).await {
        Ok(r) => r,
        Err(e) => {
            let (ww2, state2) = (ww.clone(), Arc::clone(&state));
            let _ = slint::invoke_from_event_loop(move || {
                if generation.load(Ordering::SeqCst) != my_gen {
                    return; // the spinner is a newer search's
                }
                state2.lock().unwrap().discover_search_loading_more = false;
                if let Some(w) = ww2.upgrade() {
                    AppState::get(&w).set_discover_searching(false);
                }
            });
            handle_seerr_error(&state, &ww, &client, "Couldn't search Seerr", &e);
            return;
        }
    };
    let items = build_filtered_metas(&response.results);
    debug!(
        "seerr: search {query:?} page {number}/{} -> {} raw result(s), {} movie/tv card(s)",
        response.total_pages,
        response.results.len(),
        items.len()
    );
    let page = SearchPage {
        number,
        total_pages: response.total_pages,
        items,
    };
    let rt = tokio::runtime::Handle::current();
    let _ = slint::invoke_from_event_loop(move || {
        if generation.load(Ordering::SeqCst) != my_gen {
            return; // a newer search superseded this one
        }
        let Some(w) = ww.upgrade() else { return };
        let g = AppState::get(&w);
        if !crate::seerr_session_current(&state, &client) {
            // Another profile by now, or Seerr was switched off.
            state.lock().unwrap().discover_search_loading_more = false;
            g.set_discover_searching(false);
            return;
        }
        let jobs = commit_search_page(&state, &g, page);
        rt.spawn(fetch_and_patch_posters(ww, generation, my_gen, jobs));
    });
}

#[cfg(test)]
mod tests {
    use std::rc::Rc;

    use super::*;

    fn result(id: i64, media_type: &str, year: u32, vote: f64, genre: i64) -> SearchResult {
        serde_json::from_value(serde_json::json!({
            "id": id,
            "mediaType": media_type,
            "title": format!("Title {id}"),
            "posterPath": format!("/{id}.jpg"),
            "releaseDate": format!("{year}-01-01"),
            "firstAirDate": format!("{year}-01-01"),
            "voteAverage": vote,
            "genreIds": [genre],
        }))
        .unwrap()
    }

    fn page(number: u32, total_pages: u32, results: &[SearchResult]) -> SearchPage {
        SearchPage {
            number,
            total_pages,
            items: build_filtered_metas(results),
        }
    }

    fn ids(g: &AppState) -> Vec<String> {
        g.get_discover_results()
            .iter()
            .map(|c| c.id.to_string())
            .collect()
    }

    fn job_ids(jobs: &[PosterJob]) -> Vec<&str> {
        jobs.iter().map(|j| j.id.as_str()).collect()
    }

    /// The real window, an empty session, and a count of the pages asked for (each one "on its
    /// way", as spawn_discover_search_more leaves it).
    fn setup() -> (MainWindow, Arc<Mutex<FjordState>>, Rc<Cell<u32>>) {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let state = Arc::new(Mutex::new(FjordState::new()));
        let asked = Rc::new(Cell::new(0));
        let (state2, asked2) = (Arc::clone(&state), Rc::clone(&asked));
        AppState::get(&w).on_discover_load_more(move || {
            let mut s = state2.lock().unwrap();
            if !s.discover_search_loading_more
                && s.discover_search_page < s.discover_search_total_pages
            {
                s.discover_search_loading_more = true;
                asked2.set(asked2.get() + 1);
            }
        });
        (w, state, asked)
    }

    /// The pills narrow and sort every page as it lands; "Any" brings the hidden titles back, and
    /// a card keeps what changed on it.
    #[test]
    fn filters_apply_to_search_results() {
        let (w, state, _) = setup();
        let g = AppState::get(&w);
        state.lock().unwrap().seerr_genres_movie = vec![fjord_seerr::Genre {
            id: 7,
            name: "Drama".into(),
        }];
        state
            .lock()
            .unwrap()
            .config
            .active_mut()
            .discover_filter_min_rating = 7.0;
        let first = [
            result(1, "movie", 2001, 8.0, 7),
            result(2, "movie", 2002, 5.0, 7),
            result(3, "tv", 2003, 7.5, 9),
        ];
        let jobs = commit_search_page(&state, &g, page(1, 2, &first));
        assert_eq!(ids(&g), ["1", "3"]);
        assert_eq!(job_ids(&jobs), ["1", "3"], "no picture for a hidden title");

        // A poster finds its card by id, and stays with it through the next page and a new order.
        let picture =
            slint::Image::from_rgba8(slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(2, 3));
        set_poster(&g, "3", "DiscoverTv", &picture);
        let model = g.get_discover_results();
        let mut card = model.row_data(0).unwrap();
        card.request_id = "55".into();
        model.set_row_data(0, card);
        let jobs = commit_search_page(
            &state,
            &g,
            page(
                2,
                2,
                &[
                    result(3, "movie", 1990, 9.0, 7),
                    result(4, "tv", 2020, 6.0, 7),
                ],
            ),
        );
        assert_eq!(ids(&g), ["1", "3", "3"]);
        assert_eq!(job_ids(&jobs), ["3"]);
        assert!(
            g.get_discover_results() == model,
            "a further page keeps the cards"
        );
        let row = |i| g.get_discover_results().row_data(i).unwrap();
        assert_eq!(row(0).request_id, "55");
        assert!(
            row(1).has_poster && !row(2).has_poster,
            "a film with the show's id"
        );

        g.set_discover_focused(2);
        {
            let mut s = state.lock().unwrap();
            let cfg = s.config.active_mut();
            cfg.discover_filter_genre_names = vec!["Drama".into()];
            cfg.discover_filter_sort = "oldest".into();
        }
        refilter_search(&state, &g);
        assert_eq!(ids(&g), ["3", "1"]);
        assert_eq!(g.get_discover_focused(), 0);

        *state.lock().unwrap().config.active_mut() = Default::default();
        let jobs = refilter_search(&state, &g);
        assert_eq!(ids(&g), ["1", "2", "3", "3", "4"], "the server's own order");
        assert_eq!(job_ids(&jobs), ["1", "2", "3", "3", "4"]);
        assert_eq!(row(0).request_id, "55");
    }

    /// A filter nothing fits doesn't fetch a common word's hundreds of pages, and says "No
    /// results" only when it stopped looking. Down at the last row or another filter goes on.
    #[test]
    fn autofill_stops_with_a_narrow_filter() {
        let (w, state, asked) = setup();
        let g = AppState::get(&w);
        state
            .lock()
            .unwrap()
            .config
            .active_mut()
            .discover_filter_min_rating = 8.0;
        g.set_discover_searching(true);
        for number in 1..=DISCOVER_AUTOFILL_PAGES + 1 {
            assert!(g.get_discover_searching(), "page {number}");
            let results = [result(number as i64, "movie", 2000, 5.0, 7)];
            commit_search_page(&state, &g, page(number, 500, &results));
        }
        assert_eq!(asked.get(), DISCOVER_AUTOFILL_PAGES);
        assert!(!g.get_discover_searching());
        assert!(ids(&g).is_empty());

        refilter_search(&state, &g);
        assert_eq!(asked.get(), DISCOVER_AUTOFILL_PAGES + 1);
        assert!(g.get_discover_searching());

        // Every page has been looked at: that's all there is.
        let last = [result(1000, "movie", 2000, 9.0, 7)];
        commit_search_page(&state, &g, page(500, 500, &last));
        assert_eq!(ids(&g), ["1000"]);
        assert!(!g.get_discover_searching());
        assert_eq!(asked.get(), DISCOVER_AUTOFILL_PAGES + 1);
    }

    /// The filtered browse's cards know what you've requested and what's on the watchlist, also
    /// when Fjord reads that after the cards came.
    #[test]
    fn filtered_titles_show_requests_and_the_watchlist() {
        let (w, state, _) = setup();
        let g = AppState::get(&w);
        let items = build_filtered_metas(&[
            result(1, "movie", 2001, 8.0, 7),
            result(1, "tv", 2002, 8.0, 7),
            result(2, "movie", 2003, 8.0, 7),
        ]);
        let marks = || -> Vec<(String, bool, bool)> {
            g.get_discover_results()
                .iter()
                .map(|c| (c.request_id.to_string(), c.request_mine, c.on_watchlist))
                .collect()
        };
        let none = (String::new(), false, false);
        let request = KnownRequest {
            request_id: "9".into(),
            pending: true,
            mine: true,
        };
        show_in_grid(&state, &g, &items, Carry::Poster);
        assert_eq!(marks(), [none.clone(), none.clone(), none.clone()]);
        {
            let mut s = state.lock().unwrap();
            s.discover_known_requests
                .insert(("DiscoverTv", "1".into()), request);
            s.discover_watchlist_ids
                .insert(("DiscoverMovie", "2".into()));
        }
        let model = g.get_discover_results();
        mark_grid_cards(&state, &g);
        let marked = [
            none.clone(),
            ("9".into(), true, false),
            (String::new(), false, true),
        ];
        assert_eq!(marks(), marked);
        assert!(g.get_discover_results() == model);
        // And right away for cards that come later.
        g.set_discover_results(Default::default());
        show_in_grid(&state, &g, &items, Carry::Poster);
        assert_eq!(marks(), marked);
        // A request the cache doesn't hold (only the newest are in it) stays on its card.
        state.lock().unwrap().discover_known_requests.clear();
        mark_grid_cards(&state, &g);
        assert_eq!(marks(), marked);
    }
}
