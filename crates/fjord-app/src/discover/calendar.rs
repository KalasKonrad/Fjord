// ── fjord-app · discover/calendar.rs ─────────────────────────────────────────
//   The calendar page (calendar.slint): a month of days with pictures, and beside it what comes out
//   on the selected day and after it. Its releases are FjordState.discover_calendar_entries
//   (coming_up.rs). It's beside the sidebar (CALENDAR_NAV) or over the window from Discover
//   (show-calendar, on_its_own); calendar_shown: either of them.
//   week_start / week_start_of   the week's first day, from the system's locale (LC_ALL, LC_TIME, LANG)
//   month_days                   the days a month's page shows: whole weeks, the neighbours' days too
//   agenda                       the releases beside the month: the day's, then the following ones
//                                with a heading per day
//   day_note                     "Tomorrow · 2 releases"
//   push_calendar_view           the page for the selected day (calendar-year/-month/-day): title,
//                                day names, calendar-cells, calendar-rows. Changes only what differs
//                                (sync_model), so a picture that arrives doesn't rebuild the month
//   select_day / move_days       another day, also in another month
//   show_todays_calendar         on arriving at either: today, its pictures, then a fresh build, at most
//                                one a minute (the sidebar's cursor only passes by)
//   open_calendar                from Coming Up's first card
//   load_calendar_pictures       a wide picture (days) and a poster (list) per title, nearest first;
//                                kept in PICTURES (UI thread) until forget_calendar_pictures
//   handle_key_calendar          keys: 0 the buttons, 1 the days (Left/Right a day, Up/Down a week,
//                                through the months), 2 the list. OK on a day with one release opens
//                                it, else goes to the list; Back: list → days → closed, or the
//                                sidebar, whose keys are here too while it has them
// ─────────────────────────────────────────────────────────────────────────────
use super::*;
use crate::{CalendarCell, CalendarRow};
use chrono::{Datelike, Days, NaiveDate, Weekday};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

/// The calendar's entry in the sidebar (AppState.active-nav).
pub(crate) const CALENDAR_NAV: i32 = 8;

const ZONE_BUTTONS: i32 = 0;
const ZONE_DAYS: i32 = 1;
const ZONE_LIST: i32 = 2;
const BUTTON_BACK: i32 = 0;
const BUTTON_PREV: i32 = 1;
const BUTTON_NEXT: i32 = 2;
const BUTTON_TODAY: i32 = 3;

/// The list shows all of the selected day's releases, then the following up to this many.
const LIST_LEN: usize = 14;

/// Width of a TMDB picture that fills a day.
const TMDB_WIDE_BASE: &str = "https://image.tmdb.org/t/p/w780";

fn today() -> NaiveDate {
    chrono::Local::now().date_naive()
}

fn week_start() -> Weekday {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty());
    week_start_of(&locale.unwrap_or_default())
}

/// CLDR's first day of the week for the locale's country ("sv_SE.UTF-8"): Monday in most of the
/// world, also without a country.
fn week_start_of(locale: &str) -> Weekday {
    const SUNDAY: &str = "AG AS BD BR BS BT BW BZ CA CO DM DO ET GT GU HK HN ID IL IN JM JP KE KH KR \
                          LA MH MM MO MT MX MZ NI NP PA PE PH PK PR PT PY SA SG SV TH TT TW UM US VE \
                          VI WS YE ZA ZW";
    const SATURDAY: &str = "AE AF BH DJ DZ EG IQ IR JO KW LY OM QA SD SY";
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    let country = name.split('_').nth(1).unwrap_or_default();
    if country.is_empty() {
        Weekday::Mon
    } else if SUNDAY.split_whitespace().any(|c| c == country) {
        Weekday::Sun
    } else if SATURDAY.split_whitespace().any(|c| c == country) {
        Weekday::Sat
    } else {
        Weekday::Mon
    }
}

/// The days shown for a month: from the `start` on or before the 1st, whole weeks.
fn month_days(year: i32, month: u32, start: Weekday) -> Vec<NaiveDate> {
    let Some(first) = NaiveDate::from_ymd_opt(year, month, 1) else {
        return Vec::new();
    };
    let lead = (7 + first.weekday().num_days_from_monday() - start.num_days_from_monday()) % 7;
    let Some(from) = first.checked_sub_days(Days::new(lead.into())) else {
        return Vec::new();
    };
    from.iter_weeks()
        .take_while(|week| *week <= first || (week.year(), week.month()) == (year, month))
        .flat_map(|week| week.iter_days().take(7))
        .collect()
}

/// The list beside the month: a row is a release, or the heading of a later day.
#[derive(Debug, PartialEq)]
enum Line<'a> {
    Day(NaiveDate),
    Release(&'a CalendarEntry),
}

fn agenda(entries: &[CalendarEntry], day: NaiveDate) -> Vec<Line<'_>> {
    let mut lines = Vec::new();
    let mut shown = day;
    for (i, e) in entries.iter().filter(|e| e.date >= day).enumerate() {
        if e.date != shown {
            if i >= LIST_LEN {
                break;
            }
            shown = e.date;
            lines.push(Line::Day(e.date));
        }
        lines.push(Line::Release(e));
    }
    lines
}

fn day_name(day: NaiveDate, today: NaiveDate) -> String {
    let format = if day.year() == today.year() {
        "%A, %B %-d"
    } else {
        "%A, %B %-d, %Y"
    };
    day.format(format).to_string()
}

fn day_note(day: NaiveDate, today: NaiveDate, releases: usize) -> String {
    let when = match (day - today).num_days() {
        0 => "Today".to_string(),
        1 => "Tomorrow".to_string(),
        -1 => "Yesterday".to_string(),
        n if n > 0 => format!("In {n} days"),
        n => format!("{} days ago", -n),
    };
    match releases {
        0 => format!("{when} · No releases"),
        n => format!(
            "{when} · {}",
            crate::plural(n as u64, "release", "releases")
        ),
    }
}

// ── Pictures ─────────────────────────────────────────────────────────────────

/// A title's two pictures, by their cache names: "movie-1-wide" for a day, "movie-1" (the one the
/// Coming Up cards use) for the list.
fn picture_names(e: &CalendarEntry) -> [String; 2] {
    let kind = if e.item_type == "DiscoverMovie" {
        "movie"
    } else {
        "tv"
    };
    [
        format!("{kind}-{}-wide", e.tmdb_id),
        format!("{kind}-{}", e.tmdb_id),
    ]
}

thread_local! {
    /// The UI thread's pictures: None while it's on its way. (slint::Image can't leave that thread,
    /// and one handle per picture keeps its texture.)
    static PICTURES: RefCell<HashMap<String, Option<slint::Image>>> = RefCell::default();
}

fn picture(name: &str) -> Option<slint::Image> {
    PICTURES.with_borrow(|p| p.get(name).cloned().flatten())
}

/// For the next session (session.rs).
pub(crate) fn forget_calendar_pictures() {
    PICTURES.with_borrow_mut(HashMap::clear);
}

/// Fetches the pictures the calendar's titles lack, the nearest to today first. UI thread.
pub(crate) fn load_calendar_pictures(
    state: &Arc<Mutex<FjordState>>,
    ww: &Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    let today = today();
    let (client, mut entries) = {
        let s = state.lock().unwrap();
        let Some(client) = s.seerr_client.clone() else {
            return;
        };
        (client, s.discover_calendar_entries.clone())
    };
    entries.sort_by_key(|e| (e.date - today).num_days().abs());
    let mut jobs: Vec<(String, &'static str, String, u32)> = Vec::new();
    PICTURES.with_borrow_mut(|pictures| {
        let names: HashSet<String> = entries.iter().flat_map(picture_names).collect();
        pictures.retain(|name, _| names.contains(name));
        for e in entries {
            let [wide, poster] = picture_names(&e);
            for (name, base, path, size) in [
                (wide, TMDB_WIDE_BASE, e.backdrop_path, 512),
                (poster, TMDB_POSTER_BASE, e.poster_path, 300),
            ] {
                if let Some(path) = path
                    && !pictures.contains_key(&name)
                {
                    pictures.insert(name.clone(), None);
                    jobs.push((name, base, path, size));
                }
            }
        }
    });
    if jobs.is_empty() {
        return;
    }
    debug!("calendar: {} picture(s) to load", jobs.len());
    let (state, ww) = (Arc::clone(state), ww.clone());
    rt.spawn(async move {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .unwrap_or_default();
        let sem = Arc::new(tokio::sync::Semaphore::new(6));
        let mut set = tokio::task::JoinSet::new();
        for (name, base, path, size) in jobs {
            let (http, sem) = (http.clone(), Arc::clone(&sem));
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let bytes = fetch_tmdb_image(&http, base, &path, &name).await;
                let decode =
                    move || bytes.and_then(|bytes| crate::poster::decode_scaled(&bytes, size));
                let buffer = tokio::task::spawn_blocking(decode).await.ok().flatten();
                (name, buffer)
            });
        }
        while let Some(res) = set.join_next().await {
            let Ok((name, buffer)) = res else { continue };
            let state2 = Arc::clone(&state);
            on_ui_while_connected(&ww, &state, &client, move |g| {
                PICTURES.with_borrow_mut(|pictures| match buffer {
                    // Forgotten since (another profile, or no longer a title of the calendar's).
                    _ if !pictures.contains_key(&name) => {}
                    Some(b) => {
                        pictures.insert(name, Some(slint::Image::from_rgba8(b)));
                    }
                    // Tried again when the calendar opens the next time.
                    None => {
                        pictures.remove(&name);
                    }
                });
                if calendar_shown(g) {
                    push_calendar_view(g, &state2.lock().unwrap());
                }
            });
        }
    });
}

// ── The page ─────────────────────────────────────────────────────────────────

/// Over the window, with its own Back button.
fn on_its_own(g: &AppState) -> bool {
    g.get_show_calendar()
}

pub(crate) fn calendar_shown(g: &AppState) -> bool {
    on_its_own(g) || g.get_active_nav() == CALENDAR_NAV
}

/// The keys are in the page, not in the sidebar beside it.
fn has_keys(g: &AppState) -> bool {
    on_its_own(g) || g.get_focused_section() >= 0
}

/// A click or key goes into the page.
fn take_keys(g: &AppState) {
    if !on_its_own(g) {
        g.set_focused_section(0);
    }
}

/// Back: to the sidebar, or what the page was opened from.
fn leave(g: &AppState) {
    if on_its_own(g) {
        g.set_show_calendar(false);
    } else {
        g.set_focused_section(-1);
    }
}

fn selected_day(g: &AppState) -> NaiveDate {
    NaiveDate::from_ymd_opt(
        g.get_calendar_year(),
        g.get_calendar_month() as u32,
        g.get_calendar_day() as u32,
    )
    .unwrap_or_else(today)
}

/// `rows` in the model that's shown, changing only the rows that differ; a new model when there are
/// more or fewer.
fn sync_model<T: Clone + PartialEq + 'static>(shown: ModelRc<T>, rows: Vec<T>) -> ModelRc<T> {
    if shown.row_count() != rows.len() || shown.as_any().downcast_ref::<VecModel<T>>().is_none() {
        return ModelRc::new(VecModel::from(rows));
    }
    for (i, row) in rows.into_iter().enumerate() {
        if shown.row_data(i).as_ref() != Some(&row) {
            shown.set_row_data(i, row);
        }
    }
    shown
}

pub(crate) fn push_calendar_view(g: &AppState, s: &FjordState) {
    show_calendar(g, &s.discover_calendar_entries, today(), week_start());
}

fn show_calendar(g: &AppState, entries: &[CalendarEntry], today: NaiveDate, start: Weekday) {
    let day = selected_day(g);
    let days = month_days(day.year(), day.month(), start);
    g.set_calendar_title(day.format("%B %Y").to_string().into());
    let names: Vec<slint::SharedString> = days
        .iter()
        .take(7)
        .map(|d| d.format("%a").to_string().into())
        .collect();
    g.set_calendar_week_days(sync_model(g.get_calendar_week_days(), names));

    let mut by_day: HashMap<NaiveDate, Vec<&CalendarEntry>> = HashMap::new();
    for e in entries {
        by_day.entry(e.date).or_default().push(e);
    }
    let cells: Vec<CalendarCell> = days
        .iter()
        .map(|d| {
            let releases = by_day.get(d).map(Vec::as_slice).unwrap_or_default();
            let first = releases.first();
            let wide = first.and_then(|e| picture(&picture_names(e)[0]));
            CalendarCell {
                day: d.day() as i32,
                today: *d == today,
                past: *d < today,
                other_month: d.month() != day.month(),
                count: releases.len() as i32,
                title: first.map(|e| e.title.as_str()).unwrap_or_default().into(),
                // Only its number ("S2E4"): a day has no room for the name.
                what: first
                    .map(|e| e.what().split(" — ").next().unwrap_or_default())
                    .unwrap_or_default()
                    .into(),
                has_picture: wide.is_some(),
                picture: wide.unwrap_or_default(),
            }
        })
        .collect();
    g.set_calendar_cells(sync_model(g.get_calendar_cells(), cells));
    let cell_of = |d: NaiveDate| days.iter().position(|x| *x == d).map_or(-1, |i| i as i32);
    g.set_calendar_cursor(cell_of(day));

    g.set_calendar_day_title(day_name(day, today).into());
    let count = by_day.get(&day).map_or(0, Vec::len);
    g.set_calendar_day_note(day_note(day, today, count).into());
    // The list keeps its place on the same release while the data changes around it.
    let before = g
        .get_calendar_rows()
        .row_data(g.get_calendar_row() as usize)
        .map(|r| (r.id, r.item_type, r.cell));
    let mut headings = 0;
    let rows: Vec<CalendarRow> = agenda(entries, day)
        .into_iter()
        .map(|line| match line {
            Line::Day(d) => {
                headings += 1;
                CalendarRow {
                    heading: day_name(d, today).into(),
                    headings: headings - 1,
                    cell: cell_of(d),
                    ..Default::default()
                }
            }
            Line::Release(e) => {
                let poster = picture(&picture_names(e)[1]);
                CalendarRow {
                    id: e.tmdb_id.as_str().into(),
                    item_type: e.item_type.into(),
                    title: e.title.as_str().into(),
                    what: e.what().into(),
                    why: e.why.into(),
                    season_start: e.season_start,
                    has_poster: poster.is_some(),
                    poster: poster.unwrap_or_default(),
                    headings,
                    cell: cell_of(e.date),
                    ..Default::default()
                }
            }
        })
        .collect();
    let release = |r: &CalendarRow| r.heading.is_empty();
    let row = rows
        .iter()
        .position(|r| {
            release(r)
                && Some((&r.id, &r.item_type, &r.cell))
                    == before.as_ref().map(|b| (&b.0, &b.1, &b.2))
        })
        .or_else(|| rows.iter().position(release));
    g.set_calendar_row(row.map_or(0, |r| r as i32));
    if row.is_none() && g.get_calendar_zone() == ZONE_LIST {
        g.set_calendar_zone(ZONE_DAYS);
    }
    g.set_calendar_rows(sync_model(g.get_calendar_rows(), rows));
}

fn select_day(g: &AppState, state: &Arc<Mutex<FjordState>>, day: NaiveDate) {
    g.set_calendar_year(day.year());
    g.set_calendar_month(day.month() as i32);
    g.set_calendar_day(day.day() as i32);
    g.set_calendar_row(-1); // the day's first release
    push_calendar_view(g, &state.lock().unwrap());
}

pub(crate) fn move_days(g: &AppState, state: &Arc<Mutex<FjordState>>, days: i32) {
    let day = selected_day(g);
    if let Some(day) = day.checked_add_signed(chrono::Duration::days(days.into())) {
        select_day(g, state, day);
    }
}

/// On arriving at the page: today, from what's known, and a fresh build behind it.
pub(crate) fn show_todays_calendar(
    g: &AppState,
    state: &Arc<Mutex<FjordState>>,
    ww: &Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    g.set_calendar_zone(ZONE_DAYS);
    select_day(g, state, today());
    if state.lock().unwrap().seerr_client.is_none() {
        return;
    }
    load_calendar_pictures(state, ww, rt);
    if crate::should_revalidate(state, "calendar") {
        g.set_calendar_loading(true); // until the build is through
        ensure_discover_watchlist(Arc::clone(state), ww.clone(), rt.clone());
        // Which films are in the library, for their own pages.
        spawn_movies_list_fetch(Arc::clone(state), ww.clone(), rt.clone(), false);
        spawn_calendar_build(state, ww, rt);
    }
}

pub(crate) fn open_calendar(
    g: &AppState,
    state: &Arc<Mutex<FjordState>>,
    ww: &Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
) {
    show_todays_calendar(g, state, ww, rt);
    crate::keys::open_screen(g, crate::keys::StackScreen::Calendar);
}

/// One of the buttons at the top, by mouse or key.
pub(crate) fn press_calendar_button(g: &AppState, state: &Arc<Mutex<FjordState>>, button: i32) {
    take_keys(g);
    g.set_calendar_zone(ZONE_BUTTONS);
    g.set_calendar_button(button);
    let day = selected_day(g);
    let month = chrono::Months::new(1);
    let day = match button {
        BUTTON_BACK => {
            leave(g);
            return;
        }
        BUTTON_PREV => day.checked_sub_months(month),
        BUTTON_NEXT => day.checked_add_months(month),
        _ => {
            g.set_calendar_zone(ZONE_DAYS);
            Some(today())
        }
    };
    if let Some(day) = day {
        select_day(g, state, day);
    }
}

/// A click on a day selects it, one on the selected day is its OK.
pub(crate) fn pick_calendar_cell(g: &AppState, state: &Arc<Mutex<FjordState>>, cell: i32) {
    let before = g.get_calendar_cursor();
    if cell == before && has_keys(g) && g.get_calendar_zone() == ZONE_DAYS {
        confirm_day(g);
        return;
    }
    take_keys(g);
    g.set_calendar_zone(ZONE_DAYS);
    move_days(g, state, cell - before);
}

/// OK on the selected day: its one release opens, several are in the list; so is what comes after a
/// day without any.
fn confirm_day(g: &AppState) {
    let cell = g
        .get_calendar_cells()
        .row_data(g.get_calendar_cursor() as usize);
    if g.get_calendar_rows().row_count() == 0 {
        return;
    }
    if cell.is_some_and(|c| c.count == 1) {
        g.invoke_calendar_open_row(g.get_calendar_row());
    } else {
        g.set_calendar_zone(ZONE_LIST);
    }
}

pub(crate) fn handle_key_calendar(action: &Action, g: &AppState) -> bool {
    if !has_keys(g) {
        match action {
            Action::Up => crate::browse::sidebar_nav(g, -1),
            Action::Down => crate::browse::sidebar_nav(g, 1),
            Action::Right | Action::Confirm => {
                take_keys(g);
                g.set_calendar_zone(ZONE_DAYS);
            }
            _ => return false,
        }
        return true;
    }
    if *action == Action::Back && g.get_calendar_zone() != ZONE_LIST {
        leave(g);
        return true;
    }
    match g.get_calendar_zone() {
        ZONE_BUTTONS => {
            let button = g.get_calendar_button();
            match action {
                // The sidebar is left of its page's first button.
                Action::Left if button <= BUTTON_PREV && !on_its_own(g) => leave(g),
                Action::Left => g.set_calendar_button((button - 1).max(BUTTON_BACK)),
                Action::Right => g.set_calendar_button((button + 1).min(BUTTON_TODAY)),
                Action::Down => g.set_calendar_zone(ZONE_DAYS),
                Action::Confirm => g.invoke_calendar_press(button),
                _ => return false,
            }
        }
        ZONE_LIST => {
            let rows = g.get_calendar_rows();
            let row = g.get_calendar_row();
            let release = |r: &i32| {
                let row = rows.row_data(*r as usize);
                row.is_some_and(|r| r.heading.is_empty())
            };
            match action {
                Action::Up => {
                    if let Some(r) = (0..row).rev().find(release) {
                        g.set_calendar_row(r);
                    }
                }
                Action::Down => match (row + 1..rows.row_count() as i32).find(release) {
                    Some(r) => g.set_calendar_row(r),
                    None => return false,
                },
                Action::Left | Action::Back => g.set_calendar_zone(ZONE_DAYS),
                Action::Right => {}
                Action::Confirm => g.invoke_calendar_open_row(row),
                _ => return false,
            }
        }
        _ => match action {
            Action::Left => g.invoke_calendar_move(-1),
            Action::Right => g.invoke_calendar_move(1),
            Action::Up if g.get_calendar_cursor() < 7 => {
                g.set_calendar_zone(ZONE_BUTTONS);
                g.set_calendar_button(BUTTON_NEXT);
            }
            Action::Up => g.invoke_calendar_move(-7),
            Action::Down => g.invoke_calendar_move(7),
            Action::Confirm => confirm_day(g),
            _ => return false,
        },
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn date(y: i32, m: u32, d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, d).unwrap()
    }

    fn release(day: NaiveDate, title: &str) -> CalendarEntry {
        CalendarEntry {
            date: day,
            tmdb_id: title.len().to_string(),
            item_type: "DiscoverTv",
            title: title.into(),
            poster_path: None,
            backdrop_path: None,
            on_watchlist: false,
            kind: CalendarEntryKind::Episode,
            episode_label: Some("S2E4 — The Name".into()),
            season_start: false,
            why: "In your library",
        }
    }

    #[test]
    fn the_week_starts_as_the_country_says() {
        for (locale, start) in [
            ("sv_SE.UTF-8", Weekday::Mon),
            ("en_US.UTF-8", Weekday::Sun),
            ("en_GB", Weekday::Mon),
            ("pt_BR.utf8@x", Weekday::Sun),
            ("ar_EG.UTF-8", Weekday::Sat),
            ("C.UTF-8", Weekday::Mon),
            ("", Weekday::Mon),
        ] {
            assert_eq!(week_start_of(locale), start, "{locale:?}");
        }
    }

    #[test]
    fn a_month_is_whole_weeks() {
        // January 2027 starts on a Friday.
        let days = month_days(2027, 1, Weekday::Mon);
        assert_eq!(days.len(), 35);
        assert_eq!(days[0], date(2026, 12, 28));
        assert_eq!(days[34], date(2027, 1, 31));
        let days = month_days(2027, 1, Weekday::Sun);
        assert_eq!((days.len(), days[0]), (42, date(2026, 12, 27)));
        // February 2027 begins on a Monday and has 28 days.
        assert_eq!(month_days(2027, 2, Weekday::Mon).len(), 28);
        for month in 1..=12 {
            for start in [Weekday::Mon, Weekday::Sun, Weekday::Sat] {
                let days = month_days(2028, month, start);
                assert_eq!((days.len() % 7, days[0].weekday()), (0, start));
                assert!(days.contains(&date(2028, month, 1)));
                let last = date(2028, month, 1) + chrono::Months::new(1) - Days::new(1);
                assert!(days.contains(&last) && days.len() <= 42);
            }
        }
    }

    #[test]
    fn the_list_has_the_day_and_what_follows() {
        let d = |n| date(2027, 1, n);
        let entries = [
            release(d(3), "a"),
            release(d(5), "bb"),
            release(d(5), "ccc"),
            release(d(9), "dddd"),
        ];
        let [_, b, c, e] = &entries;
        use Line::{Day, Release};
        assert_eq!(
            agenda(&entries, d(5)),
            [Release(b), Release(c), Day(d(9)), Release(e)]
        );
        // An empty day: what comes after it, with its day.
        assert_eq!(agenda(&entries, d(6)), [Day(d(9)), Release(e)]);
        assert!(agenda(&entries, d(10)).is_empty());
        // The selected day in full, the rest only up to the list's length — never half a day.
        let many: Vec<_> = (0..40)
            .map(|i| release(d(if i < 20 { 1 } else { 2 }), "x"))
            .collect();
        assert_eq!(agenda(&many, d(1)).len(), 20);
        let spread: Vec<_> = (0..40).map(|i| release(d(1 + i / 4), "x")).collect();
        assert_eq!(agenda(&spread, d(1)).len(), 16 + 3);
    }

    #[test]
    fn a_day_says_how_far_it_is() {
        let today = date(2027, 1, 1);
        assert_eq!(day_note(today, today, 0), "Today · No releases");
        assert_eq!(day_note(date(2027, 1, 2), today, 1), "Tomorrow · 1 release");
        assert_eq!(
            day_note(date(2027, 1, 14), today, 4),
            "In 13 days · 4 releases"
        );
        assert_eq!(
            day_note(date(2026, 12, 30), today, 1),
            "2 days ago · 1 release"
        );
        assert_eq!(day_name(date(2027, 1, 14), today), "Thursday, January 14");
        assert_eq!(
            day_name(date(2026, 12, 30), today),
            "Wednesday, December 30, 2026"
        );
    }

    /// The keys through a real window, with the callbacks as they're wired.
    #[test]
    fn the_keys_go_through_days_list_and_buttons() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let state = Arc::new(Mutex::new(FjordState::new()));
        let day = today();
        let after = |n: u64| day + Days::new(n);
        state.lock().unwrap().discover_calendar_entries = vec![
            release(after(1), "a"),
            release(after(2), "bb"),
            release(after(2), "ccc"),
            release(after(40), "dddd"),
        ];
        let (st, ww) = (Arc::clone(&state), w.as_weak());
        g.on_calendar_move(move |n| move_days(&AppState::get(&ww.unwrap()), &st, n));
        let (st, ww) = (Arc::clone(&state), w.as_weak());
        g.on_calendar_press(move |b| press_calendar_button(&AppState::get(&ww.unwrap()), &st, b));
        let opened = std::rc::Rc::new(std::cell::Cell::new(-1));
        let o = opened.clone();
        g.on_calendar_open_row(move |row| o.set(row));
        g.set_show_calendar(true);
        g.set_calendar_zone(ZONE_DAYS);
        select_day(&g, &state, day);
        let press = |a: Action| assert!(handle_key_calendar(&a, &g), "{a:?}");
        let title = |row: i32| {
            let r = g.get_calendar_rows().row_data(row as usize).unwrap();
            r.title.to_string()
        };

        // Nothing today: OK goes to what comes next, past its day's heading.
        press(Action::Confirm);
        assert_eq!(
            (g.get_calendar_zone(), title(g.get_calendar_row()).as_str()),
            (2, "a")
        );
        press(Action::Back);
        assert_eq!(g.get_calendar_zone(), 1);
        // One release: its page.
        press(Action::Right);
        press(Action::Confirm);
        assert_eq!((opened.get(), g.get_calendar_zone()), (0, 1));
        // Two: the list, whose Down passes the next day's heading and ends at the last one.
        press(Action::Right);
        press(Action::Confirm);
        press(Action::Down);
        press(Action::Down);
        assert_eq!(title(g.get_calendar_row()), "dddd");
        assert!(!handle_key_calendar(&Action::Down, &g));
        press(Action::Left);
        // By weeks into other months and back; each time the cell under the cursor is that day.
        for _ in 0..9 {
            press(Action::Down);
            let shown = selected_day(&g);
            let cell = g
                .get_calendar_cells()
                .row_data(g.get_calendar_cursor() as usize);
            assert_eq!(cell.unwrap().day, shown.day() as i32);
        }
        assert_eq!(selected_day(&g), after(2 + 63));
        // The top row: two months back, then today.
        while g.get_calendar_zone() == ZONE_DAYS {
            press(Action::Up);
        }
        press(Action::Left);
        press(Action::Confirm);
        assert_eq!(
            (g.get_calendar_zone(), g.get_calendar_button()),
            (0, BUTTON_PREV)
        );
        press(Action::Right);
        press(Action::Right);
        press(Action::Right);
        press(Action::Confirm);
        assert_eq!((selected_day(&g), g.get_calendar_zone()), (day, ZONE_DAYS));
        press(Action::Back);
        assert!(!g.get_show_calendar());
    }

    /// Beside the sidebar: Right or OK goes in, Back and Left from the first button come out again.
    #[test]
    fn the_sidebars_calendar() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_show_login(false);
        g.set_settings_seerr_enabled(true);
        let state = Arc::new(Mutex::new(FjordState::new()));
        let (st, ww) = (Arc::clone(&state), w.as_weak());
        g.on_calendar_move(move |n| move_days(&AppState::get(&ww.unwrap()), &st, n));
        g.invoke_sidebar_open_nav(CALENDAR_NAV);
        let day = today();
        select_day(&g, &state, day);
        let press = |a: Action| assert!(handle_key_calendar(&a, &g), "{a:?}");
        assert!(calendar_shown(&g) && g.get_sidebar_kb_active());
        for (enter, leave) in [
            (Action::Right, Action::Back),
            (Action::Confirm, Action::Back),
        ] {
            press(enter);
            assert!(!g.get_sidebar_kb_active());
            press(Action::Right);
            assert_eq!(selected_day(&g), day + Days::new(1));
            press(Action::Left);
            press(leave);
            assert!(g.get_sidebar_kb_active() && calendar_shown(&g));
        }
        // No Back button: Left from ◀ is the sidebar.
        press(Action::Right);
        g.set_calendar_zone(ZONE_BUTTONS);
        g.set_calendar_button(BUTTON_NEXT);
        press(Action::Left);
        assert_eq!(g.get_calendar_button(), BUTTON_PREV);
        press(Action::Left);
        assert!(g.get_sidebar_kb_active());
        // The first click on the selected day only goes in.
        g.set_calendar_zone(ZONE_DAYS);
        pick_calendar_cell(&g, &state, g.get_calendar_cursor());
        assert_eq!(
            (g.get_focused_section(), g.get_calendar_zone()),
            (0, ZONE_DAYS)
        );
        press(Action::Back);
        press(Action::Up);
        assert_eq!(g.get_active_nav(), 6);
        press(Action::Down);
        press(Action::Down);
        assert_eq!(g.get_active_nav(), 7);
    }

    /// What's shown stays when nothing changed: a picture that arrives redraws its day, not the month.
    #[test]
    fn a_refresh_keeps_the_models() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let day = date(2027, 1, 14);
        g.set_calendar_year(2027);
        g.set_calendar_month(1);
        g.set_calendar_day(14);
        let entries = [release(day, "a"), release(date(2027, 1, 20), "bb")];
        show_calendar(&g, &entries, date(2027, 1, 1), Weekday::Mon);
        let (cells, rows) = (g.get_calendar_cells(), g.get_calendar_rows());
        assert_eq!(
            (g.get_calendar_cursor(), g.get_calendar_title().as_str()),
            (17, "January 2027")
        );
        let first = slint::Image::from_rgba8(slint::SharedPixelBuffer::new(2, 2));
        PICTURES.with_borrow_mut(|p| p.insert("tv-1-wide".into(), Some(first)));
        show_calendar(&g, &entries, date(2027, 1, 1), Weekday::Mon);
        assert!(cells == g.get_calendar_cells() && rows == g.get_calendar_rows());
        assert!(
            cells.row_data(17).unwrap().has_picture && !cells.row_data(23).unwrap().has_picture
        );
        forget_calendar_pictures();
    }
}
