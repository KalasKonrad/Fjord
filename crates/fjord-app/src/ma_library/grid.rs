// ── fjord-app · ma_library/grid.rs ───────────────────────────────────────────
//   The whole library on the Music grid (LibraryGrid, browse::refresh_library_display) with its views,
//   sorting and search: behind the sidebar's Music while all music is from there (AppState.music-one),
//   else behind an entry of its own (libraries.rs).
//   VIEW_ID        that entry's library-view-id
//   VIEWS / cards  a view's list (Artists, Albums, Playlists, Songs, Radio: AppState.ma-all-*), drawn from
//                  shelves.rs when it shows
//   ALL            the view a search opens: whatever fits best, of every kind (ma-library-found), and what the
//                  services have besides; the other views narrow it. The view before comes back with an
//                  empty field (library-former-view)
//   opened         the grid or another of its views shows: its lists are asked for, and what a search there finds
//   typed          the words in the search field changed: also opens and leaves ALL
//   came / found   a list, or an answer from the services, is here: the grid follows (shelves.rs, find.rs)
//   best / theirs  the order in ALL: how well it fits; for the services theirs, all kinds in turn
//   clear          the account is gone
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;

use fjord_music_assistant::items::Kind;
use slint::{Global, Model, ModelRc};

use super::find;
use super::rows::{Card, Place, cards_and_wanted};
use super::shelves::{self, Hits, KINDS};
use super::{Account, Ctx, covers};
use crate::matching::{self, Query, Typos};
use crate::{AppState, CardItem, MainWindow, show_toast};

pub(crate) const VIEW_ID: &str = "ma:library";

/// AppState.library-music-view; the others are KINDS.
pub(crate) const ALL: i32 = 5;
/// So many of the library's own are shown there; how many there are is said above them.
const BEST: usize = 100;

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

/// By KINDS.
const VIEWS: [(Get, Set); 5] = [
    (|g| g.get_ma_all_artists(), |g, m| g.set_ma_all_artists(m)),
    (|g| g.get_ma_all_albums(), |g, m| g.set_ma_all_albums(m)),
    (
        |g| g.get_ma_all_playlists(),
        |g, m| g.set_ma_all_playlists(m),
    ),
    (|g| g.get_ma_all_songs(), |g, m| g.set_ma_all_songs(m)),
    (|g| g.get_ma_all_radios(), |g, m| g.set_ma_all_radios(m)),
];

/// None = ALL.
fn view(g: &AppState) -> Option<usize> {
    let view = usize::try_from(g.get_library_music_view()).unwrap_or(0);
    (view < KINDS.len()).then_some(view)
}

fn shown(g: &AppState) -> bool {
    g.get_show_library() && g.get_library_music_assistant()
}

/// The grid shows what a search found, of every kind.
pub(crate) fn shows_all(g: &AppState) -> bool {
    g.get_library_music_assistant() && view(g).is_none()
}

/// The grid shows this list, or something found in it.
pub(super) fn shows(g: &AppState, shelf: usize) -> bool {
    shown(g) && view(g).is_none_or(|v| v == shelf)
}

/// The view's cards, as the server gave them (browse::refresh_library_display sorts them).
pub(crate) fn cards(g: &AppState) -> ModelRc<CardItem> {
    match view(g) {
        Some(view) => VIEWS[view].0(g),
        None => g.get_ma_library_found(),
    }
}

pub(super) fn models(g: &AppState) -> Vec<ModelRc<CardItem>> {
    let mut all: Vec<_> = VIEWS.iter().map(|(get, _)| get(g)).collect();
    all.push(g.get_ma_library_found());
    all.push(g.get_ma_library_more());
    if g.get_library_music_assistant() {
        all.push(g.get_library_display());
    }
    all
}

fn place(kind: Kind) -> Place {
    match kind {
        Kind::Track => Place::List,
        _ => Place::Grid,
    }
}

// ── opened ────────────────────────────────────────────────────────────────────
/// The grid's models for what it shows now; the caller refreshes the grid (UI thread).
pub(crate) fn opened(ctx: &Ctx) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    if !shown(&g) {
        return;
    }
    match view(&g) {
        Some(view) => {
            shelves::load(ctx, &account, view);
            draw(ctx, &account, &g, view);
        }
        None => shelves::load_all(ctx, &account),
    }
    find::want(ctx, &account, &g.get_library_query());
    put_found(ctx, &account, &g);
}

/// The view's list as the shelf has it now.
fn draw(ctx: &Ctx, account: &Arc<Account>, g: &AppState, view: usize) {
    let cards = {
        let mut known = account.shelves.lock().unwrap();
        let shelf = &mut known.shelves[view];
        g.set_ma_library_note(shelf.note().into());
        if std::mem::replace(&mut shelf.drawn, true) {
            return;
        }
        Vec::clone(&shelf.cards)
    };
    let (get, set) = VIEWS[view];
    let place = place(KINDS[view]);
    set(
        g,
        super::rows::card_items(ctx, account, &get(g), cards, place),
    );
}

/// That list is here, or `why` it isn't.
pub(super) fn came(ctx: &Ctx, w: &MainWindow, shelf: usize, why: Option<String>) {
    let g = AppState::get(w);
    let Some(account) = ctx.account().filter(|_| shows(&g, shelf)) else {
        return;
    };
    if let Some(view) = view(&g) {
        draw(ctx, &account, &g, view);
        // An empty grid says it itself.
        if let Some(why) = why.filter(|_| VIEWS[view].0(&g).row_count() > 0) {
            let text = format!("Couldn't load your music — {why}");
            show_toast(ctx.window.clone(), text);
        }
    }
    found(ctx, w);
}

pub(super) fn clear(g: &AppState) {
    for (_, set) in VIEWS {
        set(g, ModelRc::default());
    }
    g.set_ma_library_note("".into());
    nothing_found(g);
}

// ── search ────────────────────────────────────────────────────────────────────
fn nothing_found(g: &AppState) {
    if g.get_ma_library_found().row_count() > 0 {
        g.set_ma_library_found(ModelRc::default());
    }
    if g.get_ma_library_more().row_count() > 0 {
        g.set_ma_library_more(ModelRc::default());
    }
    g.set_ma_more_note("".into());
}

/// The words in the grid's search field changed; the caller refreshes the grid.
pub(crate) fn typed(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    if !shown(&g) {
        return;
    }
    let searches = !g.get_library_query().trim().is_empty();
    let former = g.get_library_former_view();
    let to = if searches && former < 0 {
        g.set_library_former_view(g.get_library_music_view());
        Some(ALL)
    } else if !searches && former >= 0 {
        g.set_library_former_view(-1);
        view(&g).is_none().then_some(former)
    } else {
        None
    };
    if let Some(view) = to {
        g.set_library_music_view(view);
        if view != ALL {
            let sort = ctx.state.lock().unwrap().config.active().music_sort(view);
            g.set_library_sort(sort.into());
        }
        g.set_library_focused(0);
        g.set_library_focused_row(0);
    }
    opened(ctx);
}

/// The services answered (or a list came).
pub(super) fn found(ctx: &Ctx, w: &MainWindow) {
    let g = AppState::get(w);
    if let Some(account) = ctx.account().filter(|_| shown(&g)) {
        put_found(ctx, &account, &g);
        crate::browse::refresh_library_in_place(w);
    }
}

fn put_found(ctx: &Ctx, account: &Arc<Account>, g: &AppState) {
    let words = g.get_library_query();
    if words.trim().is_empty() {
        nothing_found(g);
        return;
    }
    let mut found = find::found(account, &words, Typos::None);
    if !found.fits {
        found = find::found(account, &words, Typos::Allowed);
    }
    g.set_ma_more_note(found.state.note().into());
    let (own, more, place) = match view(g) {
        Some(view) => {
            let more = std::mem::take(&mut found.theirs[view]);
            // A list has no pictures.
            let place = match place(KINDS[view]) {
                Place::List => Place::List,
                _ => Place::Rows,
            };
            (Vec::new(), more, place)
        }
        None => {
            g.set_library_found(found.own.iter().map(Hits::len).sum::<usize>() as i32);
            let theirs = theirs(&Query::new(&words), found.theirs);
            (best(&found.own), theirs, Place::Rows)
        }
    };
    let (own, mut wanted) = cards_and_wanted(account, &g.get_ma_library_found(), own, place);
    let (more, pictures) = cards_and_wanted(account, &g.get_ma_library_more(), more, place);
    g.set_ma_library_found(own);
    g.set_ma_library_more(more);
    wanted.extend(pictures);
    covers::fill_soon(ctx, account, wanted, place);
}

/// "Song · An Artist": what it is, among things of every kind.
fn named(kind: Kind, card: &Card) -> Card {
    let what = match kind {
        Kind::Artist => "Artist",
        Kind::Album => "Album",
        Kind::Playlist => "Playlist",
        Kind::Radio => "Radio",
        Kind::Track | Kind::Other => "Song",
    };
    let by = Some(card.subtitle.as_str()).filter(|s| !s.is_empty());
    Card {
        subtitle: std::iter::once(what)
            .chain(by)
            .collect::<Vec<_>>()
            .join(" · "),
        ..card.clone()
    }
}

/// How the kinds follow each other where they fit as well.
fn turn(kind: Kind) -> usize {
    let order = [
        Kind::Artist,
        Kind::Album,
        Kind::Track,
        Kind::Playlist,
        Kind::Radio,
    ];
    order.iter().position(|k| *k == kind).unwrap_or(0)
}

/// Of the library's own: what fits best first, whatever it is.
fn best(own: &[Hits; 5]) -> Vec<Card> {
    let mut all: Vec<(u32, usize, Kind, &Card)> = Vec::new();
    for (kind, hits) in KINDS.into_iter().zip(own) {
        all.extend(hits.best(BEST).map(|(rank, c)| (rank, turn(kind), kind, c)));
    }
    all.sort_by_key(|(rank, turn, ..)| (*rank, *turn));
    let some = all.into_iter().take(BEST);
    some.map(|(.., kind, card)| named(kind, card)).collect()
}

/// Of the services': what's called that first, then each kind's first, each kind's second … — they sorted
/// them themselves.
fn theirs(query: &Query, theirs: [Vec<Card>; 5]) -> Vec<Card> {
    let mut all: Vec<(bool, usize, usize, Card)> = Vec::new();
    for (kind, cards) in KINDS.into_iter().zip(theirs) {
        let mut called: Vec<bool> = vec![false; cards.len()];
        for (rank, i) in matching::ranks(query, &cards, Typos::None) {
            called[i] = rank <= matching::BEGINS;
        }
        for (i, (card, called)) in cards.iter().zip(called).enumerate() {
            all.push((!called, i, turn(kind), named(kind, card)));
        }
    }
    all.sort_by_key(|(other, i, turn, _)| (*other, *i, *turn));
    all.into_iter().map(|(.., card)| card).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MainWindow;
    use slint::VecModel;

    fn window() -> MainWindow {
        i_slint_backend_testing::init_no_event_loop();
        MainWindow::new().unwrap()
    }

    fn cards(of: &[(&str, &str, bool)]) -> ModelRc<CardItem> {
        let cards = of.iter().map(|(title, by, favorite)| CardItem {
            id: format!("ma:library://album/{title}").into(),
            item_type: "MusicAlbum".into(),
            title: (*title).into(),
            subtitle: (*by).into(),
            is_favorite: *favorite,
            ..Default::default()
        });
        ModelRc::new(VecModel::from(cards.collect::<Vec<_>>()))
    }

    fn shows(g: &AppState) -> Vec<String> {
        let shown = g.get_library_display();
        shown.iter().map(|c| c.title.into()).collect()
    }

    /// app_state.slint names the entry's id itself; while all music is from there, Music is it too.
    #[test]
    fn the_grid_knows_whose_lists_it_shows() {
        let w = window();
        let g = AppState::get(&w);
        let views = || {
            let views = g.get_library_views();
            views.iter().map(|v| v.id).collect::<Vec<_>>()
        };
        g.set_active_nav(2);
        assert!(views().is_empty());
        g.set_active_nav(4);
        assert!(!g.get_library_music_assistant());
        assert_eq!(views(), [0, 1, 2]);
        g.set_library_view_id(VIEW_ID.into());
        assert!(g.get_library_music_assistant());
        g.set_library_view_id("".into());
        g.set_music_mode(1);
        assert!(g.get_library_music_assistant());
        assert_eq!(views(), [0, 1, 3, 2, 4]);
        g.set_library_music_view(3);
        assert_eq!((g.get_library_list(), g.get_library_columns()), (true, 1));
        // One of several Jellyfin libraries stays Jellyfin's, and so does everything but music.
        g.set_library_view_id("0123".into());
        assert!(!g.get_library_music_assistant() && !g.get_library_list());
        g.set_library_view_id("".into());
        g.set_active_nav(2);
        assert!(!g.get_library_music_assistant());
        // Every view has its list.
        g.set_active_nav(4);
        for (i, (_, set)) in VIEWS.iter().enumerate() {
            set(&g, cards(&[(&i.to_string(), "", false)]));
        }
        for i in 0..VIEWS.len() {
            g.set_library_music_view(i as i32);
            let title = super::cards(&g).row_data(0).unwrap().title;
            assert_eq!(title, i.to_string().as_str());
        }
    }

    /// The Music grid with Music Assistant's lists: its views, search (an album by its artist too),
    /// sorting and Favorites — and Jellyfin's own when that entry shows.
    #[test]
    fn the_music_grid_shows_its_lists() {
        let w = window();
        let g = AppState::get(&w);
        g.set_all_albums(cards(&[("Jellyfin's", "Someone", false)]));
        g.set_ma_all_albums(cards(&[
            ("Second", "One", true),
            ("First", "Two", false),
            ("Third", "One", false),
        ]));
        g.set_ma_all_playlists(cards(&[("Mix", "", false)]));
        g.set_music_mode(2);
        crate::libraries::with_music_assistant(&w);
        g.invoke_sidebar_select_grid(4);
        assert_eq!((g.get_active_nav(), g.get_library_entry()), (4, 4));
        let refresh = || {
            crate::browse::refresh_library_display(&w);
            shows(&g)
        };
        g.set_library_music_view(1);
        assert_eq!(refresh(), ["First", "Second", "Third"]);
        g.set_library_query("one".into());
        assert_eq!(refresh(), ["Second", "Third"]);
        g.set_library_filter_favorites(true);
        assert_eq!(refresh(), ["Second"]);
        // What the services have comes behind the library's own, as they sorted it; nothing of
        // theirs is a favorite.
        g.set_ma_library_more(cards(&[("Zone One", "", false), ("One More", "", false)]));
        assert_eq!(
            (refresh(), g.get_library_more()),
            (vec!["Second".into()], 0)
        );
        g.set_library_filter_favorites(false);
        assert_eq!(refresh(), ["Second", "Third", "Zone One", "One More"]);
        assert_eq!(g.get_library_more(), 2);
        g.set_library_query("nothing here".into());
        assert_eq!(refresh(), ["Zone One", "One More"]);
        g.set_library_filter_favorites(true);
        g.set_library_query("".into());
        g.set_library_music_view(2);
        assert!(refresh().is_empty(), "no favorite playlist");
        assert_eq!(g.get_library_more(), 0);
        g.set_library_filter_favorites(false);
        assert_eq!(refresh(), ["Mix"]);
        g.set_library_music_view(0);
        assert!(refresh().is_empty());
        g.invoke_sidebar_select_grid(3);
        g.set_library_music_view(1);
        assert_eq!(refresh(), ["Jellyfin's"]);
    }

    /// With the real keys: a search opens "All", the other views narrow it, an empty field leads back.
    #[test]
    fn a_search_shows_every_kind_best_first() {
        use super::super::find::tests::{account, answered, theirs};
        use super::super::shelves::tests::{card, fill};
        use std::sync::Mutex;
        let w = window();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(crate::config::FjordState::new()));
        crate::browse::wire_browse(&w, Arc::clone(&state), rt.handle().clone());
        crate::movies::wire_library(&w, &state, &rt);
        let music = Arc::new(account(&[("spotify", true)]));
        let known = "spotify/track/p";
        fill(
            &music,
            vec![
                card(Kind::Artist, "Boat", "", ""),
                card(Kind::Artist, "Someone", "", ""),
                card(Kind::Album, "Boats", "Someone", ""),
                card(Kind::Track, "Paper Boat", "The Harbors", known),
                card(Kind::Track, "A Boat", "Someone", ""),
                card(Kind::Playlist, "On a Boat", "", ""),
            ],
        );
        answered(
            &music,
            "boat",
            vec![
                (Kind::Track, theirs(Kind::Track, "Ship", "s")),
                (Kind::Track, theirs(Kind::Track, "Paper Boat", "p")),
                (Kind::Track, theirs(Kind::Track, "Boat", "b")),
                (Kind::Album, theirs(Kind::Album, "Sails", "a")),
            ],
        );
        state.lock().unwrap().ma_account = Some(Arc::clone(&music));
        state.lock().unwrap().config.active_mut().library_songs_sort = 1;
        g.set_show_login(false);
        g.set_music_mode(1);
        g.invoke_sidebar_open_grid(3);
        assert_eq!(shows(&g), ["Boat", "Someone"]);
        let press = |key: &str| {
            crate::keys::handle_key(key, false, false, false, &state, &w, rt.handle());
        };
        let key = |k: slint::platform::Key| slint::SharedString::from(k);
        use slint::platform::Key::{DownArrow, Escape, Return, RightArrow, UpArrow};
        let views = || g.get_library_views().iter().map(|v| v.id).next();

        g.set_library_sidebar_focused(false);
        g.set_library_header_focused(true);
        ["b", "o", "a", "t"].into_iter().for_each(press);
        assert_eq!((g.get_library_music_view(), views()), (ALL, Some(ALL)));
        let own = ["Boat", "A Boat", "Boats", "Paper Boat", "On a Boat"];
        // Theirs: what's called that, then as they sorted it. The song that's in the library isn't
        // there twice.
        let all: Vec<&str> = own.into_iter().chain(["Boat", "Sails", "Ship"]).collect();
        assert_eq!(shows(&g), all);
        let what = g.get_library_display();
        let what: Vec<_> = what.iter().map(|c| c.subtitle).take(5).collect();
        let by = "Song · The Harbors";
        assert_eq!(
            what,
            [
                "Artist",
                "Song · Someone",
                "Album · Someone",
                by,
                "Playlist"
            ]
        );
        assert_eq!((g.get_library_found(), g.get_library_more()), (5, 3));
        assert!(!g.get_library_sortable() && g.get_ma_more_note().is_empty());

        // The line has only the views, and starts at the one that shows; the field is right of them.
        press(&key(DownArrow));
        press(&key(UpArrow));
        assert!(g.get_library_sort_focused() && !g.get_library_header_focused());
        assert_eq!(g.get_library_sort_cursor(), 0);
        for _ in 0..9 {
            press(&key(RightArrow));
        }
        assert_eq!(g.get_library_sort_cursor(), 5);
        assert!(!g.get_library_sort_focused() && g.get_library_header_focused());
        g.set_library_header_focused(false);
        g.set_library_sort_focused(true);
        g.set_library_sort_cursor(3);
        press(&key(Return));
        assert!(g.get_library_list() && g.get_library_sortable());
        assert_eq!(shows(&g), ["A Boat", "Paper Boat", "Ship", "Boat"]);
        assert_eq!((g.get_library_found(), g.get_library_more()), (2, 2));

        // Emptied in "All": back to where it was begun, sorted as it was.
        g.invoke_library_music_view_changed(ALL);
        assert_eq!(shows(&g), all);
        g.set_library_header_focused(true);
        press(&key(Escape));
        assert_eq!((g.get_library_music_view(), views()), (0, Some(0)));
        assert_eq!((g.get_library_sort(), g.get_library_more()), (0, 0));
        assert_eq!(shows(&g), ["Boat", "Someone"]);
        // In another view: that one stays.
        g.set_library_header_focused(true);
        press("b");
        g.invoke_library_music_view_changed(3);
        g.set_library_header_focused(true);
        press(&key(Escape));
        assert_eq!((g.get_library_music_view(), views()), (3, Some(0)));
        assert_eq!(shows(&g), ["Paper Boat", "A Boat"], "Z→A, as it's set");

        // Nothing is just that: the nearest.
        g.set_library_header_focused(true);
        ["b", "a", "o", "t"].into_iter().for_each(press);
        let near = ["Boat", "Boats", "A Boat", "Paper Boat", "On a Boat"];
        assert_eq!(shows(&g), near);
        assert!(g.get_ma_more_note().starts_with("Searching"));
        press(&key(DownArrow));
        assert_eq!(g.get_library_focused(), 0);
    }

    /// A list that comes again behind the open grid: the focus stays on its album.
    #[test]
    fn the_focus_follows_its_card() {
        let w = window();
        let g = AppState::get(&w);
        g.set_music_mode(2);
        crate::libraries::with_music_assistant(&w);
        g.invoke_sidebar_select_grid(4);
        g.set_library_music_view(1);
        g.set_ma_all_albums(cards(&[("B", "", false), ("D", "", false)]));
        crate::browse::refresh_library_display(&w);
        g.set_library_focused(1);
        g.set_ma_all_albums(cards(&[
            ("A", "", false),
            ("C", "", false),
            ("D", "", false),
        ]));
        crate::browse::refresh_library_in_place(&w);
        assert_eq!(g.get_library_focused(), 2);
        g.set_ma_all_albums(cards(&[("A", "", false)]));
        crate::browse::refresh_library_in_place(&w);
        assert_eq!(g.get_library_focused(), 0, "gone: the last one there");
    }
}
