// ── fjord-app · search.rs ────────────────────────────────────────────────────
//   The sidebar's Search (browse.slint) with words in its field: rows of what they mean, each a row of
//   cards (AppState.found-rows, the rows' numbers are ROWS'). It asks three places:
//     what Fjord has already, at once: films, shows, collections, and with a Music Assistant account the
//       person's music there (ma_library/shelves.rs)
//     the Jellyfin server, when typing pauses: episodes, people, and the music in Jellyfin where Music
//       Assistant hasn't got it (`missing`)
//     the person's music services (ma_library/find.rs)
//   typed / changed   the words changed (browse.rs) / more is known: a list came, the services answered
//   show          the rows for the words as they are now. Words with typos only when nothing else fits
//   Row           a row's cards: the person's own by how well they fit, then what the services have
//   order         the row with the best fit first (AppState.found-row-order); it stays while the keys are in
//                 the rows
//   Lookup        what the Jellyfin server was asked and has answered (FjordState.search)
//   pictures      posters that aren't there yet, once typing pauses
//   Focus         the keys stay on their card when the rows change behind them, else go on in the row,
//                 else to the first row, else to the field
//   models / clear  every row's model / nothing found (the field was emptied, Search was left)
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use fjord_api::{JellyfinClient, models::MediaItem};
use slint::{Global, Model, ModelRc, SharedString, VecModel};
use tracing::debug;

use crate::config::FjordState;
use crate::ma_library::{self, Account, Ctx, Mode, find::Found};
use crate::matching::{self, Query, Typos};
use crate::{AppState, CardItem, MainWindow, short_error};

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

pub(crate) const FILMS: usize = 0;
pub(crate) const SONGS: usize = 1;
pub(crate) const ARTISTS: usize = 2;
pub(crate) const ALBUMS: usize = 3;
pub(crate) const PLAYLISTS: usize = 4;
pub(crate) const RADIO: usize = 5;
const EPISODES: usize = 6;
const PEOPLE: usize = 7;
const COLLECTIONS: usize = 8;

/// By their number in AppState.found-rows.
const ROWS: [(Get, Set); 9] = [
    (|g| g.get_found_videos(), |g, m| g.set_found_videos(m)),
    (|g| g.get_found_songs(), |g, m| g.set_found_songs(m)),
    (|g| g.get_found_artists(), |g, m| g.set_found_artists(m)),
    (|g| g.get_found_albums(), |g, m| g.set_found_albums(m)),
    (|g| g.get_found_playlists(), |g, m| g.set_found_playlists(m)),
    (|g| g.get_found_radios(), |g, m| g.set_found_radios(m)),
    (|g| g.get_found_episodes(), |g, m| g.set_found_episodes(m)),
    (|g| g.get_found_people(), |g, m| g.set_found_people(m)),
    (
        |g| g.get_found_collections(),
        |g, m| g.set_found_collections(m),
    ),
];

/// Of rows that fit as well as each other.
const USUAL_ORDER: [usize; 9] = [
    FILMS,
    COLLECTIONS,
    ARTISTS,
    SONGS,
    ALBUMS,
    PLAYLISTS,
    RADIO,
    EPISODES,
    PEOPLE,
];

/// Cards in a row, of the person's own.
const MOST: usize = 24;
/// One letter finds everything and nothing.
const LEAST: usize = 2;
/// Typing pauses this long before a server is asked.
const SETTLES: Duration = Duration::from_millis(250);

pub(crate) fn open(g: &AppState) -> bool {
    g.get_show_browse() && g.get_browse_rows()
}

pub(crate) fn models(g: &AppState) -> [ModelRc<CardItem>; 9] {
    ROWS.map(|(get, _)| get(g))
}

/// An item is gone from the server: `without` takes it out of a model.
pub(crate) fn remove(g: &AppState, without: impl Fn(ModelRc<CardItem>) -> ModelRc<CardItem>) {
    for (get, set) in ROWS {
        set(g, without(get(g)));
    }
}

// ── typed ─────────────────────────────────────────────────────────────────────
/// The account whose music is searched, unless Fjord shows Jellyfin's (its server is away).
fn account(ctx: &Ctx, g: &AppState) -> Option<Arc<Account>> {
    ctx.account().filter(|_| Mode::shown(g) != Mode::Jellyfin)
}

/// UI thread, like everything here.
pub(crate) fn typed(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    let words = g.get_browse_query();
    if let Some(account) = account(ctx, &g) {
        ma_library::search::ask(ctx, &account, &words);
    }
    ask(ctx, &g, &words);
    show(ctx, w);
}

pub(crate) fn changed(ctx: &Ctx, w: &MainWindow) {
    if open(&AppState::get(w)) {
        show(ctx, w);
    }
}

pub(crate) fn clear(state: &Mutex<FjordState>, g: &AppState) {
    state.lock().unwrap().search.forget();
    for (get, set) in ROWS {
        if get(g).row_count() > 0 {
            set(g, ModelRc::default());
        }
    }
    g.set_found_note("".into());
}

/// What a row shows.
#[derive(Default)]
pub(crate) struct Row {
    /// How well each fits (matching.rs), and its card.
    pub own: Vec<(u32, CardItem)>,
    /// The music services', in the order they gave them, and the best rank among them.
    pub theirs: Vec<CardItem>,
    pub theirs_fit: Option<u32>,
}

impl Row {
    /// What's called that at a service comes before what the person has where the words are only
    /// somewhere, and after what begins with them.
    fn fit(&self) -> u32 {
        let own = self.own.iter().map(|(rank, _)| *rank).min();
        let theirs = self.theirs_fit.map(|rank| rank + matching::BEGINS + 1);
        let some = (!self.theirs.is_empty()).then_some(u32::MAX - 1);
        let best = own.into_iter().chain(theirs).chain(some).min();
        best.unwrap_or(u32::MAX)
    }

    fn cards(self) -> Vec<CardItem> {
        let mut own = self.own;
        own.sort_by_key(|(rank, _)| *rank);
        let own = own.into_iter().take(MOST).map(|(_, card)| card);
        own.chain(self.theirs).collect()
    }
}

/// What Fjord has: films, shows, collections, and the music in Music Assistant.
fn at_hand(
    g: &AppState,
    account: Option<&Account>,
    words: &str,
    typos: Typos,
) -> ([Row; 9], Option<Found>) {
    let query = Query::new(words);
    let mut rows: [Row; 9] = Default::default();
    if !query.is_empty() {
        let mut films: Vec<CardItem> = g.get_all_movies().iter().collect();
        films.extend(g.get_all_series().iter());
        rows[FILMS].own = ranked(&query, films, typos);
        let collections = g.get_all_collections().iter().collect();
        rows[COLLECTIONS].own = ranked(&query, collections, typos);
    }
    let music = account.map(|a| ma_library::find::found(a, words, typos));
    (rows, music)
}

fn ranked(query: &Query, mut cards: Vec<CardItem>, typos: Typos) -> Vec<(u32, CardItem)> {
    cards.sort_by_cached_key(|c| c.title.to_lowercase());
    let found = matching::ranks(query, &cards, typos).into_iter();
    let some = found.take(MOST);
    some.map(|(rank, i)| (rank, cards[i].clone())).collect()
}

fn show(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    let words = g.get_browse_query();
    let query = Query::new(&words);
    let account = account(ctx, &g);
    let there = ctx.state.lock().unwrap().search.found(&words, &query);
    let (mut rows, mut music) = at_hand(&g, account.as_deref(), &words, Typos::None);
    let fits = rows.iter().any(|r| !r.own.is_empty())
        || music.as_ref().is_some_and(|m| m.fits)
        || !there.items.is_empty();
    // Not before the server has said what it has: these would go again.
    if !fits && !there.asking {
        (rows, music) = at_hand(&g, account.as_deref(), &words, Typos::Allowed);
    }
    for (row, rank, item) in &there.items {
        let card = card_of(&g, *row, item);
        rows[*row].own.push((*rank, card));
    }
    let mut note = String::new();
    let mut covers = Vec::new();
    if let (Some(account), Some(music)) = (&account, music) {
        note = music.state.note();
        for (at, row) in ma_library::search::rows(account, &g, &query, music, &mut covers) {
            rows[at].own.extend(row.own);
            rows[at].theirs = row.theirs;
            rows[at].theirs_fit = row.theirs_fit;
        }
    }

    let focus = Focus::now(&g);
    // The keys are in the rows: they stay where they are.
    if focus.0.is_none() {
        set_order(&g, order(&rows));
    }
    let mut empty = true;
    for (row, (get, set)) in rows.into_iter().zip(ROWS) {
        let (old, cards) = (get(&g), row.cards());
        empty &= cards.is_empty();
        if !cards.is_empty() || old.row_count() > 0 {
            set(&g, crate::apply_cards_preserving_identity(&old, cards));
        }
    }
    if let Some(why) = there.failed.filter(|_| note.is_empty()) {
        note = format!("Couldn't search your Jellyfin server — {why}");
    }
    if note.is_empty() && empty && !query.is_empty() {
        note = match there.asking {
            true => "Searching…".into(),
            false => format!("No results for \"{}\"", words.trim()),
        };
    }
    g.set_found_note(note.into());
    focus.keep(&g);
    pictures(ctx, &g);
    if let Some(account) = &account {
        ma_library::search::pictures(ctx, account, covers);
    }
}

fn order(rows: &[Row; 9]) -> Vec<i32> {
    let mut order = USUAL_ORDER;
    order.sort_by_key(|row| rows[*row].fit());
    order.iter().map(|row| *row as i32).collect()
}

/// A new order draws every row anew.
fn set_order(g: &AppState, order: Vec<i32>) {
    if !g.get_found_row_order().iter().eq(order.iter().copied()) {
        g.set_found_row_order(ModelRc::new(VecModel::from(order)));
    }
}

/// The server's item as a card; the one that's there already is as the screen has it since (watched,
/// a favorite, its picture).
fn card_of(g: &AppState, row: usize, item: &MediaItem) -> CardItem {
    let old = ROWS[row].0(g);
    if let Some(card) = old.iter().find(|c| c.id == item.id.as_str()) {
        return card;
    }
    let mut card = crate::item_to_card_item(item, &HashSet::new());
    if Mode::shown(g) == Mode::Beside && (SONGS..=PLAYLISTS).contains(&row) {
        card.source = "Jellyfin".into();
    }
    card
}

// ── Lookup ────────────────────────────────────────────────────────────────────
/// Jellyfin's types, and the row for each.
type Kinds = Vec<(&'static str, usize)>;

/// What the server is asked for: what Fjord has no list of.
fn missing(g: &AppState) -> Kinds {
    let mut kinds = vec![("Episode", EPISODES), ("Person", PEOPLE)];
    // The list comes when its grid is first opened, and is kept on disk then.
    if g.get_all_collections().row_count() == 0 {
        kinds.push(("BoxSet", COLLECTIONS));
    }
    if Mode::shown(g) != Mode::One {
        kinds.extend([
            ("Audio", SONGS),
            ("MusicArtist", ARTISTS),
            ("MusicAlbum", ALBUMS),
            ("Playlist", PLAYLISTS),
        ]);
    }
    kinds
}

/// The words as they're asked for; None = too few letters.
fn key(words: &str) -> Option<String> {
    let words: Vec<&str> = words.split_whitespace().collect();
    let key = words.join(" ").to_lowercase();
    (key.chars().count() >= LEAST).then_some(key)
}

/// The row it belongs in, and the item.
type Hit = (usize, MediaItem);

#[derive(Default)]
pub(crate) struct Lookup {
    /// Counts the questions: only the last one's answer is kept.
    turn: u64,
    /// The words that wait for an answer.
    asking: Option<String>,
    /// The words of the last answer, what was asked for, and what there is of it.
    answer: Option<(String, Kinds, Vec<Hit>)>,
    failed: Option<(String, String)>,
}

/// What the server has for the words, as far as it has said.
struct There {
    /// Row, how well it fits, the item.
    items: Vec<(usize, u32, MediaItem)>,
    asking: bool,
    failed: Option<String>,
}

impl Lookup {
    fn forget(&mut self) {
        *self = Lookup {
            turn: self.turn + 1,
            ..Default::default()
        };
    }

    /// Until the answer is there: what still fits of the last one.
    fn found(&self, words: &str, query: &Query) -> There {
        /// The server looks at more than the name (an original title).
        const OTHERWISE: u32 = 39;
        let key = key(words);
        let (exact, items) = match (&self.answer, &key) {
            (Some((of, _, items)), Some(key)) => (of == key, items.as_slice()),
            _ => (false, Default::default()),
        };
        let ranks = |(row, item): &Hit| {
            let rank = matching::ranks(query, std::slice::from_ref(item), Typos::None);
            let rank = rank.first().map(|(rank, _)| *rank);
            let rank = rank.or(exact.then_some(OTHERWISE))?;
            Some((*row, rank, item.clone()))
        };
        There {
            items: items.iter().filter_map(ranks).collect(),
            asking: key.is_some() && self.asking == key,
            failed: match (&self.failed, key) {
                (Some((of, why)), Some(key)) if *of == key => Some(why.clone()),
                _ => None,
            },
        }
    }
}

fn ask(ctx: &Ctx, g: &AppState, words: &str) {
    let kinds = missing(g);
    let (client, key, turn) = {
        let mut s = ctx.state.lock().unwrap();
        let client = s.client.clone();
        let lookup = &mut s.search;
        lookup.turn += 1;
        lookup.asking = None;
        lookup.failed = None;
        let known = |key: &String| {
            let answer = lookup.answer.as_ref();
            answer.is_some_and(|(of, what, _)| of == key && *what == kinds)
        };
        let key = key(words).filter(|key| !known(key));
        let (Some(client), Some(key)) = (client, key) else {
            return;
        };
        lookup.asking = Some(key.clone());
        (client, key, lookup.turn)
    };
    let ctx = ctx.clone();
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(SETTLES).await;
        if ctx.state.lock().unwrap().search.turn != turn {
            return;
        }
        let begun = std::time::Instant::now();
        let answer = look(&client, &key, &kinds).await;
        match &answer {
            Ok(items) => debug!(
                "search: {} thing(s) of {} kind(s) from the server in {:.1} s",
                items.len(),
                kinds.len(),
                begun.elapsed().as_secs_f32()
            ),
            Err(e) => debug!("search: {e:#}"),
        }
        let _ = slint::invoke_from_event_loop(move || {
            came(&ctx, &client, turn, key, kinds, answer);
        });
    });
}

/// The answer to question `turn` is here.
fn came(
    ctx: &Ctx,
    client: &Arc<JellyfinClient>,
    turn: u64,
    key: String,
    kinds: Kinds,
    answer: Result<Vec<Hit>>,
) {
    {
        let mut s = ctx.state.lock().unwrap();
        let current = s.client.as_ref().is_some_and(|c| Arc::ptr_eq(c, client));
        if !current || s.search.turn != turn {
            return;
        }
        s.search.asking = None;
        match answer {
            Ok(items) => s.search.answer = Some((key, kinds, items)),
            Err(e) => s.search.failed = Some((key, short_error(&e))),
        }
    }
    if let Some(w) = ctx.window.upgrade() {
        changed(ctx, &w);
    }
}

/// All kinds at once; an error only when none could be asked.
async fn look(
    client: &Arc<JellyfinClient>,
    words: &str,
    kinds: &[(&'static str, usize)],
) -> Result<Vec<Hit>> {
    let mut asked = tokio::task::JoinSet::new();
    for (kind, row) in kinds.iter().copied() {
        let (client, words) = (Arc::clone(client), words.to_string());
        asked.spawn(async move {
            let found = match kind {
                "Person" => client.search_persons_by_name(&words, MOST as u32).await,
                _ => client.search_items(kind, &words, MOST as u32).await,
            };
            (row, found)
        });
    }
    let (mut all, mut failed) = (Vec::new(), None);
    let mut answered = false;
    while let Some(done) = asked.join_next().await {
        match done {
            Ok((row, Ok(items))) => {
                answered = true;
                // Not the playlists of films.
                let audio = |i: &MediaItem| i.media_type.as_deref().is_none_or(|t| t == "Audio");
                let items = items.into_iter().filter(|i| row != PLAYLISTS || audio(i));
                all.extend(items.map(|i| (row, i)));
            }
            Ok((_, Err(e))) => failed = Some(e),
            Err(e) => failed = Some(e.into()),
        }
    }
    match failed {
        Some(e) if !answered => Err(e),
        _ => Ok(all),
    }
}

// ── pictures ──────────────────────────────────────────────────────────────────
/// Posters of what Fjord shows without one: the grids load theirs when they first open, the server's
/// answer has none.
fn pictures(ctx: &Ctx, g: &AppState) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    let turn = TURN.fetch_add(1, Ordering::Relaxed) + 1;
    let mut bare: HashSet<SharedString> = HashSet::new();
    for model in models(g) {
        let without = model.iter().filter(|c| !c.has_poster);
        bare.extend(without.map(|c| c.id));
    }
    bare.retain(|id| ma_library::uri(id).is_none());
    if bare.is_empty() {
        return;
    }
    let (client, items) = {
        let s = ctx.state.lock().unwrap();
        let Some(client) = s.client.clone() else {
            return;
        };
        let lists = [&s.all_movies, &s.all_series, &s.all_collections];
        let there = s.search.answer.iter().flat_map(|(.., items)| items);
        let there = there.map(|(_, item)| item);
        let there = there.filter(|i| i.primary_image_tag().is_some());
        let all = lists.into_iter().flatten().chain(there);
        let items = all.filter(|i| bare.contains(i.id.as_str())).cloned();
        (client, items.collect::<Vec<_>>())
    };
    let ctx = ctx.clone();
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(SETTLES).await;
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
            let mut all = models(&g).to_vec();
            all.extend([
                g.get_all_movies(),
                g.get_all_series(),
                g.get_all_collections(),
            ]);
            ma_library::rows::patch(&all, |card| {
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

// ── Focus ─────────────────────────────────────────────────────────────────────
/// Where the keys are, if they're in the rows.
struct Focus(Option<(i32, SharedString)>);

impl Focus {
    fn now(g: &AppState) -> Focus {
        let row = g.get_focused_section();
        let there = row >= 0 && g.get_show_browse();
        Focus(there.then(|| {
            let card = g.invoke_section_card_item(row, g.get_focused_card());
            (row, card.id)
        }))
    }

    fn keep(self, g: &AppState) {
        let Some((row, id)) = self.0 else { return };
        let cards = g.get_found_rows().row_data(row as usize);
        let cards = cards.map(|r| r.items).unwrap_or_default();
        match cards.row_count() as i32 {
            0 => crate::browse::first_result_or_field(g),
            n => {
                let at = cards.iter().position(|c| !id.is_empty() && c.id == id);
                let there = g.get_focused_card().min(n - 1);
                g.set_focused_card(at.map_or(there, |i| i as i32));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{ComponentHandle, VecModel};

    fn cards(ids: &[&str]) -> ModelRc<CardItem> {
        let card = |id: &&str| CardItem {
            id: (*id).into(),
            ..Default::default()
        };
        ModelRc::new(VecModel::from(ids.iter().map(card).collect::<Vec<_>>()))
    }

    #[test]
    fn the_keys_leave_a_row_that_went_away() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_active_nav(5);
        g.set_show_browse(true);
        g.set_music_mode(1);
        g.set_browse_query("words".into());
        g.set_found_songs(cards(&["s", "t"]));
        g.set_found_albums(cards(&["a", "b", "c", "d"]));
        let at = || (g.get_focused_section(), g.get_focused_card());

        g.set_focused_section(3);
        g.set_focused_card(3);
        // The same card, elsewhere in the row.
        let focus = Focus::now(&g);
        g.set_found_albums(cards(&["d", "e"]));
        focus.keep(&g);
        assert_eq!(at(), (3, 0));
        // Fewer cards, without it.
        g.set_focused_card(1);
        let focus = Focus::now(&g);
        g.set_found_albums(cards(&["f"]));
        focus.keep(&g);
        assert_eq!(at(), (3, 0));
        // The row is gone, another one is there.
        let focus = Focus::now(&g);
        g.set_found_albums(cards(&[]));
        focus.keep(&g);
        assert_eq!(at(), (1, 0));
        // None is.
        let focus = Focus::now(&g);
        clear(&Mutex::new(FjordState::new()), &g);
        focus.keep(&g);
        assert!(g.get_focused_section() < 0 && g.get_browse_header_focused());
        assert!(!g.get_sidebar_kb_active());
    }

    /// What Fjord has shows at once, the services' answer is waited for; typos count only when
    /// nothing fits anywhere.
    #[test]
    fn the_rows_have_the_films_and_the_music() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let mut state = crate::config::FjordState::new();
        state.ma_account = Some(Arc::new(ma_library::search::tests::account()));
        let ctx = Ctx::new(&Arc::new(Mutex::new(state)), &w.as_weak(), rt.handle());
        let film = |title: &str| CardItem {
            title: title.into(),
            ..Default::default()
        };
        let films = vec![film("The Paper Boat"), film("Lamps")];
        g.set_all_movies(ModelRc::new(VecModel::from(films)));
        g.set_active_nav(5);
        g.set_show_browse(true);
        g.set_music_mode(1);
        let find = |words: &str| -> (Vec<(String, Vec<String>)>, String) {
            g.set_browse_query(words.into());
            typed(&ctx, &w);
            let titles = |m: ModelRc<CardItem>| m.iter().map(|c| c.title.into()).collect();
            let rows = g.get_found_rows();
            let rows = rows.iter().filter(|r| r.items.row_count() > 0);
            let rows = rows.map(|r| (r.title.into(), titles(r.items)));
            (rows.collect(), g.get_found_note().into())
        };
        let row = |name: &str, titles: &[&str]| {
            let titles = titles.iter().map(|t| t.to_string()).collect();
            (name.to_string(), titles)
        };
        let films = row("Movies & Shows", &["The Paper Boat"]);
        let songs = row("Songs", &["Paper Boat", "Boats of Paper"]);
        assert_eq!(find("paper boat"), (vec![films, songs], String::new()));
        // Not answered yet: the own ones, and what's still right of the last answer.
        let (rows, note) = find("boats");
        assert_eq!(rows, [row("Songs", &["Boats of Paper"])]);
        assert!(note.starts_with("Searching your music services"), "{note}");
        let (rows, _) = find("papre boat");
        let films = row("Movies & Shows", &["The Paper Boat"]);
        assert_eq!(rows, [films, row("Songs", &["Paper Boat"])]);
        // The film is just that: no songs that only look like it.
        assert_eq!(find("lamps").0, [row("Movies & Shows", &["Lamps"])]);
        // One letter: nobody is asked.
        let nothing = (vec![], "No results for \"x\"".to_string());
        assert_eq!(find(" x "), nothing);
    }

    /// Search's places with the real keys: field ↔ rows, the sidebar, and the page's own Back.
    #[test]
    fn the_keys_go_through_what_was_found() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(crate::config::FjordState::new()));
        crate::browse::wire_browse(&w, Arc::clone(&state), rt.handle().clone());
        let press = |key: &str| {
            crate::keys::handle_key(key, false, false, false, &state, &w, rt.handle());
        };
        let key = |k: slint::platform::Key| slint::SharedString::from(k);
        use slint::platform::Key::{DownArrow, Escape, LeftArrow, RightArrow, UpArrow};
        let place = || {
            (
                g.get_browse_header_focused(),
                g.get_focused_section(),
                g.get_focused_card(),
            )
        };
        g.set_show_login(false);
        g.set_active_nav(5);
        g.set_show_browse(true);
        let film = |title: &str| CardItem {
            title: title.into(),
            ..Default::default()
        };
        g.set_all_movies(ModelRc::new(VecModel::from(vec![
            film("Some words"),
            film("Another film"),
            film("Words first"),
        ])));
        // The list while the field is empty.
        g.set_browse_header_focused(true);
        assert!(!g.get_browse_rows());
        press("w");
        assert!(g.get_browse_rows() && place().0, "still typing");
        let found: Vec<_> = g.get_found_videos().iter().map(|c| c.title).collect();
        assert_eq!(found, ["Words first", "Some words"]);
        g.set_found_artists(cards(&["a", "b", "c"]));
        g.set_found_playlists(cards(&["p", "q"]));
        press(&key(DownArrow));
        assert_eq!(place(), (false, 0, 0), "the films first");
        press(&key(RightArrow));
        press(&key(DownArrow));
        assert_eq!(place(), (false, 2, 0));
        press(&key(DownArrow));
        assert_eq!(place().1, 4);
        press(&key(UpArrow));
        press(&key(UpArrow));
        press(&key(UpArrow));
        assert_eq!(
            (place().0, place().1),
            (true, -1),
            "the field is above them"
        );
        press(&key(DownArrow));
        press(&key(LeftArrow));
        assert!(g.get_sidebar_kb_active());
        press(&key(RightArrow));
        assert_eq!(place(), (false, 0, 0));
        press(&key(Escape));
        assert!(!g.get_show_browse());
        assert_eq!((g.get_focused_section(), g.get_active_nav()), (-1, 0));
        let left: usize = models(&g).iter().map(|m| m.row_count()).sum();
        assert_eq!(left, 0, "nothing found is kept");
    }

    fn item(item_type: &str, name: &str, more: serde_json::Value) -> MediaItem {
        let mut v = serde_json::json!({ "Id": name, "Name": name, "Type": item_type });
        let more = more.as_object().cloned().unwrap_or_default();
        v.as_object_mut().unwrap().extend(more);
        serde_json::from_value(v).unwrap()
    }

    /// Without Music Assistant: the server is asked once typing pauses, and what it has comes into the
    /// rows, the best row first.
    #[test]
    fn the_server_has_the_rest() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let url = "http://127.0.0.1:9".parse().unwrap();
        let client = JellyfinClient::new(url, "u".into(), "t".into(), "d".into()).unwrap();
        let client = Arc::new(client);
        let state = Arc::new(Mutex::new(FjordState::new()));
        state.lock().unwrap().client = Some(Arc::clone(&client));
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        let film = |title: &str| CardItem {
            id: title.into(),
            title: title.into(),
            ..Default::default()
        };
        g.set_all_movies(ModelRc::new(VecModel::from(vec![
            film("The Long Harbor"),
            film("Harpoon"),
        ])));
        g.set_active_nav(5);
        g.set_show_browse(true);
        let find = |words: &str| {
            g.set_browse_query(words.into());
            typed(&ctx, &w);
        };
        let rows = || -> Vec<String> {
            let rows = g.get_found_rows();
            let order = g.get_found_row_order();
            let rows = order.iter().map(|i| rows.row_data(i as usize).unwrap());
            let rows = rows.filter(|r| r.items.row_count() > 0);
            let text = |r: crate::DashRow| {
                let titles: Vec<_> = r.items.iter().map(|c| c.id).collect();
                format!("{}: {}", r.title, titles.join(", "))
            };
            rows.map(text).collect()
        };
        let answer = |items: Vec<Hit>| {
            let (turn, key) = {
                let s = state.lock().unwrap();
                (s.search.turn, s.search.asking.clone().unwrap())
            };
            came(&ctx, &client, turn, key, missing(&g), Ok(items));
        };

        find("harbor");
        assert_eq!(rows(), ["Movies & Shows: The Long Harbor"]);
        assert_eq!(g.get_found_note(), "", "there's something to see");
        let none = serde_json::Value::Null;
        answer(vec![
            (
                EPISODES,
                item(
                    "Episode",
                    "Harbor",
                    serde_json::json!({ "SeriesName": "A Show" }),
                ),
            ),
            (PEOPLE, item("Person", "Ann Harbor", none.clone())),
            (PEOPLE, item("Person", "Harbor Smith", none.clone())),
            (SONGS, item("Audio", "Under another title", none.clone())),
        ]);
        let all = [
            "Episodes: Harbor",
            "People: Harbor Smith, Ann Harbor",
            "Movies & Shows: The Long Harbor",
            "Songs: Under another title",
        ];
        assert_eq!(rows(), all);
        let episode = g.get_found_episodes().row_data(0).unwrap();
        assert_eq!(
            (episode.title.as_str(), episode.source.as_str()),
            ("A Show", "")
        );

        // Watched since: the next answer for the same words doesn't undo it.
        ma_library::rows::patch(&models(&g), |c| c.has_played = true);
        find("Harbor ");
        assert!(g.get_found_episodes().row_data(0).unwrap().has_played);
        assert!(state.lock().unwrap().search.asking.is_none(), "it's known");
        // The keys are in the rows: the order stays, whatever fits now.
        g.set_focused_section(PEOPLE as i32);
        g.set_focused_card(0);
        find("ann harbor");
        assert_eq!(rows(), ["People: Ann Harbor"]);
        assert_eq!(
            (g.get_focused_section(), g.get_focused_card()),
            (PEOPLE as i32, 0)
        );
        assert_eq!(g.get_found_row_order().iter().next(), Some(EPISODES as i32));
        g.set_focused_section(-1);

        // Another spelling counts once the server has nothing for this one.
        find("harpon");
        assert!(rows().is_empty());
        assert_eq!(g.get_found_note(), "Searching…");
        answer(vec![]);
        assert_eq!(rows(), ["Movies & Shows: Harpoon"]);
        find("qqqqqq");
        answer(vec![]);
        assert_eq!(g.get_found_note(), "No results for \"qqqqqq\"");
        find("lamp");
        let turn = state.lock().unwrap().search.turn;
        let failed = Err(anyhow::anyhow!("no answer"));
        came(&ctx, &client, turn, "lamp".into(), missing(&g), failed);
        assert!(
            g.get_found_note()
                .starts_with("Couldn't search your Jellyfin server")
        );
        // An answer that comes too late, or to somebody else.
        find("harbor");
        came(&ctx, &client, turn, "lamp".into(), missing(&g), Ok(vec![]));
        assert!(state.lock().unwrap().search.asking.is_some());
    }

    /// Music in Jellyfin is asked for only where Music Assistant hasn't got it, and is named beside it.
    #[test]
    fn jellyfins_music_is_there_once() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let kinds = || {
            missing(&g)
                .into_iter()
                .map(|(kind, _)| kind)
                .collect::<Vec<_>>()
        };
        assert_eq!(kinds().len(), 7);
        g.set_all_collections(cards(&["c"]));
        assert!(!kinds().contains(&"BoxSet"));
        let song = item("Audio", "A Song", serde_json::Value::Null);
        assert_eq!(card_of(&g, SONGS, &song).source, "");
        g.set_music_mode(2);
        assert!(kinds().contains(&"Audio"));
        assert_eq!(card_of(&g, SONGS, &song).source, "Jellyfin");
        let person = item("Person", "Somebody", serde_json::Value::Null);
        assert_eq!(card_of(&g, PEOPLE, &person).source, "");
        g.set_music_mode(1);
        assert_eq!(kinds(), ["Episode", "Person"]);
    }

    /// The services' exact title comes behind the own that begins with the words, before the own that only
    /// has them somewhere.
    #[test]
    fn the_best_row_comes_first() {
        let own = |rank| Row {
            own: vec![(rank, CardItem::default())],
            ..Default::default()
        };
        let theirs = |rank| Row {
            theirs: vec![CardItem::default()],
            theirs_fit: rank,
            ..Default::default()
        };
        let mut rows: [Row; 9] = Default::default();
        rows[FILMS] = own(10);
        rows[PEOPLE] = own(0);
        rows[SONGS] = theirs(Some(0));
        rows[ALBUMS] = theirs(None);
        rows[EPISODES] = own(2);
        let first: Vec<i32> = order(&rows).into_iter().take(5).collect();
        assert_eq!(
            first,
            [PEOPLE, EPISODES, SONGS, FILMS, ALBUMS].map(|r| r as i32)
        );
        rows[ARTISTS] = own(0);
        assert_eq!(
            order(&rows)[0],
            ARTISTS as i32,
            "as well as the person: the usual order"
        );
    }
}
