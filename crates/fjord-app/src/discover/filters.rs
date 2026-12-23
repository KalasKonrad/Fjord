// ── fjord-app · discover/filters.rs ─────────────────────────────────────────
//   SORT_KEYS / RATING_BUCKETS / YEAR_BUCKETS + discover_*_desc / _key / _value  pill values ↔ display
//   discover_filters_active    any of the 6 dimensions set (landing vs filtered browse)
//   tmdb_sort_value / tmdb_date_gte_key  internal sort key → per-media-type TMDB sortBy / date field
//   build_discover_filters     selections → fjord_seerr::DiscoverFilters for one media type (genre
//                              names re-resolved to that type's ids)
//   build_genre_items / build_provider_items / push_or_merge_genre / refresh_discover_filter_models
//                              chip models; a same-named genre's movie and TV ids merge into one chip;
//                              providers dedupe by id
//   ensure_discover_filter_options  genre + provider lists once per session; restores the persisted
//                              pills and starts the filtered browse if filters were active
//   apply_search_filters       a changed filter while a search shows (UI thread): search.rs's
//                              refilter_search + the posters it asks for
//   filtered_search_results    client-side genre/rating/year/sort over all fetched search results
//                              (/search takes no filters)
//   build_filtered_metas / merge_filtered_metas / sort_filtered_metas  SearchResult → (meta, poster)
//                              pairs (also used by Detail/Series Recommended, Collection Missing Items);
//                              Type=All interleaves movie + TV by the active sort key's value
//   spawn_discover_filtered_browse / _more  the filtered-browse view (query empty, ≥1 filter): server-
//                              side filtered fetches (both types in parallel for All), sharing search's
//                              discover_gen; load-more advances both pages and re-sorts the whole
//                              accumulated set (FjordState.discover_filtered_metas)
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

// ── Discover filters ────────────────────────────────────────────────────────
// Six pills: Type/Sort/Rating/Year single-value (the pill shows a desc string,
// Config keeps the internal key/value); Genre/Provider multi-select chip pickers
// (GenreItem/ProviderItem models; TMDB's with_genres/with_watch_providers take
// pipe-separated OR — see DiscoverFilters in fjord-seerr). Config stores internal
// values — ""/movie/tv, ""/rating/newest/oldest, a bucket floor, genre NAMES (movie
// and TV genre ids differ), provider ids — never display strings, which the *_desc
// functions derive.

pub(crate) const SORT_KEYS: &[(&str, &str)] = &[
    ("", "Popularity"),
    ("rating", "Rating"),
    ("newest", "Newest"),
    ("oldest", "Oldest"),
];

pub(crate) const RATING_BUCKETS: &[(&str, f32)] =
    &[("Any", 0.0), ("6+", 6.0), ("7+", 7.0), ("8+", 8.0)];

pub(crate) const YEAR_BUCKETS: &[(&str, u32)] = &[
    ("Any", 0),
    ("2000+", 2000),
    ("2010+", 2010),
    ("2015+", 2015),
    ("2020+", 2020),
];

pub(crate) fn discover_type_desc(key: &str) -> &'static str {
    match key {
        "movie" => "Movies",
        "tv" => "TV",
        _ => "All",
    }
}

pub(crate) fn discover_type_key(desc: &str) -> &'static str {
    match desc {
        "Movies" => "movie",
        "TV" => "tv",
        _ => "",
    }
}

pub(crate) fn discover_sort_desc(key: &str) -> &'static str {
    SORT_KEYS
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, d)| *d)
        .unwrap_or("Popularity")
}

pub(crate) fn discover_sort_key(desc: &str) -> &'static str {
    SORT_KEYS
        .iter()
        .find(|(_, d)| *d == desc)
        .map(|(k, _)| *k)
        .unwrap_or("")
}

pub(crate) fn discover_rating_desc(v: f32) -> &'static str {
    RATING_BUCKETS
        .iter()
        .find(|(_, r)| *r == v)
        .map(|(d, _)| *d)
        .unwrap_or("Any")
}

pub(crate) fn discover_rating_value(desc: &str) -> f32 {
    RATING_BUCKETS
        .iter()
        .find(|(d, _)| *d == desc)
        .map(|(_, r)| *r)
        .unwrap_or(0.0)
}

pub(crate) fn discover_year_desc(v: u32) -> &'static str {
    YEAR_BUCKETS
        .iter()
        .find(|(_, y)| *y == v)
        .map(|(d, _)| *d)
        .unwrap_or("Any")
}

pub(crate) fn discover_year_value(desc: &str) -> u32 {
    YEAR_BUCKETS
        .iter()
        .find(|(d, _)| *d == desc)
        .map(|(_, y)| *y)
        .unwrap_or(0)
}

/// Whether ANY of the 6 filter dimensions is set away from its default —
/// the landing-rows / filtered-browse view switch (query empty + this ==
/// false shows the original 6 landing rows unchanged; true replaces them
/// with the filtered-browse grid).
pub(crate) fn discover_filters_active(cfg: &ProfileSettings) -> bool {
    !cfg.discover_filter_type.is_empty()
        || !cfg.discover_filter_genre_names.is_empty()
        || !cfg.discover_filter_sort.is_empty()
        || cfg.discover_filter_min_rating > 0.0
        || cfg.discover_filter_min_year > 0
        || !cfg.discover_filter_provider_ids.is_empty()
}

/// The TMDB sortBy VALUE for an internal sort key, resolved per media type
/// since movies/TV genuinely use different date-sort key names (confirmed
/// from Seerr's real route source — see `DiscoverFilters`' own doc comment
/// in fjord-seerr). `None` (Popularity) means omit `sortBy` entirely —
/// Seerr/TMDB's own default is already popularity-ranked.
fn tmdb_sort_value(key: &str, media_type: &str) -> Option<&'static str> {
    match key {
        "rating" => Some("vote_average.desc"),
        "newest" => Some(if media_type == "movie" {
            "primary_release_date.desc"
        } else {
            "first_air_date.desc"
        }),
        "oldest" => Some(if media_type == "movie" {
            "primary_release_date.asc"
        } else {
            "first_air_date.asc"
        }),
        _ => None,
    }
}

fn tmdb_date_gte_key(media_type: &str) -> &'static str {
    if media_type == "movie" {
        "primaryReleaseDateGte"
    } else {
        "firstAirDateGte"
    }
}

/// Resolves the current filter selections into a real `DiscoverFilters`
/// for one specific media type's `/discover/*` call — genre NAMES are
/// re-resolved to whichever id that name has in THIS type's own raw genre
/// list (a name with no match for this type, e.g. a TV-only genre while
/// querying movies, is silently skipped rather than erroring — the same
/// "gaps are fine" tolerance this codebase uses throughout for optional
/// per-item data).
fn build_discover_filters(
    s: &FjordState,
    media_type: &str,
    region: &str,
) -> fjord_seerr::DiscoverFilters {
    let cfg = s.config.active();
    let raw_genres: &[fjord_seerr::Genre] = if media_type == "movie" {
        &s.seerr_genres_movie
    } else {
        &s.seerr_genres_tv
    };
    let genre_ids: Vec<i64> = cfg
        .discover_filter_genre_names
        .iter()
        .filter_map(|name| raw_genres.iter().find(|g| &g.name == name).map(|g| g.id))
        .collect();
    fjord_seerr::DiscoverFilters {
        genre_ids: if genre_ids.is_empty() {
            None
        } else {
            Some(genre_ids)
        },
        provider_ids: if cfg.discover_filter_provider_ids.is_empty() {
            None
        } else {
            Some(cfg.discover_filter_provider_ids.clone())
        },
        watch_region: Some(region.to_string()),
        sort: tmdb_sort_value(&cfg.discover_filter_sort, media_type),
        vote_average_gte: if cfg.discover_filter_min_rating > 0.0 {
            Some(cfg.discover_filter_min_rating)
        } else {
            None
        },
        date_gte: if cfg.discover_filter_min_year > 0 {
            Some((
                tmdb_date_gte_key(media_type),
                format!("{}-01-01", cfg.discover_filter_min_year),
            ))
        } else {
            None
        },
        date_lte: None,
    }
}

/// Merges a same-name genre from the movie and TV lists into one chip —
/// see `GenreItem`'s own doc comment (theme.slint) for why both ids are
/// tracked separately rather than assuming they match.
fn push_or_merge_genre(
    items: &mut Vec<GenreItem>,
    name: &str,
    movie_id: Option<i64>,
    tv_id: Option<i64>,
    selected_names: &[String],
) {
    if let Some(existing) = items.iter_mut().find(|g| g.name.as_str() == name) {
        if let Some(id) = movie_id {
            existing.movie_id = id as i32;
        }
        if let Some(id) = tv_id {
            existing.tv_id = id as i32;
        }
    } else {
        items.push(GenreItem {
            movie_id: movie_id.unwrap_or(0) as i32,
            tv_id: tv_id.unwrap_or(0) as i32,
            name: name.into(),
            selected: selected_names.iter().any(|n| n == name),
        });
    }
}

fn build_genre_items(
    movie: &[fjord_seerr::Genre],
    tv: &[fjord_seerr::Genre],
    type_key: &str,
    selected_names: &[String],
) -> Vec<GenreItem> {
    let mut items: Vec<GenreItem> = Vec::new();
    match type_key {
        "movie" => {
            for g in movie {
                push_or_merge_genre(&mut items, &g.name, Some(g.id), None, selected_names);
            }
        }
        "tv" => {
            for g in tv {
                push_or_merge_genre(&mut items, &g.name, None, Some(g.id), selected_names);
            }
        }
        _ => {
            for g in movie {
                push_or_merge_genre(&mut items, &g.name, Some(g.id), None, selected_names);
            }
            for g in tv {
                push_or_merge_genre(&mut items, &g.name, None, Some(g.id), selected_names);
            }
        }
    }
    items.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    items
}

/// Provider ids ARE shared across movie/TV in TMDB's real system (unlike
/// genre ids) — this just dedupes by id across whichever list(s) apply to
/// the current Type filter, no dual-id tracking needed.
fn build_provider_items(
    movie: &[fjord_seerr::WatchProviderDetail],
    tv: &[fjord_seerr::WatchProviderDetail],
    type_key: &str,
    selected_ids: &[i64],
) -> Vec<ProviderItem> {
    let mut items: Vec<ProviderItem> = Vec::new();
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    let empty: &[fjord_seerr::WatchProviderDetail] = &[];
    let sources: [&[fjord_seerr::WatchProviderDetail]; 2] = match type_key {
        "movie" => [movie, empty],
        "tv" => [tv, empty],
        _ => [movie, tv],
    };
    for list in sources {
        for p in list {
            if seen.insert(p.id) {
                items.push(ProviderItem {
                    id: p.id as i32,
                    name: p.name.as_str().into(),
                    selected: selected_ids.contains(&p.id),
                });
            }
        }
    }
    items.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    items
}

/// Rebuilds the Genre/Provider chip models from FjordState's cached raw
/// lists — called once after `ensure_discover_filter_options`'s fetch
/// lands, and again every time the Type pill changes (no re-fetch needed,
/// the raw lists don't depend on Type).
pub(crate) fn refresh_discover_filter_models(g: &AppState, s: &FjordState) {
    let cp = s.config.active();
    let type_key = cp.discover_filter_type.as_str();
    g.set_discover_filter_genres(ModelRc::new(VecModel::from(build_genre_items(
        &s.seerr_genres_movie,
        &s.seerr_genres_tv,
        type_key,
        &cp.discover_filter_genre_names,
    ))));
    g.set_discover_filter_providers(ModelRc::new(VecModel::from(build_provider_items(
        &s.seerr_providers_movie,
        &s.seerr_providers_tv,
        type_key,
        &cp.discover_filter_provider_ids,
    ))));
    g.set_discover_filter_genre_count(cp.discover_filter_genre_names.len() as i32);
    g.set_discover_filter_provider_count(cp.discover_filter_provider_ids.len() as i32);
}

/// Fetches genre + watch-provider lists (both media types) once per
/// session — same guard shape as `ensure_discover_landing`. A fetch
/// failure for any one list just leaves that picker empty (best-effort,
/// matching this codebase's existing tolerance for optional Discover
/// metadata like tags/profiles), not a hard error. Also restores
/// `discover-filters-active`/the 4 `*-desc` properties from whatever was
/// persisted last session, and — if that means filters are already active
/// — kicks off the filtered-browse fetch right here rather than leaving
/// the screen showing landing rows until the user touches a filter pill
/// (hence needing `generation`, unlike a pure fetch-and-cache function).
pub(crate) fn ensure_discover_filter_options(
    state: Arc<Mutex<FjordState>>,
    ww: Weak<MainWindow>,
    generation: Arc<AtomicU64>,
    rt: tokio::runtime::Handle,
) {
    let client = {
        let mut s = state.lock().unwrap();
        if s.discover_filter_options_fetched {
            return;
        }
        let Some(client) = s.seerr_client.clone() else {
            return;
        };
        s.discover_filter_options_fetched = true;
        client
    };
    let rt2 = rt.clone();
    rt.spawn(async move {
        let region = resolve_streaming_region(&client, &state).await;
        let (movie_genres, tv_genres, movie_providers, tv_providers) = tokio::join!(
            client.get_movie_genres(),
            client.get_tv_genres(),
            client.get_movie_watch_providers(&region),
            client.get_tv_watch_providers(&region),
        );
        let movie_genres = movie_genres.unwrap_or_else(|e| {
            warn!("seerr: get_movie_genres: {e:#}");
            Vec::new()
        });
        let tv_genres = tv_genres.unwrap_or_else(|e| {
            warn!("seerr: get_tv_genres: {e:#}");
            Vec::new()
        });
        let movie_providers = movie_providers.unwrap_or_else(|e| {
            warn!("seerr: get_movie_watch_providers: {e:#}");
            Vec::new()
        });
        let tv_providers = tv_providers.unwrap_or_else(|e| {
            warn!("seerr: get_tv_watch_providers: {e:#}");
            Vec::new()
        });
        {
            let mut s = state.lock().unwrap();
            if !crate::seerr_auth::is_connection(&s, &client) {
                return; // the next profile's Seerr has its own lists
            }
            s.seerr_genres_movie = movie_genres;
            s.seerr_genres_tv = tv_genres;
            s.seerr_providers_movie = movie_providers;
            s.seerr_providers_tv = tv_providers;
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            let active = {
                let s = state.lock().unwrap();
                if !crate::seerr_auth::is_connection(&s, &client) {
                    return;
                }
                g.set_discover_filter_type_desc(
                    discover_type_desc(&s.config.active().discover_filter_type).into(),
                );
                g.set_discover_filter_sort_desc(
                    discover_sort_desc(&s.config.active().discover_filter_sort).into(),
                );
                g.set_discover_filter_rating_desc(
                    discover_rating_desc(s.config.active().discover_filter_min_rating).into(),
                );
                g.set_discover_filter_year_desc(
                    discover_year_desc(s.config.active().discover_filter_min_year).into(),
                );
                refresh_discover_filter_models(&g, &s);
                discover_filters_active(s.config.active())
            };
            g.set_discover_filters_active(active);
            // Filters were already active last session — show the filtered-
            // browse view immediately rather than landing rows until the
            // user touches a pill. query must still be empty (a saved
            // in-progress search query isn't persisted, but this fires
            // before the user could have typed anything new yet either way).
            if !active {
                return;
            }
            if g.get_discover_query().as_str().is_empty() {
                spawn_discover_filtered_browse(
                    ww.clone(),
                    Arc::clone(&state),
                    Arc::clone(&generation),
                    &rt2,
                );
            } else {
                // A search typed before the genre lists were here: only now a saved genre has ids.
                apply_search_filters(&state, &ww, &generation, &rt2);
            }
        });
    });
}

/// A filter pill changed while a search shows: narrows, widens or re-sorts what's in the grid. UI
/// thread only (`Weak::upgrade()` is None elsewhere); the results of a search go through the same
/// filters as each page lands (`commit_search_page`).
pub(crate) fn apply_search_filters(
    state: &Arc<Mutex<FjordState>>,
    ww: &Weak<MainWindow>,
    generation: &Arc<AtomicU64>,
    rt: &tokio::runtime::Handle,
) {
    let Some(w) = ww.upgrade() else { return };
    let jobs = refilter_search(state, &AppState::get(&w));
    let my_gen = generation.load(Ordering::SeqCst);
    rt.spawn(fetch_and_patch_posters(
        ww.clone(),
        Arc::clone(generation),
        my_gen,
        jobs,
    ));
}

/// The current search's results so far (`FjordState.discover_search_metas`, every page) that fit
/// the filters, in the chosen order. `/search` takes no filter params (see `DiscoverFilters` in
/// fjord-seerr), so this is the only way they can apply. Type and Provider don't: a search always
/// shows films and shows together, and its answer has no provider data (that pill is greyed while
/// there's a query).
pub(crate) fn filtered_search_results(s: &FjordState) -> Vec<FilteredRowItem> {
    let cfg = s.config.active();
    // A result's genre_ids are its own media type's — a selected NAME stands for every id it has
    // on the movie or the TV side. (Empty while the genre lists aren't loaded: no narrowing yet.)
    let genre_ids: std::collections::HashSet<i64> = s
        .seerr_genres_movie
        .iter()
        .chain(&s.seerr_genres_tv)
        .filter(|g| cfg.discover_filter_genre_names.contains(&g.name))
        .map(|g| g.id)
        .collect();
    let min_rating = cfg.discover_filter_min_rating;
    let min_year = cfg.discover_filter_min_year;
    let mut kept: Vec<FilteredRowItem> = s
        .discover_search_metas
        .iter()
        .filter(|(m, _)| {
            genre_ids.is_empty() || m.genre_ids.iter().any(|id| genre_ids.contains(id))
        })
        .filter(|(m, _)| min_rating <= 0.0 || m.vote_average >= min_rating as f64)
        .filter(|(m, _)| min_year == 0 || m.year >= min_year as i32)
        .cloned()
        .collect();
    // Popularity (no key): TMDB's own order, by how well a title fits the query.
    if !cfg.discover_filter_sort.is_empty() {
        sort_filtered_metas(&mut kept, &cfg.discover_filter_sort);
    }
    for (m, _) in &mut kept {
        patch_known_request_state(m, &s.discover_known_requests);
        patch_watchlist_state(m, &s.discover_watchlist_ids);
    }
    kept
}

/// One filtered-browse page's raw results, tagged with poster path — mirrors
/// `RequestedRowItem`'s own (meta, poster_path) shape for the identical
/// reason: the poster path has to travel alongside its meta through every
/// filter and re-sort.
pub(crate) type FilteredRowItem = (DiscoverCardMeta, Option<String>);

pub(crate) fn build_filtered_metas(results: &[SearchResult]) -> Vec<FilteredRowItem> {
    results
        .iter()
        .filter_map(|r| search_result_to_meta(r).map(|m| (m, r.poster_path.clone())))
        .collect()
}

/// Sorts the merged movie + TV filtered-browse results for Type=All by the active
/// sort key's actual value (popularity/vote_average are comparable across types;
/// Newest/Oldest compare the normalized `year`) — interleaved, not movies-then-TV.
/// Concatenate-then-sort (the inputs are small). Separate from `merge_filtered_metas`
/// so `spawn_discover_filtered_browse_more` can re-sort the FULL accumulated set.
fn sort_filtered_metas(items: &mut [FilteredRowItem], sort_key: &str) {
    match sort_key {
        "rating" => items.sort_by(|a, b| {
            b.0.vote_average
                .partial_cmp(&a.0.vote_average)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
        "newest" => items.sort_by_key(|m| std::cmp::Reverse(m.0.year)),
        "oldest" => items.sort_by_key(|m| m.0.year),
        _ => items.sort_by(|a, b| {
            b.0.popularity
                .partial_cmp(&a.0.popularity)
                .unwrap_or(std::cmp::Ordering::Equal)
        }),
    }
}

fn merge_filtered_metas(
    movie: Vec<FilteredRowItem>,
    tv: Vec<FilteredRowItem>,
    sort_key: &str,
) -> Vec<FilteredRowItem> {
    let mut merged: Vec<FilteredRowItem> = movie.into_iter().chain(tv).collect();
    sort_filtered_metas(&mut merged, sort_key);
    merged
}

/// Discover filters' filtered-browse view (query empty, ≥1 filter active) —
/// page 1. Mirrors `spawn_discover_search`'s two-phase (text-then-posters)
/// commit shape closely, but sources from `discover_movies_filtered`/
/// `discover_tv_filtered` (real server-side filtering) instead of
/// `client.search`, and fetches both media types in parallel when Type is
/// "All" (`tokio::join!`, same shape `ensure_discover_landing` already
/// uses for its own 6-way parallel fetch), merging via
/// `merge_filtered_metas`. Shares the exact same `discover_gen` counter
/// `spawn_discover_search` uses — required, not optional: without it, a
/// slow debounced search response landing after this commits (or vice
/// versa) would clobber `discover-results` with a stale patch, since both
/// write into the same model.
pub(crate) fn spawn_discover_filtered_browse(
    ww: Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    generation: Arc<AtomicU64>,
    rt: &tokio::runtime::Handle,
) {
    let my_gen = generation.fetch_add(1, Ordering::SeqCst) + 1;
    let Some(client) = state.lock().unwrap().seerr_client.clone() else {
        warn!("seerr: filtered-browse dispatched with no seerr_client set — not connected?");
        return;
    };
    {
        let mut s = state.lock().unwrap();
        s.discover_filtered_page = 0;
        s.discover_filtered_total_pages_movie = 0;
        s.discover_filtered_total_pages_tv = 0;
        s.discover_filtered_loading_more = false;
    }

    rt.spawn(async move {
        let (type_key, sort_key) = {
            let s = state.lock().unwrap();
            let cp = s.config.active();
            (
                cp.discover_filter_type.clone(),
                cp.discover_filter_sort.clone(),
            )
        };
        let region = resolve_streaming_region(&client, &state).await;
        if generation.load(Ordering::SeqCst) != my_gen {
            return; // superseded before the region lookup even finished
        }
        let want_movie = type_key != "tv";
        let want_tv = type_key != "movie";
        let (movie_filters, tv_filters) = {
            let s = state.lock().unwrap();
            (
                build_discover_filters(&s, "movie", &region),
                build_discover_filters(&s, "tv", &region),
            )
        };
        let (movie_res, tv_res) = tokio::join!(
            async {
                if want_movie {
                    Some(client.discover_movies_filtered(1, &movie_filters).await)
                } else {
                    None
                }
            },
            async {
                if want_tv {
                    Some(client.discover_tv_filtered(1, &tv_filters).await)
                } else {
                    None
                }
            },
        );
        if generation.load(Ordering::SeqCst) != my_gen
            || !crate::seerr_session_current(&state, &client)
        {
            return; // a newer filter change or search, or another profile by now
        }
        let movie_resp = match movie_res {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                handle_seerr_error(&state, &ww, &client, "Couldn't load filtered movies", &e);
                None
            }
            None => None,
        };
        let tv_resp = match tv_res {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                handle_seerr_error(&state, &ww, &client, "Couldn't load filtered TV shows", &e);
                None
            }
            None => None,
        };
        if movie_resp.is_none() && tv_resp.is_none() {
            return; // both wanted sides failed (error already surfaced above)
        }

        let movie_metas = movie_resp
            .as_ref()
            .map(|r| build_filtered_metas(&r.results))
            .unwrap_or_default();
        let tv_metas = tv_resp
            .as_ref()
            .map(|r| build_filtered_metas(&r.results))
            .unwrap_or_default();
        {
            let mut s = state.lock().unwrap();
            s.discover_filtered_page = 1;
            s.discover_filtered_total_pages_movie =
                movie_resp.as_ref().map(|r| r.total_pages).unwrap_or(0);
            s.discover_filtered_total_pages_tv =
                tv_resp.as_ref().map(|r| r.total_pages).unwrap_or(0);
            s.discover_filtered_loading_more = false;
        }
        let merged = merge_filtered_metas(movie_metas, tv_metas, &sort_key);
        debug!(
            "seerr: filtered-browse page 1 (type={type_key:?}) -> {} card(s)",
            merged.len()
        );
        state.lock().unwrap().discover_filtered_metas = merged.clone();

        let rt = tokio::runtime::Handle::current();
        let _ = slint::invoke_from_event_loop(move || {
            if generation.load(Ordering::SeqCst) != my_gen
                || !crate::seerr_session_current(&state, &client)
            {
                return;
            }
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            show_in_grid(&g, &merged, Carry::Poster);
            g.set_discover_focused(0);
            g.set_discover_focused_row(0);
            let jobs = poster_jobs(&g, &merged);
            allow_autofill();
            maybe_autofill_grid(&g);
            rt.spawn(fetch_and_patch_posters(ww, generation, my_gen, jobs));
        });
    });
}

/// Filtered-browse's own load-more, like `spawn_discover_search_more`. Both underlying TMDB pages
/// (movie + TV) advance together in lockstep rather than tracking two independent cursors
/// (confirmed via `AskUserQuestion` — simpler, and requesting one page past a side that's already
/// exhausted just returns an empty result for that side, which merges in as a no-op); stops once
/// BOTH sides are exhausted (`max` of the two `total_pages`, not `min` — so a Type=All browse
/// doesn't stop early just because the shorter-tailed type ran out first).
pub(crate) fn spawn_discover_filtered_browse_more(
    ww: Weak<MainWindow>,
    state: Arc<Mutex<FjordState>>,
    generation: Arc<AtomicU64>,
    rt: &tokio::runtime::Handle,
) {
    let my_gen = generation.load(Ordering::SeqCst);
    let (client, next_page, type_key, sort_key) = {
        let mut s = state.lock().unwrap();
        if s.discover_filtered_loading_more {
            return;
        }
        let max_total = s
            .discover_filtered_total_pages_movie
            .max(s.discover_filtered_total_pages_tv);
        if s.discover_filtered_page == 0 || s.discover_filtered_page >= max_total {
            return;
        }
        let Some(client) = s.seerr_client.clone() else {
            return;
        };
        s.discover_filtered_loading_more = true;
        (
            client,
            s.discover_filtered_page + 1,
            s.config.active().discover_filter_type.clone(),
            s.config.active().discover_filter_sort.clone(),
        )
    };

    let state2 = Arc::clone(&state);
    rt.spawn(async move {
        let region = resolve_streaming_region(&client, &state2).await;
        if generation.load(Ordering::SeqCst) != my_gen {
            state2.lock().unwrap().discover_filtered_loading_more = false;
            return;
        }
        let want_movie = type_key != "tv";
        let want_tv = type_key != "movie";
        let (movie_filters, tv_filters) = {
            let s = state2.lock().unwrap();
            (build_discover_filters(&s, "movie", &region), build_discover_filters(&s, "tv", &region))
        };
        let (movie_res, tv_res) = tokio::join!(
            async { if want_movie { Some(client.discover_movies_filtered(next_page, &movie_filters).await) } else { None } },
            async { if want_tv { Some(client.discover_tv_filtered(next_page, &tv_filters).await) } else { None } },
        );
        if generation.load(Ordering::SeqCst) != my_gen || !crate::seerr_session_current(&state2, &client) {
            state2.lock().unwrap().discover_filtered_loading_more = false;
            return;
        }
        let movie_resp = match movie_res {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                state2.lock().unwrap().discover_filtered_loading_more = false;
                handle_seerr_error(&state2, &ww, &client, "Couldn't load filtered movies", &e);
                None
            }
            None => None,
        };
        let tv_resp = match tv_res {
            Some(Ok(r)) => Some(r),
            Some(Err(e)) => {
                state2.lock().unwrap().discover_filtered_loading_more = false;
                handle_seerr_error(&state2, &ww, &client, "Couldn't load filtered TV shows", &e);
                None
            }
            None => None,
        };
        if movie_resp.is_none() && tv_resp.is_none() {
            state2.lock().unwrap().discover_filtered_loading_more = false;
            return;
        }
        let movie_metas = movie_resp.as_ref().map(|r| build_filtered_metas(&r.results)).unwrap_or_default();
        let tv_metas = tv_resp.as_ref().map(|r| build_filtered_metas(&r.results)).unwrap_or_default();
        let new_page: Vec<FilteredRowItem> = movie_metas.into_iter().chain(tv_metas).collect();
        // Accumulate this page onto the whole fetch history and re-sort ALL of it — sorting
        // only each page left the list out of order across page boundaries.
        let all_metas = {
            let mut s = state2.lock().unwrap();
            s.discover_filtered_page = next_page;
            if let Some(r) = &movie_resp {
                s.discover_filtered_total_pages_movie = r.total_pages;
            }
            if let Some(r) = &tv_resp {
                s.discover_filtered_total_pages_tv = r.total_pages;
            }
            s.discover_filtered_loading_more = false;
            s.discover_filtered_metas.extend(new_page.iter().cloned());
            let mut all = s.discover_filtered_metas.clone();
            sort_filtered_metas(&mut all, &sort_key);
            all
        };
        debug!("seerr: filtered-browse page {next_page} (type={type_key:?}) -> {} more card(s), {} total", new_page.len(), all_metas.len());

        let rt = tokio::runtime::Handle::current();
        let _ = slint::invoke_from_event_loop(move || {
            if generation.load(Ordering::SeqCst) != my_gen
                || !crate::seerr_session_current(&state2, &client)
            {
                return;
            }
            let Some(w) = ww.upgrade() else { return };
            let g = AppState::get(&w);
            show_in_grid(&g, &all_metas, Carry::Card);
            // The pages before this one have their posters or are fetching them.
            let jobs = poster_jobs(&g, &new_page);
            maybe_autofill_grid(&g);
            rt.spawn(fetch_and_patch_posters(ww, generation, my_gen, jobs));
        });
    });
}
