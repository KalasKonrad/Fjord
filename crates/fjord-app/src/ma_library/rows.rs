// ── fjord-app · ma_library/rows.rs ───────────────────────────────────────────
//   Music Assistant's rows on the Music page: what was played last, playlists, favorites, new albums and
//   songs, artists, radio stations. New albums are also Home's music row while all music is from there.
//   Card / card_items   an item as a card (any thread) → CardItem, with the picture that's known already
//                       (cards_and_wanted: which pictures are missing is the caller's; made: only the cards);
//                       a cover has a badge only for a service's things, a list says it of each (origin.rs)
//   Place               rows, the library's grid or its list of songs: how large the pictures are, and which
//                       cards get them
//   item_type           the Fjord item type of its kind
//   ROWS                each row's AppState model
//   models / patch      every card model that can hold one of these cards (also search's, the artist
//                       page's albums and the library's grid)
//   refresh             asks for all rows at once, and which services the account has (mod.rs, Mode); one that
//                       fails keeps what it shows (the focus follows its card)
//   refresh_if_old / _if_changed  the Music page / Home was opened
//   swapped             Jellyfin's rows and these took each other's place: so do the keys
//   clear               signed out: no rows, and the focus isn't left in one
//   changed             the library changed on the server: at once while the page is open, else when it opens
//   fair                a mixed row's share of each kind
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use anyhow::Result;
use fjord_music_assistant::api::{Client, Listing};
use fjord_music_assistant::items::{Item, Kind};
use slint::{Global, Model, ModelRc, VecModel};
use tracing::debug;

use super::origin::Origins;
use super::{Account, Ctx, ask, covers, item_id};
use crate::playback::fmt_secs;
use crate::{AppState, CardItem};

const PER_ROW: u32 = 20;
const PLAYLISTS: u32 = 30;
/// Opening the Music page asks again after this.
const FRESH: Duration = Duration::from_secs(30);
/// A sync or several favorites in a row send many changes: one refresh for all of them.
pub(super) const SETTLES: Duration = Duration::from_secs(2);

pub(super) fn item_type(kind: Kind) -> &'static str {
    match kind {
        Kind::Album => "MusicAlbum",
        Kind::Artist => "MusicArtist",
        Kind::Playlist => "Playlist",
        Kind::Radio => "Radio",
        Kind::Track | Kind::Other => "Audio",
    }
}

/// What a card shows of an item; can be made on any thread.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Card {
    pub id: String,
    pub item_type: &'static str,
    pub title: String,
    pub subtitle: String,
    pub year: i32,
    pub favorite: bool,
    pub cover: Option<String>,
    /// Where it's from: in a list, and on a cover.
    pub label: String,
    pub badge: String,
    /// `Item::known_as`
    pub known_as: Vec<String>,
    /// A song's.
    pub album: String,
    pub length: String,
}

impl Card {
    pub(super) fn new(item: &Item, origins: &Origins) -> Card {
        let subtitle = match item.kind {
            Kind::Playlist => item.owner.clone(),
            Kind::Artist | Kind::Radio => String::new(),
            _ => item.artist_names(),
        };
        let song = item.kind == Kind::Track;
        let length = (song && item.duration > 0.0).then(|| fmt_secs(item.duration).to_string());
        Card {
            id: item_id(&item.uri),
            item_type: item_type(item.kind),
            title: item.title(),
            subtitle,
            // A song has only its album's.
            year: item
                .year
                .or(item.album.as_ref().and_then(|a| a.year))
                .unwrap_or(0),
            favorite: item.favorite,
            cover: item.cover.clone(),
            label: origins.label(item),
            badge: origins.badge(item),
            known_as: item.known_as.clone(),
            album: match &item.album {
                Some(album) if song => album.title(),
                _ => String::new(),
            },
            length: length.unwrap_or_default(),
        }
    }
}

/// Where cards are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Rows,
    /// Hundreds of them.
    Grid,
    /// Thousands, without a picture.
    List,
}

/// The cards for `old`'s place (UI thread). A picture comes from the ones the account has, else from
/// the card that was there; the rest are fetched and come later.
pub(super) fn card_items(
    ctx: &Ctx,
    account: &Arc<Account>,
    old: &ModelRc<CardItem>,
    cards: Vec<Card>,
    place: Place,
) -> ModelRc<CardItem> {
    let (model, wanted) = cards_and_wanted(account, old, cards, place);
    covers::fill(ctx, account, wanted, place);
    model
}

/// The same, and what the caller is to fetch: card id → cover.
pub(super) fn cards_and_wanted(
    account: &Account,
    old: &ModelRc<CardItem>,
    cards: Vec<Card>,
    place: Place,
) -> (ModelRc<CardItem>, Vec<(String, String)>) {
    let (fresh, wanted) = made(account, old, cards, place);
    (crate::apply_cards_preserving_identity(old, fresh), wanted)
}

pub(super) fn made(
    account: &Account,
    old: &ModelRc<CardItem>,
    cards: Vec<Card>,
    place: Place,
) -> (Vec<CardItem>, Vec<(String, String)>) {
    let mut wanted = Vec::new();
    let fresh = cards
        .into_iter()
        .map(|c| {
            let cover = c.cover.as_ref().filter(|_| place != Place::List);
            let known = cover.and_then(|c| covers::known(account, c));
            let poster = match (known, cover) {
                (Some(pixels), _) => Some(slint::Image::from_rgba8(pixels)),
                (None, Some(cover)) => {
                    wanted.push((c.id.clone(), cover.clone()));
                    old.iter()
                        .find(|o| o.has_poster && o.id.as_str() == c.id)
                        .map(|o| o.poster)
                }
                (None, None) => None,
            };
            CardItem {
                id: c.id.into(),
                item_type: c.item_type.into(),
                title: c.title.into(),
                subtitle: c.subtitle.into(),
                year: c.year,
                is_favorite: c.favorite,
                has_poster: poster.is_some(),
                poster: poster.unwrap_or_default(),
                source: match place {
                    Place::List => c.label.into(),
                    _ => c.badge.into(),
                },
                album: c.album.into(),
                length: c.length.into(),
                ..Default::default()
            }
        })
        .collect();
    (fresh, wanted)
}

type Get = fn(&AppState) -> ModelRc<CardItem>;
type Set = fn(&AppState, ModelRc<CardItem>);

/// The Music page's rows before them are Jellyfin's (AppState.music-rows).
pub(crate) const FIRST_ROW: i32 = 4;

/// In the order `fetch` gives them and AppState.music-rows has them, from FIRST_ROW on.
const ROWS: [(Get, Set); 7] = [
    (|g| g.get_ma_recent(), |g, m| g.set_ma_recent(m)),
    (|g| g.get_ma_playlists(), |g, m| g.set_ma_playlists(m)),
    (|g| g.get_ma_favorites(), |g, m| g.set_ma_favorites(m)),
    (|g| g.get_ma_new_albums(), |g, m| g.set_ma_new_albums(m)),
    (|g| g.get_ma_new_songs(), |g, m| g.set_ma_new_songs(m)),
    (|g| g.get_ma_artists(), |g, m| g.set_ma_artists(m)),
    (|g| g.get_ma_radios(), |g, m| g.set_ma_radios(m)),
];

/// Home's row with new music (AppState.home-rows).
const HOME_ROW: i32 = 4;

/// Every model a card of Music Assistant's can be in (context_menu::card_models lists them too).
pub(crate) fn models(g: &AppState) -> Vec<ModelRc<CardItem>> {
    let mut all: Vec<_> = ROWS.iter().map(|(get, _)| get(g)).collect();
    all.extend(crate::search::models(g));
    all.extend(super::grid::models(g));
    all.push(g.get_artist_albums());
    all
}

/// Changes cards in place; only those that differ after it are written.
pub(crate) fn patch(models: &[ModelRc<CardItem>], change: impl Fn(&mut CardItem)) {
    for model in models {
        for i in 0..model.row_count() {
            let Some(old) = model.row_data(i) else {
                continue;
            };
            let mut card = old.clone();
            change(&mut card);
            if card != old {
                model.set_row_data(i, card);
            }
        }
    }
}

/// The account is gone. The keys go to the first row that's left.
pub(super) fn clear(g: &AppState) {
    for (_, set) in ROWS {
        set(g, ModelRc::new(VecModel::default()));
    }
    if ours(g, g.get_focused_section()) {
        to_first_row(g);
    }
}

/// Jellyfin's rows and these took each other's place (AppState.music-mode): the keys go on in the row
/// with the same things, as far as it's shown.
pub(super) fn swapped(g: &AppState) {
    let row = g.get_focused_section();
    if row < 0 || g.get_show_library() || g.get_show_browse() {
        return;
    }
    let to = match g.get_active_nav() {
        0 if row == HOME_ROW => row,
        // Recently Added → New Albums, Recently Played, Favorites, Playlists.
        4 if g.get_music_one() && row < FIRST_ROW => [7, 4, 6, 5][row as usize],
        4 if g.get_music_mode() == 0 && row >= FIRST_ROW => match row {
            4 => 1,
            5 => 3,
            6 => 2,
            _ => 0,
        },
        _ => return,
    };
    let shown = g.invoke_nav_row_order().iter().any(|r| r == to);
    match g.invoke_section_len(to) {
        n if n > 0 && shown => {
            g.set_focused_section(to);
            g.set_focused_card(g.get_focused_card().min(n - 1));
        }
        _ => to_first_row(g),
    }
}

/// The keys to the page's first row, or to the sidebar when it has none.
fn to_first_row(g: &AppState) {
    let first = g.invoke_find_first_section();
    let first = if g.invoke_section_len(first) > 0 {
        first
    } else {
        -1
    };
    g.set_focused_section(first);
    g.set_focused_card(0);
}

// ── refresh ───────────────────────────────────────────────────────────────────
/// `max` items of the lists together, every list getting the same share as far as it has that many.
fn fair(lists: Vec<Vec<Item>>, max: usize) -> Vec<Item> {
    let mut share = 0;
    while share < max && lists.iter().map(|l| l.len().min(share + 1)).sum::<usize>() <= max {
        share += 1;
    }
    lists
        .into_iter()
        .flat_map(|l| l.into_iter().take(share))
        .collect()
}

/// The rows; None = couldn't be fetched.
async fn fetch(client: &Client) -> [Option<Vec<Item>>; 7] {
    let list = |kind, favorites, field, limit| {
        let sort = Some((field, true));
        client.library(
            kind,
            Listing {
                favorites,
                sort,
                limit,
            },
        )
    };
    let favorites = async {
        let of = |kind| list(kind, true, "favorite_timestamp", PER_ROW);
        let (playlists, albums, artists, songs, radios) = tokio::try_join!(
            of(Kind::Playlist),
            of(Kind::Album),
            of(Kind::Artist),
            of(Kind::Track),
            of(Kind::Radio)
        )?;
        let kinds = vec![playlists, albums, artists, songs, radios];
        anyhow::Ok(fair(kinds, PER_ROW as usize))
    };
    let (recent, playlists, favorites, albums, songs, artists, radios) = tokio::join!(
        client.recently_played(PER_ROW),
        list(Kind::Playlist, false, "last_played", PLAYLISTS),
        favorites,
        list(Kind::Album, false, "timestamp_added", PER_ROW),
        list(Kind::Track, false, "timestamp_added", PER_ROW),
        list(Kind::Artist, false, "play_count", PER_ROW),
        list(Kind::Radio, false, "last_played", PER_ROW),
    );
    let kept = |what: &str, r: Result<Vec<Item>>| {
        r.inspect_err(|e| debug!("music assistant library: {what}: {e:#}"))
            .ok()
    };
    [
        kept("recently played", recent),
        kept("playlists", playlists),
        kept("favorites", favorites),
        kept("new albums", albums),
        kept("new songs", songs),
        kept("artists", artists),
        kept("radio", radios),
    ]
}

pub(super) fn refresh(ctx: &Ctx, account: &Arc<Account>) {
    if account.rows_loading.swap(true, Ordering::SeqCst) {
        account.rows_old.store(true, Ordering::SeqCst);
        return;
    }
    account.rows_old.store(false, Ordering::SeqCst);
    *account.rows_at.lock().unwrap() = Some(Instant::now());
    let ctx2 = ctx.clone();
    let account2 = Arc::clone(account);
    ask(
        ctx,
        |account| async move {
            // One that's refused because the token is dead must be heard of (`ask`).
            account.client.me().await?;
            Ok(tokio::join!(
                fetch(&account.client),
                account.client.sources()
            ))
        },
        move |w, lists| {
            account2.rows_loading.store(false, Ordering::SeqCst);
            let g = AppState::get(w);
            let Ok((lists, sources)) = lists else {
                // Again when the page opens or the server is back.
                *account2.rows_at.lock().unwrap() = None;
                return;
            };
            if let Ok(sources) = &sources {
                *account2.sources.lock().unwrap() = sources.clone();
            }
            let origins = account2.origins();
            let focused = focused_card(&g);
            for ((get, set), items) in ROWS.into_iter().zip(lists) {
                let Some(items) = items else { continue };
                account2.remember(&items);
                let cards = items.iter().map(|i| Card::new(i, &origins)).collect();
                set(
                    &g,
                    card_items(&ctx2, &account2, &get(&g), cards, Place::Rows),
                );
            }
            if let Some((row, id)) = focused {
                follow(&g, row, &id);
            }
            match sources {
                Ok(_) => {
                    account2.loaded.store(true, Ordering::SeqCst);
                    super::apply_mode(&ctx2, w);
                }
                Err(e) => debug!("music assistant library: its services: {e:#}"),
            }
            if account2.rows_old.load(Ordering::SeqCst) {
                refresh(&ctx2, &account2);
            }
        },
    );
}

/// Which card of these rows has the focus: its row number (dashboard_rows.rs) and id.
fn focused_card(g: &AppState) -> Option<(i32, String)> {
    let row = g.get_focused_section();
    if !ours(g, row) {
        return None;
    }
    let card = g.invoke_section_card_item(row, g.get_focused_card());
    Some((row, card.id.to_string()))
}

/// The focus stays on that card, else in its row, else on the page.
fn follow(g: &AppState, row: i32, id: &str) {
    let cards = g.invoke_nav_rows().row_data(row as usize);
    let cards = cards.map(|r| r.items).unwrap_or_default();
    match cards.row_count() as i32 {
        0 => to_first_row(g),
        n => {
            let at = cards.iter().position(|c| c.id.as_str() == id);
            let kept = g.get_focused_card().min(n - 1);
            g.set_focused_card(at.map_or(kept, |i| i as i32));
        }
    }
}

/// `row` of the page that shows is one of these.
fn ours(g: &AppState, row: i32) -> bool {
    match g.get_active_nav() {
        4 => row >= FIRST_ROW && page_open(g),
        0 => row == HOME_ROW && page_open(g),
        _ => false,
    }
}

/// The page that shows has rows of these.
fn page_open(g: &AppState) -> bool {
    let nav = g.get_active_nav();
    !g.get_show_library() && (nav == 4 || (nav == 0 && g.get_music_one()))
}

pub(super) fn just_loaded(account: &Account) -> bool {
    let at = account.rows_at.lock().unwrap();
    at.is_some_and(|t| t.elapsed() < FRESH)
}

/// The Music page is opened.
pub(super) fn refresh_if_old(ctx: &Ctx) {
    if let Some(account) = ctx.account()
        && (!just_loaded(&account) || account.rows_old.load(Ordering::SeqCst))
    {
        refresh(ctx, &account);
    }
}

/// Home is opened.
pub(super) fn refresh_if_changed(ctx: &Ctx) {
    if let Some(account) = ctx.account()
        && account.rows_old.load(Ordering::SeqCst)
    {
        refresh(ctx, &account);
    }
}

/// Something in the library changed (UI thread).
pub(super) fn changed(ctx: &Ctx, account: &Arc<Account>) {
    if account.rows_old.swap(true, Ordering::SeqCst) {
        return;
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(SETTLES).await;
        let _ = slint::invoke_from_event_loop(move || {
            let open = ctx
                .window
                .upgrade()
                .is_some_and(|w| page_open(&AppState::get(&w)));
            if open && super::is_current(&ctx.state, &account) {
                refresh(&ctx, &account);
            }
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mixed_row_gives_every_kind_its_share() {
        let list = |name: &str, n: usize| -> Vec<Item> {
            (0..n)
                .map(|i| Item {
                    name: format!("{name}{i}"),
                    ..Default::default()
                })
                .collect()
        };
        let names = |lists: Vec<Vec<Item>>, max| -> Vec<String> {
            fair(lists, max).into_iter().map(|i| i.name).collect()
        };
        assert_eq!(
            names(vec![list("a", 1), list("b", 0), list("c", 9)], 6),
            ["a0", "c0", "c1", "c2", "c3", "c4"]
        );
        assert_eq!(
            names(vec![list("a", 2), list("b", 1)], 6),
            ["a0", "a1", "b0"]
        );
        assert!(names(vec![list("a", 0)], 6).is_empty());
    }

    #[test]
    fn signing_out_takes_the_keys_out_of_the_rows() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let cards = |n: usize| ModelRc::new(VecModel::from(vec![CardItem::default(); n]));
        g.set_active_nav(4);
        g.set_music_mode(2);
        g.set_recently_added_albums(cards(3));
        for jellyfin_has_music in [true, false] {
            if !jellyfin_has_music {
                g.set_recently_added_albums(cards(0));
            }
            g.set_ma_playlists(cards(5));
            g.set_focused_section(FIRST_ROW + 1);
            g.set_focused_card(4);
            clear(&g);
            let first = if jellyfin_has_music { 0 } else { -1 };
            assert_eq!((g.get_focused_section(), g.get_focused_card()), (first, 0));
        }
        assert!(g.get_sidebar_kb_active());
    }

    /// Jellyfin's rows go, Music Assistant's come, and back: the keys stay with the same things.
    #[test]
    fn the_keys_follow_the_rows_that_take_over() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let cards = |n: usize| ModelRc::new(VecModel::from(vec![CardItem::default(); n]));
        g.set_recently_added_albums(cards(9));
        g.set_music_playlists(cards(2));
        g.set_ma_new_albums(cards(5));
        g.set_ma_playlists(cards(8));
        g.set_ma_radios(cards(1));
        let at = || (g.get_focused_section(), g.get_focused_card());
        let to = |mode: i32| {
            g.set_music_mode(mode);
            swapped(&g);
            at()
        };
        g.set_active_nav(4);
        g.set_focused_section(0);
        g.set_focused_card(7);
        assert_eq!(to(1), (7, 4), "New Albums, as far as it goes");
        assert_eq!(g.invoke_section_len(0), 0, "Jellyfin's row isn't shown");
        assert_eq!(to(0), (0, 4));
        assert_eq!(g.invoke_section_len(7), 0);
        g.set_focused_section(3);
        assert_eq!(to(1).0, 5, "Playlists");
        g.set_focused_section(10);
        g.set_focused_card(0);
        assert_eq!(to(0), (0, 0), "Jellyfin has no stations");
        // Side by side nothing moves; from there these rows can take over too.
        assert_eq!(to(2), (0, 0));
        assert_eq!(to(1), (7, 0));
        // Home's music row.
        g.set_active_nav(0);
        g.set_focused_section(4);
        g.set_focused_card(4);
        assert_eq!(to(0), (4, 4));
        g.set_focused_card(8);
        assert_eq!(to(1), (4, 4));
        // The sidebar keeps the keys.
        g.set_focused_section(-1);
        assert_eq!(to(0).0, -1);
    }

    /// app_state.slint lists the types with a square cover itself.
    #[test]
    fn all_music_has_covers() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let kinds = [
            Kind::Album,
            Kind::Artist,
            Kind::Playlist,
            Kind::Track,
            Kind::Radio,
        ];
        for kind in kinds {
            assert!(g.invoke_is_cover(item_type(kind).into()), "{kind:?}");
        }
        for other in ["Movie", "Series", "BoxSet", "DiscoverTv", ""] {
            assert!(!g.invoke_is_cover(other.into()), "{other}");
        }
    }

    #[test]
    fn a_card_says_what_its_item_is() {
        let artist = |name: &str| Item {
            name: name.into(),
            ..Default::default()
        };
        let song = Item {
            uri: "library://track/3".into(),
            kind: Kind::Track,
            name: "A Song".into(),
            version: "Live".into(),
            artists: vec![artist("One"), artist("Two")],
            album: Some(Box::new(artist("An Album"))),
            duration: 125.0,
            provider: "library".into(),
            favorite: true,
            ..Default::default()
        };
        let origins = Origins::default();
        let card = Card::new(&song, &origins);
        assert_eq!(card.id, "ma:library://track/3");
        assert_eq!((card.item_type, card.favorite), ("Audio", true));
        assert_eq!(card.title, "A Song (Live)");
        assert_eq!(card.subtitle, "One, Two");
        assert_eq!(
            (card.album.as_str(), card.length.as_str()),
            ("An Album", "2:05")
        );
        assert_eq!(card.badge, "", "it's in the library");
        let theirs = Item {
            provider: "spotify--a1b2".into(),
            kind: Kind::Radio,
            ..Default::default()
        };
        let card = Card::new(&theirs, &origins);
        assert_eq!((card.item_type, card.badge.as_str()), ("Radio", "Spotify"));
        let playlist = Item {
            kind: Kind::Playlist,
            owner: "Someone".into(),
            ..Default::default()
        };
        let card = Card::new(&playlist, &origins);
        assert_eq!(
            (card.item_type, card.subtitle.as_str()),
            ("Playlist", "Someone")
        );
    }
}
