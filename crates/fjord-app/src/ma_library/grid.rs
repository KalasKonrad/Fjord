// ── fjord-app · ma_library/grid.rs ───────────────────────────────────────────
//   The whole library on the Music grid (LibraryGrid, browse::refresh_library_display) with its views,
//   sorting and search: behind the sidebar's Music while all music is from there (AppState.music-one),
//   else behind an entry of its own (libraries.rs).
//   VIEW_ID        that entry's library-view-id
//   SHELVES / cards  a view's list (Artists, Albums, Playlists, Songs, Radio: AppState.ma-all-*)
//   with_album_artists  the server's artists are only those of songs: the others of the person's own files
//   Shelf / Shelves  what's known of each list: loading, loaded, changed meanwhile, failed; its note is
//                  what the empty grid says (AppState.ma-library-note)
//   opened         the grid or another of its views shows: its list is asked for once, again after a change
//   changed        the library changed on the server: the shown list at once, the others when they show
//   search         what the music services have for the words in the grid's search field, for the view
//                  that shows (AppState.ma-library-more; the grid ends with it)
//   clear          the account is gone
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use fjord_music_assistant::api::Listing;
use fjord_music_assistant::items::{Item, Kind, Source};
use slint::{Global, Model, ModelRc};
use tracing::debug;

use super::rows::{Card, Place, SETTLES, card_items};
use super::{Account, Ctx, ask, is_current};
use crate::{AppState, CardItem, short_error, show_toast};

pub(crate) const VIEW_ID: &str = "ma:library";

/// The grid draws a card for each; the list of songs only what's in view.
const MOST_CARDS: u32 = 3000;
const MOST_SONGS: u32 = 20_000;
/// The server's name for the artist of an album that has none.
const UNKNOWN: &str = "[unknown]";
/// Of what the services have for a search.
const MORE: u32 = 30;

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

/// By AppState.library-music-view.
const SHELVES: [(Kind, Get, Set); 5] = [
    (
        Kind::Artist,
        |g| g.get_ma_all_artists(),
        |g, m| g.set_ma_all_artists(m),
    ),
    (
        Kind::Album,
        |g| g.get_ma_all_albums(),
        |g, m| g.set_ma_all_albums(m),
    ),
    (
        Kind::Playlist,
        |g| g.get_ma_all_playlists(),
        |g, m| g.set_ma_all_playlists(m),
    ),
    (
        Kind::Track,
        |g| g.get_ma_all_songs(),
        |g, m| g.set_ma_all_songs(m),
    ),
    (
        Kind::Radio,
        |g| g.get_ma_all_radios(),
        |g, m| g.set_ma_all_radios(m),
    ),
];

#[derive(Default)]
struct Shelf {
    loading: bool,
    /// Loaded, and nothing changed since.
    current: bool,
    /// Something changed while it loaded.
    again: bool,
    /// Why it couldn't be loaded.
    failed: Option<String>,
}

impl Shelf {
    /// It's to be asked for now.
    fn begin(&mut self) -> bool {
        !self.current && !std::mem::replace(&mut self.loading, true)
    }

    /// The answer is there; true = it's old already.
    fn end(&mut self, failed: Option<String>) -> bool {
        let again = std::mem::take(&mut self.again);
        self.loading = false;
        self.current = failed.is_none() && !again;
        self.failed = failed;
        again
    }

    fn changed(&mut self) {
        self.current = false;
        self.again = self.loading;
    }

    /// What the grid says while it's empty.
    fn note(&self) -> String {
        match &self.failed {
            _ if self.loading => "Loading…".into(),
            Some(why) => format!("Couldn't load it — {why}"),
            None => "Nothing here yet".into(),
        }
    }
}

/// An account's, by AppState.library-music-view.
#[derive(Default)]
pub(super) struct Shelves {
    shelves: [Shelf; 5],
    /// A change was heard of, and the shown list is about to be asked for again.
    settling: bool,
}

fn view(g: &AppState) -> usize {
    g.get_library_music_view().clamp(0, 4) as usize
}

/// The view's cards, as the server gave them (browse::refresh_library_display sorts them).
pub(crate) fn cards(g: &AppState) -> ModelRc<CardItem> {
    SHELVES[view(g)].1(g)
}

pub(super) fn models(g: &AppState) -> Vec<ModelRc<CardItem>> {
    let mut all: Vec<_> = SHELVES.iter().map(|(_, get, _)| get(g)).collect();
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

fn shown(g: &AppState) -> bool {
    g.get_show_library() && g.get_library_music_assistant()
}

fn push_note(g: &AppState, account: &Account) {
    let note = account.shelves.lock().unwrap().shelves[view(g)].note();
    g.set_ma_library_note(note.into());
}

/// The artists with the ones only named on albums of the person's own files. The server lists the
/// artists of songs alone; Jellyfin lists these too, and their music is there. They show an album's
/// picture where they have none.
fn with_album_artists(artists: Vec<Item>, albums: Vec<Item>, sources: &[Source]) -> Vec<Item> {
    let own_files = |album: &Item| {
        let own = |s: &Source| !s.streaming && album.services.contains(&s.domain);
        sources.iter().any(own)
    };
    let name = |i: &Item| i.name.to_lowercase();
    let mut known: HashSet<String> = artists.iter().map(name).collect();
    let mut all = artists;
    for album in albums.into_iter().filter(own_files) {
        for mut artist in album.artists {
            if artist.in_library() && artist.name != UNKNOWN && known.insert(name(&artist)) {
                artist.cover = artist.cover.or_else(|| album.cover.clone());
                all.push(artist);
            }
        }
    }
    all
}

/// UI thread.
pub(crate) fn opened(ctx: &Ctx) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    if !shown(&g) {
        return;
    }
    let view = view(&g);
    let (kind, get, set) = SHELVES[view];
    let wanted = account.shelves.lock().unwrap().shelves[view].begin();
    push_note(&g, &account);
    if !wanted {
        return;
    }
    let (ctx2, account2) = (ctx.clone(), Arc::clone(&account));
    ask(
        ctx,
        move |account| async move {
            let everything = Listing {
                favorites: false,
                sort: None,
                limit: match kind {
                    Kind::Track => MOST_SONGS,
                    _ => MOST_CARDS,
                },
            };
            if kind != Kind::Artist {
                return account.client.library(kind, everything).await;
            }
            let (artists, albums) = tokio::join!(
                account.client.library(kind, everything),
                account.client.library(Kind::Album, everything)
            );
            let sources = account.sources.lock().unwrap().clone();
            Ok(with_album_artists(artists?, albums?, &sources))
        },
        move |w, answer| {
            let why = answer.as_ref().err().map(short_error);
            let again = account2.shelves.lock().unwrap().shelves[view].end(why.clone());
            let g = AppState::get(w);
            match answer {
                Ok(items) => {
                    debug!("music assistant library: {} {kind:?}(s)", items.len());
                    let origins = account2.origins();
                    let cards = items.iter().map(|i| Card::new(i, &origins)).collect();
                    let cards = card_items(&ctx2, &account2, &get(&g), cards, place(kind));
                    set(&g, cards);
                }
                // An empty grid says it itself.
                Err(_) if get(&g).row_count() > 0 => show_toast(
                    ctx2.window.clone(),
                    format!("Couldn't load your music — {}", why.unwrap_or_default()),
                ),
                Err(_) => {}
            }
            push_note(&g, &account2);
            if shown(&g) && self::view(&g) == view {
                crate::browse::refresh_library_in_place(w);
            }
            // Another view was opened meanwhile, or this one is old already.
            if again || self::view(&g) != view {
                opened(&ctx2);
            }
        },
    );
}

/// Something in the library changed, or could have while the connection was gone (UI thread).
pub(super) fn changed(ctx: &Ctx, account: &Arc<Account>) {
    {
        let mut known = account.shelves.lock().unwrap();
        known.shelves.iter_mut().for_each(Shelf::changed);
        if std::mem::replace(&mut known.settling, true) {
            return;
        }
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(SETTLES).await;
        let _ = slint::invoke_from_event_loop(move || {
            account.shelves.lock().unwrap().settling = false;
            if is_current(&ctx.state, &account) {
                opened(&ctx);
            }
        });
    });
}

pub(super) fn clear(g: &AppState) {
    for (_, _, set) in SHELVES {
        set(g, ModelRc::default());
    }
    g.set_ma_library_note("".into());
    no_more(g);
}

// ── search ────────────────────────────────────────────────────────────────────
/// Nothing from the services (the words are gone, or too few).
fn no_more(g: &AppState) {
    if g.get_ma_library_more().row_count() > 0 {
        g.set_ma_library_more(ModelRc::default());
    }
    g.set_ma_more_note("".into());
}

/// The words in the grid's search field changed, or its view: what the services have for them comes
/// behind the library's own once typing pauses. Until then what they had for the words before stays.
pub(crate) fn search(ctx: &Ctx) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let g = AppState::get(&w);
    let words = |g: &AppState| super::search::words(&g.get_library_query()).to_string();
    let wanted = words(&g);
    let account = ctx.account().filter(|_| shown(&g));
    let turn = account
        .as_ref()
        .map(|a| a.more_turn.fetch_add(1, Ordering::SeqCst) + 1);
    let (Some(account), Some(turn)) = (account, turn) else {
        no_more(&g);
        return;
    };
    if wanted.chars().count() < super::search::LEAST {
        no_more(&g);
        return;
    }
    let view = view(&g);
    let kind = SHELVES[view].0;
    g.set_ma_more_note("Searching your music services…".into());
    let (ctx2, asked) = (ctx.clone(), wanted.clone());
    ask(
        ctx,
        move |account| async move {
            tokio::time::sleep(super::search::SETTLES).await;
            if account.more_turn.load(Ordering::SeqCst) != turn {
                return Ok(None);
            }
            let found = account.search(&asked, &[kind], MORE).await?;
            Ok(Some(found))
        },
        move |w, found| {
            let g = AppState::get(w);
            if account.more_turn.load(Ordering::SeqCst) != turn
                || !shown(&g)
                || self::view(&g) != view
                || words(&g) != wanted
            {
                return;
            }
            let mut found = match found {
                Ok(Some(found)) => found,
                Ok(None) => return,
                Err(e) => {
                    no_more(&g);
                    let note = format!("Couldn't search your music services — {}", short_error(&e));
                    g.set_ma_more_note(note.into());
                    crate::browse::refresh_library_in_place(w);
                    return;
                }
            };
            let mut items = found.take(kind);
            items.retain(|i| !i.in_library());
            debug!("music assistant library: {} more {kind:?}(s)", items.len());
            account.remember(&items);
            let origins = account.origins();
            let cards = items.iter().map(|i| Card::new(i, &origins)).collect();
            let old = g.get_ma_library_more();
            let place = match place(kind) {
                Place::Grid => Place::Rows,
                other => other,
            };
            g.set_ma_library_more(card_items(&ctx2, &account, &old, cards, place));
            g.set_ma_more_note("".into());
            crate::browse::refresh_library_in_place(w);
        },
    );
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

    #[test]
    fn an_albums_artist_is_an_artist_too() {
        let artist = |name: &str, provider: &str| Item {
            name: name.into(),
            provider: provider.into(),
            ..Default::default()
        };
        let album = |by: &[&str], service: &str| Item {
            artists: by.iter().map(|n| artist(n, "library")).collect(),
            services: vec![service.into()],
            cover: Some("the album's".into()),
            ..Default::default()
        };
        let source = |domain: &str, streaming| Source {
            domain: domain.into(),
            available: true,
            streaming,
            songs: true,
        };
        let mut theirs = album(&["One", "Two"], "jellyfin");
        theirs.artists.push(artist("At a service", "spotify"));
        let all = with_album_artists(
            vec![artist("one", "library")],
            vec![
                theirs,
                album(&["TWO", UNKNOWN], "jellyfin"),
                album(&["Three"], "spotify"),
            ],
            &[source("jellyfin", false), source("spotify", true)],
        );
        let names: Vec<_> = all.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["one", "Two"]);
        assert_eq!(all[1].cover.as_deref(), Some("the album's"));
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
        for (i, (_, _, set)) in SHELVES.iter().enumerate() {
            set(&g, cards(&[(&i.to_string(), "", false)]));
        }
        for i in 0..SHELVES.len() {
            g.set_library_music_view(i as i32);
            let title = super::cards(&g).row_data(0).unwrap().title;
            assert_eq!(title, i.to_string().as_str());
        }
    }

    /// One request at a time, another one only for what changed; the note says what's going on.
    #[test]
    fn a_list_is_asked_for_once() {
        let mut shelf = Shelf::default();
        assert!(shelf.begin());
        assert!(!shelf.begin(), "it loads already");
        assert_eq!(shelf.note(), "Loading…");
        assert!(!shelf.end(None));
        assert!(shelf.note().starts_with("Nothing here"));
        assert!(!shelf.begin(), "nothing changed");
        shelf.changed();
        assert!(shelf.begin());
        shelf.changed();
        assert!(shelf.end(None), "it changed while it loaded");
        assert!(shelf.begin());
        assert!(!shelf.end(Some("no answer".into())));
        assert_eq!(shelf.note(), "Couldn't load it — no answer");
        assert!(shelf.begin(), "tried again when it shows again");
        assert_eq!(shelf.note(), "Loading…");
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
