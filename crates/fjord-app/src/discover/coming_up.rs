// ── fjord-app · discover/coming_up.rs ────────────────────────────────────────
//   Which releases Fjord knows of: the "Coming Up" rows' and the calendar's data.
//   release_dates_for_region / calendar_kind_for_release_type  MovieDetails releases → deduped
//                              (type, date) pairs for types 3/4/5 (Seerr's own frontend filter)
//                              → CalendarEntryKind (Theatrical/Digital/Physical)
//   TitleDates / ask_title     one title's dates from Seerr: a film's releases; a show's episodes of
//                              the season that runs (and of the one that just ended), not only the next.
//                              Kept in FjordState.calendar_titles for TITLE_KEEP, so a rebuild after
//                              a watchlist or request change asks only for what's new
//   episode_dates              a season's episodes → one date each, the ones of one day together
//   open_requests              what's requested and not there yet, asked at every build (Discover's
//                              Requested row fills discover_known_requests only on its first visit)
//   candidates                 whose dates count: watchlist ∪ requests ∪ the library's shows that
//                              still run; why_here says which ("Requested" …)
//   entries_of                 candidates + their dates → CalendarEntry, soonest first (on a day films
//                              and season starts first), from PAST_DAYS back (the calendar shows
//                              those, the rows only what's to come)
//   build_calendar_entries     the above, one build at a time; rerun after every watchlist/request
//                              change, after ensure_discover_landing fills discover_known_requests,
//                              when the series list has arrived (spawn_calendar_build, startup.rs /
//                              auth.rs) and when the calendar opens
//   upcoming                   what the rows show: from today, of a show only its next episode
//   push_coming_up_row         → discover-coming-up ("Full Calendar" card, id "", then up to the cap)
//                              and the dashboards' -mixed/-movies/-tv without that card, via
//                              apply_cards_preserving_identity; CardItems built only inside
//                              invoke_from_event_loop (it's called from a Tokio task)
//   calendar_entry_to_card     CalendarEntry → CardItem, shared by those 4 models
//   fetch_coming_up_posters    patches posters into all four rows (by id + item_type)
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

/// `MovieDetails.releases` -> deduped-by-type `(type, date)` pairs for
/// `type` in {3=Theatrical, 4=Digital, 5=Physical} — mirrors Seerr's own
/// frontend filter exactly (`src/components/MovieDetails/index.tsx`:
/// `releases?.filter((r) => r.type > 2 && r.type < 6)`, `uniqBy(..., 'type')`).
/// TV has no equivalent (Watchlist + Release Calendar, 2026-07-18).
fn release_dates_for_region(
    releases: &fjord_seerr::ReleaseDatesResult,
    region: &str,
) -> Vec<(i32, String)> {
    let Some(entries) = releases
        .results
        .iter()
        .find(|r| r.iso_3166_1 == region)
        .map(|r| &r.release_dates)
    else {
        return Vec::new();
    };
    let mut seen = std::collections::HashSet::new();
    entries
        .iter()
        .filter(|e| (3..6).contains(&e.release_type))
        .filter(|e| seen.insert(e.release_type))
        .map(|e| (e.release_type, e.release_date.clone()))
        .collect()
}

fn calendar_kind_for_release_type(t: i32) -> CalendarEntryKind {
    match t {
        3 => CalendarEntryKind::Theatrical,
        4 => CalendarEntryKind::Digital,
        _ => CalendarEntryKind::Physical,
    }
}

/// How far back dates are kept: the calendar's previous two months.
const PAST_DAYS: i64 = 62;
/// Seerr is asked again for a title's dates after this long.
const TITLE_KEEP: Duration = Duration::from_secs(6 * 3600);

/// What Seerr knows of one title, for the calendar.
#[derive(Clone)]
pub(crate) struct TitleDates {
    asked: Instant,
    title: String,
    poster_path: Option<String>,
    backdrop_path: Option<String>,
    availability: &'static str, // media_availability; "blocklisted": none of its dates show
    dates: Vec<TitleDate>,
}

#[derive(Clone, Debug, PartialEq)]
struct TitleDate {
    date: chrono::NaiveDate,
    kind: CalendarEntryKind,
    /// "S2E4 — The Name", "S2E1–E8 · 8 episodes"; None for a film.
    label: Option<String>,
    /// The season's first episode is among them.
    season_start: bool,
}

fn parse_date(s: &str) -> Option<chrono::NaiveDate> {
    chrono::NaiveDate::parse_from_str(s.get(..10)?, "%Y-%m-%d").ok()
}

/// A season's episodes with a date; a streaming service's whole season on one day is one entry.
fn episode_dates(episodes: &[fjord_seerr::NextEpisode]) -> Vec<TitleDate> {
    let mut days: std::collections::BTreeMap<(chrono::NaiveDate, i64), Vec<(i64, &str)>> =
        Default::default();
    for e in episodes {
        let (Some(date), Some(season), Some(number)) = (
            e.air_date.as_deref().and_then(parse_date),
            e.season_number,
            e.episode_number,
        ) else {
            continue;
        };
        let name = e.name.as_deref().unwrap_or_default().trim();
        days.entry((date, season)).or_default().push((number, name));
    }
    days.into_iter()
        .map(|((date, season), mut eps)| {
            eps.sort();
            eps.dedup_by_key(|(number, _)| *number);
            let (first, last) = (eps[0].0, eps[eps.len() - 1].0);
            let label = match eps.as_slice() {
                // TMDB's name for an episode without one: "Episode 4".
                [(n, name)] if name.is_empty() || *name == format!("Episode {n}") => {
                    format!("S{season}E{n}")
                }
                [(n, name)] => format!("S{season}E{n} — {name}"),
                _ => format!("S{season}E{first}–E{last} · {} episodes", eps.len()),
            };
            TitleDate {
                date,
                kind: CalendarEntryKind::Episode,
                label: Some(label),
                season_start: first == 1 && season > 0,
            }
        })
        .collect()
}

async fn ask_title(
    client: &fjord_seerr::SeerrClient,
    item_type: &str,
    tmdb_id: i64,
    region: &str,
    today: chrono::NaiveDate,
) -> anyhow::Result<TitleDates> {
    if item_type == "DiscoverMovie" {
        let d = client.get_movie(tmdb_id).await?;
        let dates = d
            .releases
            .iter()
            .flat_map(|r| release_dates_for_region(r, region))
            .filter_map(|(release_type, date)| {
                Some(TitleDate {
                    date: parse_date(&date)?,
                    kind: calendar_kind_for_release_type(release_type),
                    label: None,
                    season_start: false,
                })
            })
            .collect();
        return Ok(TitleDates {
            asked: Instant::now(),
            title: d.title,
            poster_path: d.poster_path,
            backdrop_path: d.backdrop_path,
            availability: media_availability(d.media_info.as_ref()).0,
            dates,
        });
    }
    let d = client.get_tv(tmdb_id).await?;
    let next = d.next_episode_to_air.as_ref();
    let last = d.last_episode_to_air.as_ref().filter(|e| {
        let aired = e.air_date.as_deref().and_then(parse_date);
        aired.is_some_and(|date| (today - date).num_days() <= PAST_DAYS)
    });
    let seasons: std::collections::BTreeSet<i64> = [next, last]
        .into_iter()
        .flatten()
        .filter_map(|e| e.season_number)
        .collect();
    let mut episodes: Vec<fjord_seerr::NextEpisode> = Vec::new();
    for season in seasons {
        match client.get_tv_season(tmdb_id, season).await {
            Ok(s) => episodes.extend(s.episodes),
            Err(e) => warn!("calendar: season {season} of tv {tmdb_id}: {e:#}"),
        }
    }
    // What the show's own answer says counts even when its season didn't come.
    episodes.extend(next.into_iter().chain(last).cloned());
    Ok(TitleDates {
        asked: Instant::now(),
        title: d.name,
        poster_path: d.poster_path,
        backdrop_path: d.backdrop_path,
        availability: media_availability(d.media_info.as_ref()).0,
        dates: episode_dates(&episodes),
    })
}

/// A title whose dates count, and why.
#[derive(Clone, Debug, PartialEq)]
struct Candidate {
    item_type: &'static str,
    id: String,
    on_watchlist: bool,
    requested: bool,
    in_library: bool,
}

type Key = (&'static str, String);

/// How many of the newest requests are asked for, per type.
const REQUESTS: u32 = 100;

/// Everybody's requests that aren't in the library yet; none when Seerr doesn't say.
async fn open_requests(client: &fjord_seerr::SeerrClient) -> std::collections::HashSet<Key> {
    match client.requested_not_available(REQUESTS).await {
        Ok((films, shows)) => {
            let keys = |list: Vec<fjord_seerr::MediaRequest>, item_type: &'static str| {
                list.into_iter()
                    .filter_map(|r| r.media?.tmdb_id)
                    .map(move |id| (item_type, id.to_string()))
            };
            keys(films, "DiscoverMovie")
                .chain(keys(shows, "DiscoverTv"))
                .collect()
        }
        Err(e) => {
            warn!("calendar: the requests: {e:#}");
            Default::default()
        }
    }
}

/// The watchlist, the requests, and every show in the library that still runs.
fn candidates(s: &FjordState, requests: &std::collections::HashSet<Key>) -> Vec<Candidate> {
    fn tmdb(items: &[fjord_api::models::MediaItem]) -> impl Iterator<Item = &String> {
        items.iter().filter_map(|i| i.provider_ids.get("Tmdb"))
    }
    let shows: std::collections::HashSet<&String> = tmdb(&s.all_series).collect();
    let films: std::collections::HashSet<&String> = tmdb(&s.all_movies).collect();
    let running = s
        .all_series
        .iter()
        .filter(|i| i.status.as_deref() == Some("Continuing"))
        .filter_map(|i| Some(("DiscoverTv", i.provider_ids.get("Tmdb")?.clone())));
    let keys: std::collections::BTreeSet<Key> = s
        .discover_watchlist_ids
        .iter()
        .chain(s.discover_known_requests.keys())
        .chain(requests)
        .cloned()
        .chain(running)
        .collect();
    keys.into_iter()
        .map(|key| Candidate {
            on_watchlist: s.discover_watchlist_ids.contains(&key),
            requested: requests.contains(&key) || s.discover_known_requests.contains_key(&key),
            in_library: if key.0 == "DiscoverTv" {
                shows.contains(&key.1)
            } else {
                films.contains(&key.1)
            },
            item_type: key.0,
            id: key.1,
        })
        .collect()
}

/// Why a title is in the calendar.
fn why_here(c: &Candidate, availability: &str) -> &'static str {
    if c.in_library || (c.item_type == "DiscoverMovie" && availability == "available") {
        "In your library"
    } else if c.requested || matches!(availability, "requested" | "processing") {
        "Requested"
    } else {
        "On your watchlist"
    }
}

/// Every known date of the candidates, soonest first.
fn entries_of(
    candidates: &[Candidate],
    titles: &std::collections::HashMap<(&'static str, String), TitleDates>,
    today: chrono::NaiveDate,
) -> Vec<CalendarEntry> {
    let mut all: Vec<CalendarEntry> = candidates
        .iter()
        .filter_map(|c| Some((c, titles.get(&(c.item_type, c.id.clone()))?)))
        // Blocklisting doesn't remove a title from the watchlist or the library's running shows.
        .filter(|(_, t)| t.availability != "blocklisted")
        .flat_map(|(c, t)| {
            t.dates
                .iter()
                .filter(|d| (today - d.date).num_days() <= PAST_DAYS)
                .map(move |d| CalendarEntry {
                    date: d.date,
                    tmdb_id: c.id.clone(),
                    item_type: c.item_type,
                    title: t.title.clone(),
                    poster_path: t.poster_path.clone(),
                    backdrop_path: t.backdrop_path.clone(),
                    on_watchlist: c.on_watchlist,
                    kind: d.kind,
                    episode_label: d.label.clone(),
                    season_start: d.season_start,
                    why: why_here(c, t.availability),
                })
        })
        .collect();
    // On a day a film or a season's start before the running shows' next episodes: the first one is
    // the day's picture.
    let ordinary = |e: &CalendarEntry| e.kind == CalendarEntryKind::Episode && !e.season_start;
    all.sort_by(|a, b| (a.date, ordinary(a), &a.title).cmp(&(b.date, ordinary(b), &b.title)));
    all
}

/// What the Coming Up rows show: from today on, of a show only its next episode.
fn upcoming(entries: &[CalendarEntry], today: chrono::NaiveDate) -> Vec<CalendarEntry> {
    let mut shows = std::collections::HashSet::new();
    entries
        .iter()
        .filter(|e| e.date >= today)
        .filter(|e| e.kind != CalendarEntryKind::Episode || shows.insert(&e.tmdb_id))
        .cloned()
        .collect()
}

/// The calendar's next build, without a Seerr connection none. Called when the library's series have
/// arrived: at a start the watchlist's own build comes seconds before them.
pub(crate) fn spawn_calendar_build(
    state: &Arc<Mutex<FjordState>>,
    ww: &Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    if state.lock().unwrap().seerr_client.is_some() {
        rt.spawn(build_calendar_entries(Arc::clone(state), ww.clone()));
    }
}

/// Fills `discover_calendar_entries` and shows it: the Coming Up rows and an open calendar.
pub(crate) async fn build_calendar_entries(state: Arc<Mutex<FjordState>>, ww: Weak<MainWindow>) {
    // One after the other: two at a time (Discover's first visit starts two) would ask for the same.
    static BUILDING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let building = BUILDING.lock().await;
    let Some(client) = state.lock().unwrap().seerr_client.clone() else {
        return;
    };
    let requests = open_requests(&client).await;
    let candidates = candidates(&state.lock().unwrap(), &requests);
    let missing: Vec<(&'static str, i64)> = {
        let s = state.lock().unwrap();
        candidates
            .iter()
            .filter(|c| {
                let known = s.calendar_titles.get(&(c.item_type, c.id.clone()));
                known.is_none_or(|t| t.asked.elapsed() > TITLE_KEEP)
            })
            .filter_map(|c| Some((c.item_type, c.id.parse().ok()?)))
            .collect()
    };
    let started = Instant::now();
    let asked = missing.len();
    let today = chrono::Local::now().date_naive();
    let mut titles = Vec::new();
    if !missing.is_empty() {
        let region: Arc<str> = resolve_discover_region(&client, &state).await.into();
        let sem = Arc::new(tokio::sync::Semaphore::new(6));
        let mut set = tokio::task::JoinSet::new();
        for (item_type, tmdb_id) in missing {
            let (client, sem, region) = (client.clone(), Arc::clone(&sem), Arc::clone(&region));
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                match ask_title(&client, item_type, tmdb_id, &region, today).await {
                    Ok(t) => Some(((item_type, tmdb_id.to_string()), t)),
                    Err(e) => {
                        warn!("calendar: {item_type} {tmdb_id}: {e:#}");
                        None
                    }
                }
            });
        }
        while let Some(res) = set.join_next().await {
            titles.extend(res.ok().flatten());
        }
    }
    let entries = {
        let mut s = state.lock().unwrap();
        if !crate::seerr_auth::is_connection(&s, &client) {
            return; // another profile by now
        }
        s.calendar_titles.extend(titles);
        let entries = entries_of(&candidates, &s.calendar_titles, today);
        s.discover_calendar_entries = entries.clone();
        entries
    };
    let next = upcoming(&entries, today);
    debug!(
        "seerr: calendar -> {} title(s), {asked} asked for in {:.1}s; {} date(s), {} coming up",
        candidates.len(),
        started.elapsed().as_secs_f32(),
        entries.len(),
        next.len()
    );
    push_coming_up_row(&ww, &state, &client, &next);
    let (state2, ww2, rt) = (
        Arc::clone(&state),
        ww.clone(),
        tokio::runtime::Handle::current(),
    );
    on_ui_while_connected(&ww, &state, &client, move |g| {
        g.set_calendar_loading(false);
        if g.get_show_calendar() {
            push_calendar_view(g, &state2.lock().unwrap());
            load_calendar_pictures(&state2, &ww2, &rt);
        }
    });
    drop(building); // the next build needn't wait for pictures
    fetch_coming_up_posters(ww, &next).await;
}

/// A release as a card of the Coming Up rows.
fn calendar_entry_to_card(e: &CalendarEntry) -> CardItem {
    CardItem {
        id: e.tmdb_id.as_str().into(),
        item_type: e.item_type.into(),
        title: e.title.as_str().into(),
        subtitle: format!("{} · {}", e.date.format("%b %-d"), e.what()).into(),
        on_watchlist: e.on_watchlist,
        ..Default::default()
    }
}

/// Fills the Coming Up rows from `entries` (`upcoming`), at most `COMING_UP_PREVIEW_CAP` of them, on
/// Discover with the "Full Calendar" card (id "") in front. Text first; `fetch_coming_up_posters`
/// patches the posters in afterward. Called from a Tokio task: the `CardItem`s are built inside the
/// closure that runs on the UI thread.
fn push_coming_up_row(
    ww: &Weak<MainWindow>,
    state: &Arc<Mutex<FjordState>>,
    client: &Arc<fjord_seerr::SeerrClient>,
    entries: &[CalendarEntry],
) {
    let entries: Vec<CalendarEntry> = entries
        .iter()
        .take(COMING_UP_PREVIEW_CAP)
        .cloned()
        .collect();
    on_ui_while_connected(ww, state, client, move |g| {
        // Home/TV/Movies dashboard rows: the same mixed/movies/tv split as the Watchlist
        // rows, without the "Full Calendar" card (that one is Discover's).
        let mixed: Vec<CardItem> = entries.iter().map(calendar_entry_to_card).collect();
        let movies: Vec<CardItem> = mixed
            .iter()
            .filter(|c| c.item_type.as_str() == "DiscoverMovie")
            .cloned()
            .collect();
        let tv: Vec<CardItem> = mixed
            .iter()
            .filter(|c| c.item_type.as_str() == "DiscoverTv")
            .cloned()
            .collect();
        // The way to the whole calendar comes first, next to what's soonest.
        let calendar = CardItem {
            id: "".into(),
            item_type: "".into(),
            // U+1F5D3 (🗓) is in Noto Sans Symbols 2 (U+1F4C5 📅 is in no bundled font); MediaCard
            // pins this card's title (id "") to it — a glyph the text font lacks otherwise costs a
            // system font search inside the frame that first draws it.
            title: "🗓".into(),
            subtitle: "Full Calendar".into(),
            ..Default::default()
        };
        let cards: Vec<CardItem> = std::iter::once(calendar)
            .chain(mixed.iter().cloned())
            .collect();
        debug!(
            "seerr: push_coming_up_row -> {} card(s) (mixed={} movies={} tv={})",
            cards.len(),
            mixed.len(),
            movies.len(),
            tv.len()
        );
        g.set_discover_coming_up(crate::apply_cards_preserving_identity(
            &g.get_discover_coming_up(),
            cards,
        ));
        g.set_discover_coming_up_mixed(crate::apply_cards_preserving_identity(
            &g.get_discover_coming_up_mixed(),
            mixed,
        ));
        g.set_discover_coming_up_movies(crate::apply_cards_preserving_identity(
            &g.get_discover_coming_up_movies(),
            movies,
        ));
        g.set_discover_coming_up_tv(crate::apply_cards_preserving_identity(
            &g.get_discover_coming_up_tv(),
            tv,
        ));
    });
}

/// Patches posters onto the committed Coming Up rows (bounded concurrency, like
/// `refresh_requested_row`'s poster pass), by id + item_type: a title can sit at another index in each
/// list, and a film with two releases to come is in the row twice.
async fn fetch_coming_up_posters(ww: Weak<MainWindow>, entries: &[CalendarEntry]) {
    let mut asked = std::collections::HashSet::new();
    let poster_jobs: Vec<(String, String, String)> = entries
        .iter()
        .take(COMING_UP_PREVIEW_CAP)
        .filter(|e| asked.insert((e.item_type, &e.tmdb_id)))
        .filter_map(|e| {
            let path = e.poster_path.clone()?;
            Some((e.item_type.to_string(), e.tmdb_id.clone(), path))
        })
        .collect();
    if poster_jobs.is_empty() {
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
    for (item_type, tmdb_id, poster_path) in poster_jobs {
        let http = http.clone();
        let sem = Arc::clone(&sem);
        set.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let cache_key = format!(
                "{}-{}",
                if item_type == "DiscoverMovie" {
                    "movie"
                } else {
                    "tv"
                },
                tmdb_id
            );
            let bytes = fetch_tmdb_image(&http, TMDB_POSTER_BASE, &poster_path, &cache_key).await?;
            let buf = decode_poster_buffer(&bytes)?;
            Some((item_type, tmdb_id, buf))
        });
    }
    while let Some(res) = set.join_next().await {
        let Ok(Some((item_type, tmdb_id, buf))) = res else {
            continue;
        };
        let ww2 = ww.clone();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(w) = ww2.upgrade() else { return };
            let g = AppState::get(&w);
            for model in [
                g.get_discover_coming_up(),
                g.get_discover_coming_up_mixed(),
                g.get_discover_coming_up_movies(),
                g.get_discover_coming_up_tv(),
            ] {
                for i in 0..model.row_count() {
                    if let Some(mut card) = model.row_data(i)
                        && card.id.as_str() == tmdb_id
                        && card.item_type.as_str() == item_type
                    {
                        card.poster = slint::Image::from_rgba8(buf.clone());
                        card.has_poster = true;
                        model.set_row_data(i, card);
                    }
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(m: u32, d: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(2027, m, d).unwrap()
    }

    fn episodes(json: serde_json::Value) -> Vec<fjord_seerr::NextEpisode> {
        serde_json::from_value::<fjord_seerr::SeasonEpisodes>(json)
            .unwrap()
            .episodes
    }

    #[test]
    fn a_season_gives_a_date_per_day() {
        let weekly = episodes(serde_json::json!({ "episodes": [
            { "airDate": "2027-01-07", "seasonNumber": 2, "episodeNumber": 1, "name": "The Start" },
            { "airDate": "2027-01-14", "seasonNumber": 2, "episodeNumber": 2, "name": "Episode 2" },
            { "airDate": null, "seasonNumber": 2, "episodeNumber": 3, "name": "Episode 3" },
            { "airDate": "", "seasonNumber": 2, "episodeNumber": 4 },
            // The show's own answer, once more.
            { "airDate": "2027-01-07", "seasonNumber": 2, "episodeNumber": 1, "name": "The Start" },
        ]}));
        let dates = episode_dates(&weekly);
        let labels: Vec<_> = dates
            .iter()
            .map(|d| (d.date, d.label.as_deref().unwrap(), d.season_start))
            .collect();
        assert_eq!(
            labels,
            [
                (date(1, 7), "S2E1 — The Start", true),
                (date(1, 14), "S2E2", false)
            ]
        );
        let at_once = episodes(
            serde_json::json!({ "episodes": (1..=8).map(|n| serde_json::json!(
            { "airDate": "2027-02-05", "seasonNumber": 1, "episodeNumber": n, "name": "x" }
        )).collect::<Vec<_>>() }),
        );
        let dates = episode_dates(&at_once);
        assert_eq!(dates.len(), 1);
        assert_eq!(dates[0].label.as_deref(), Some("S1E1–E8 · 8 episodes"));
    }

    fn title(name: &str, availability: &'static str, dates: Vec<TitleDate>) -> TitleDates {
        TitleDates {
            asked: Instant::now(),
            title: name.into(),
            poster_path: None,
            backdrop_path: None,
            availability,
            dates,
        }
    }

    #[test]
    fn whats_known_of_whom_and_what_the_rows_show() {
        let mut s = FjordState::new();
        let series = |id: &str, status: &str| -> fjord_api::models::MediaItem {
            serde_json::from_value(serde_json::json!({
                "Id": format!("j{id}"), "Name": id, "Type": "Series", "Status": status,
                "ProviderIds": { "Tmdb": id },
            }))
            .unwrap()
        };
        s.all_series = vec![series("10", "Continuing"), series("11", "Ended")];
        for i in 0..30 {
            s.discover_watchlist_ids
                .insert(("DiscoverMovie", (100 + i).to_string()));
        }
        s.discover_watchlist_ids.insert(("DiscoverTv", "11".into()));
        let requests = std::collections::HashSet::from([("DiscoverTv", "12".to_string())]);
        let found = candidates(&s, &requests);
        // Everything on the watchlist, whatever its length, the library's running show and what's
        // requested.
        assert_eq!(found.len(), 33);
        assert!(
            found
                .iter()
                .any(|c| c.id == "12" && c.requested && !c.in_library)
        );
        assert!(
            found
                .iter()
                .any(|c| c.id == "10" && c.in_library && !c.on_watchlist)
        );
        assert!(
            found
                .iter()
                .any(|c| c.id == "11" && c.in_library && c.on_watchlist)
        );

        let episode = |d, n| TitleDate {
            date: d,
            kind: CalendarEntryKind::Episode,
            label: Some(format!("S1E{n}")),
            season_start: n == 1,
        };
        let film = |d, kind| TitleDate {
            date: d,
            kind,
            label: None,
            season_start: false,
        };
        let titles = std::collections::HashMap::from([
            (
                ("DiscoverTv", "10".to_string()),
                title(
                    "A Show",
                    "partial",
                    vec![
                        episode(date(1, 5), 1),
                        episode(date(1, 12), 2),
                        episode(date(1, 19), 3),
                    ],
                ),
            ),
            (
                ("DiscoverMovie", "100".to_string()),
                title(
                    "Some Film",
                    "",
                    vec![
                        film(date(1, 12), CalendarEntryKind::Theatrical),
                        film(date(3, 1), CalendarEntryKind::Digital),
                        film(
                            chrono::NaiveDate::from_ymd_opt(2020, 1, 1).unwrap(),
                            CalendarEntryKind::Physical,
                        ),
                    ],
                ),
            ),
            (
                ("DiscoverMovie", "101".to_string()),
                title(
                    "Hidden",
                    "blocklisted",
                    vec![film(date(1, 12), CalendarEntryKind::Digital)],
                ),
            ),
        ]);
        let today = date(1, 10);
        let all = entries_of(&found, &titles, today);
        let seen: Vec<_> = all
            .iter()
            .map(|e| (e.date, e.title.as_str(), e.what(), e.why))
            .collect();
        // On the 12th the film comes before the running show's next episode.
        assert_eq!(
            seen,
            [
                (date(1, 5), "A Show", "S1E1", "In your library"),
                (date(1, 12), "Some Film", "In Theaters", "On your watchlist"),
                (date(1, 12), "A Show", "S1E2", "In your library"),
                (date(1, 19), "A Show", "S1E3", "In your library"),
                (date(3, 1), "Some Film", "Streaming", "On your watchlist"),
            ]
        );
        // The rows: of the show only the next one.
        let next: Vec<_> = upcoming(&all, today)
            .iter()
            .map(|e| (e.date, e.what().to_string()))
            .collect();
        assert_eq!(
            next,
            [
                (date(1, 12), "In Theaters".to_string()),
                (date(1, 12), "S1E2".to_string()),
                (date(3, 1), "Streaming".to_string()),
            ]
        );
    }
}
