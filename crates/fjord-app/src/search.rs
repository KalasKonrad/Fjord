// ── fjord-app · search.rs ────────────────────────────────────────────────────
//   The sidebar's Search (browse.slint) with words in its field, signed in to Music Assistant: rows of what
//   they mean (AppState.found-rows) — films and shows, the person's own music, and what their music services
//   have. Everything Fjord has already shows at once; the services' answers come later (ma_library/find.rs).
//   typed         the words changed (browse.rs)
//   changed       more is known: a list of the library came, or the services answered
//   show          the rows for the words as they are. Only when nothing fits anywhere, words with typos
//   films         the films and shows; posters that aren't there yet come once typing pauses
//   Focus         the keys stay on their card when the rows change behind them, else go on in the row,
//                 else to the first row, else to the field
//   clear         nothing found (the field was emptied, Search was left)
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use slint::{Global, Model, ModelRc};

use crate::ma_library::{self, Ctx};
use crate::matching::{self, Query, Typos};
use crate::{AppState, CardItem, MainWindow};

/// Of the films and shows a search finds.
const MOST_FILMS: usize = 40;

pub(crate) fn open(g: &AppState) -> bool {
    g.get_show_browse() && g.get_browse_rows()
}

/// UI thread, like everything here.
pub(crate) fn typed(ctx: &Ctx, w: &MainWindow) {
    ma_library::search::ask(ctx, &AppState::get(w).get_browse_query());
    show(ctx, w);
}

pub(crate) fn changed(ctx: &Ctx, w: &MainWindow) {
    if open(&AppState::get(w)) {
        show(ctx, w);
    }
}

pub(crate) fn clear(g: &AppState) {
    g.set_found_videos(ModelRc::default());
    ma_library::search::clear(g);
}

fn show(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    let words = g.get_browse_query();
    let query = Query::new(&words);
    let account = ctx.account();
    let look = |typos| {
        let music = account.as_ref();
        let music = music.map(|a| ma_library::find::found(a, &words, typos));
        (films(&g, &query, typos), music)
    };
    let (mut films, mut music) = look(Typos::None);
    if films.is_empty() && music.as_ref().is_none_or(|m| !m.fits) {
        (films, music) = look(Typos::Allowed);
    }
    let focus = Focus::now(&g);
    put_films(ctx, &g, films);
    let mut note = String::new();
    if let (Some(account), Some(music)) = (&account, music) {
        note = music.state.note();
        ma_library::search::put(ctx, account, &g, music);
    }
    let empty = g.get_found_rows().iter().all(|r| r.items.row_count() == 0);
    if note.is_empty() && empty && !query.is_empty() {
        note = format!("No results for \"{}\"", words.trim());
    }
    g.set_ma_search_note(note.into());
    focus.keep(&g);
}

// ── films ─────────────────────────────────────────────────────────────────────
fn films(g: &AppState, query: &Query, typos: Typos) -> Vec<CardItem> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut all: Vec<CardItem> = g.get_all_movies().iter().collect();
    all.extend(g.get_all_series().iter());
    all.sort_by_cached_key(|c| c.title.to_lowercase());
    let some = matching::ranks(query, &all, typos).into_iter();
    let some = some.take(MOST_FILMS);
    some.map(|(_, i)| all[i].clone()).collect()
}

fn put_films(ctx: &Ctx, g: &AppState, cards: Vec<CardItem>) {
    static TURN: AtomicU64 = AtomicU64::new(0);
    let turn = TURN.fetch_add(1, Ordering::Relaxed) + 1;
    let bare = cards.iter().filter(|c| !c.has_poster);
    let bare: Vec<String> = bare.map(|c| c.id.to_string()).collect();
    g.set_found_videos(crate::apply_cards_preserving_identity(
        &g.get_found_videos(),
        cards,
    ));
    if bare.is_empty() {
        return;
    }
    // The grids load them when they first open.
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

// ── Focus ─────────────────────────────────────────────────────────────────────
/// Where the keys are, if they're in the rows.
struct Focus(Option<(i32, slint::SharedString)>);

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
        g.set_ma_found_songs(cards(&["s", "t"]));
        g.set_ma_found_albums(cards(&["a", "b", "c", "d"]));
        let at = || (g.get_focused_section(), g.get_focused_card());

        g.set_focused_section(3);
        g.set_focused_card(3);
        // The same card, elsewhere in the row.
        let focus = Focus::now(&g);
        g.set_ma_found_albums(cards(&["d", "e"]));
        focus.keep(&g);
        assert_eq!(at(), (3, 0));
        // Fewer cards, without it.
        g.set_focused_card(1);
        let focus = Focus::now(&g);
        g.set_ma_found_albums(cards(&["f"]));
        focus.keep(&g);
        assert_eq!(at(), (3, 0));
        // The row is gone, another one is there.
        let focus = Focus::now(&g);
        g.set_ma_found_albums(cards(&[]));
        focus.keep(&g);
        assert_eq!(at(), (1, 0));
        // None is.
        let focus = Focus::now(&g);
        clear(&g);
        focus.keep(&g);
        assert!(g.get_focused_section() < 0 && g.get_browse_header_focused());
        assert!(!g.get_sidebar_kb_active());
    }

    /// What Fjord has shows at once, the services' answer is waited for; typos count only when
    /// nothing fits anywhere.
    #[test]
    fn the_rows_have_the_films_and_the_music() {
        use std::sync::{Arc, Mutex};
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
            (rows.collect(), g.get_ma_search_note().into())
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
}
