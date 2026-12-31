// ── fjord-app · ma_library/shelves.rs ────────────────────────────────────────
//   The person's whole library, a list for each kind, kept as long as the account is in use: what the Music
//   grid shows (grid.rs) and what a search looks through before anybody else is asked (find.rs).
//   KINDS          the lists, by AppState.library-music-view
//   Shelf          one list: its cards, whether it loads, is as it is now, changed meanwhile, failed; its note
//                  is what the empty grid says (AppState.ma-library-note)
//   load / load_all  asked for once, again after a change; whoever shows it hears when it's there
//   changed        the library changed on the server: what shows is asked for at once, the rest when it's needed
//   find / Hits    the cards a search's words mean, best first, favorites before others that fit as well
//   Shelves::knows  something a service has is in the library already
//   with_album_artists  the server's artists are only those of songs: the others of the person's own files
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashSet;
use std::sync::Arc;

use fjord_music_assistant::api::Listing;
use fjord_music_assistant::items::{Item, Kind, Source};
use slint::Global;
use tracing::debug;

use super::rows::{Card, SETTLES};
use super::{Account, Ctx, ask, grid, is_current};
use crate::matching::{self, Named, Query, Typos};
use crate::{AppState, MainWindow, short_error};

pub(super) const KINDS: [Kind; 5] = [
    Kind::Artist,
    Kind::Album,
    Kind::Playlist,
    Kind::Track,
    Kind::Radio,
];

/// The grid draws a card for each; the list of songs only what's in view.
const MOST_CARDS: u32 = 3000;
const MOST_SONGS: u32 = 20_000;
/// The server's name for the artist of an album that has none.
const UNKNOWN: &str = "[unknown]";

pub(super) fn at(kind: Kind) -> usize {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0)
}

#[derive(Default)]
pub(super) struct Shelf {
    pub cards: Arc<Vec<Card>>,
    /// The cards' names at the services.
    known: HashSet<String>,
    /// The grid has these cards.
    pub drawn: bool,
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

    fn put(&mut self, mut cards: Vec<Card>) {
        cards.sort_by_cached_key(|c| c.title.to_lowercase());
        self.known = cards.iter().flat_map(|c| c.known_as.clone()).collect();
        self.cards = Arc::new(cards);
        self.drawn = false;
    }

    fn changed(&mut self) {
        self.current = false;
        self.again = self.loading;
    }

    /// It has never been here, and is on its way.
    pub fn awaited(&self) -> bool {
        self.loading && self.cards.is_empty()
    }

    /// What the grid says while it's empty.
    pub fn note(&self) -> String {
        match &self.failed {
            _ if self.loading => "Loading…".into(),
            Some(why) => format!("Couldn't load it — {why}"),
            None => "Nothing here yet".into(),
        }
    }
}

#[derive(Default)]
pub(super) struct Shelves {
    pub shelves: [Shelf; 5],
    /// A change was heard of, and what shows is about to be asked for again.
    settling: bool,
}

impl Shelves {
    pub fn knows(&self, shelf: usize, card: &Card) -> bool {
        let known = &self.shelves[shelf].known;
        card.known_as.iter().any(|name| known.contains(name))
    }

    /// ♥ on or off, as the cards on the screen have it.
    pub fn favorite(&mut self, id: &str, on: bool) {
        for shelf in &mut self.shelves {
            if let Some(i) = shelf.cards.iter().position(|c| c.id == id)
                && shelf.cards[i].favorite != on
            {
                Arc::make_mut(&mut shelf.cards)[i].favorite = on;
            }
        }
    }
}

// ── find ──────────────────────────────────────────────────────────────────────
impl Named for Card {
    fn title(&self) -> &str {
        &self.title
    }

    fn beside(&self) -> [&str; 2] {
        match self.item_type {
            "MusicAlbum" | "Audio" => [&self.subtitle, &self.album],
            _ => ["", ""],
        }
    }

    fn year(&self) -> i32 {
        self.year
    }
}

#[derive(Clone, Default)]
pub(super) struct Hits {
    cards: Arc<Vec<Card>>,
    places: Vec<(u32, usize)>,
}

impl Hits {
    pub fn len(&self) -> usize {
        self.places.len()
    }

    /// How well each fits, and the card.
    pub fn best(&self, most: usize) -> impl Iterator<Item = (u32, &Card)> {
        let some = self.places.iter().take(most);
        some.map(|(rank, i)| (*rank, &self.cards[*i]))
    }
}

pub(super) fn find(account: &Account, query: &Query, typos: Typos) -> [Hits; 5] {
    let lists = {
        let known = account.shelves.lock().unwrap();
        std::array::from_fn::<_, 5, _>(|i| Arc::clone(&known.shelves[i].cards))
    };
    lists.map(|cards| {
        let mut places = matching::ranks(query, &cards, typos);
        places.sort_by_key(|(rank, i)| (*rank, !cards[*i].favorite));
        Hits { cards, places }
    })
}

// ── load ──────────────────────────────────────────────────────────────────────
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

/// For a search, which looks through all of them.
pub(super) fn load_all(ctx: &Ctx, account: &Arc<Account>) {
    for shelf in 0..KINDS.len() {
        load(ctx, account, shelf);
    }
}

/// UI thread.
pub(super) fn load(ctx: &Ctx, account: &Arc<Account>, shelf: usize) {
    if !account.shelves.lock().unwrap().shelves[shelf].begin() {
        return;
    }
    let kind = KINDS[shelf];
    let (ctx2, account2) = (ctx.clone(), Arc::clone(account));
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
            let items = if kind == Kind::Artist {
                let (artists, albums) = tokio::join!(
                    account.client.library(kind, everything),
                    account.client.library(Kind::Album, everything)
                );
                let sources = account.sources.lock().unwrap().clone();
                with_album_artists(artists?, albums?, &sources)
            } else {
                account.client.library(kind, everything).await?
            };
            let origins = account.origins();
            let cards = items.iter().map(|i| Card::new(i, &origins));
            Ok(cards.collect::<Vec<_>>())
        },
        move |w, answer| {
            let why = answer.as_ref().err().map(short_error);
            let again = {
                let mut known = account2.shelves.lock().unwrap();
                let list = &mut known.shelves[shelf];
                let again = list.end(why.clone());
                if let Ok(cards) = answer {
                    debug!("music assistant library: {} {kind:?}(s)", cards.len());
                    list.put(cards);
                }
                again
            };
            grid::came(&ctx2, w, shelf, why);
            crate::search::changed(&ctx2, w);
            if again && needed(w, shelf) {
                load(&ctx2, &account2, shelf);
            }
        },
    );
}

/// Something on the screen shows this list, or what a search found in it.
fn needed(w: &MainWindow, shelf: usize) -> bool {
    let g = AppState::get(w);
    grid::shows(&g, shelf) || crate::search::open(&g)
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
            let Some(w) = ctx.window.upgrade() else {
                return;
            };
            if is_current(&ctx.state, &account) {
                for shelf in (0..KINDS.len()).filter(|s| needed(&w, *s)) {
                    load(&ctx, &account, shelf);
                }
            }
        });
    });
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A card of the library's: title, who it's by, its name at a service.
    pub(crate) fn card(kind: Kind, title: &str, by: &str, known_as: &str) -> Card {
        let item = Item {
            uri: format!("library://{}/{title}", kind.wire()),
            provider: "library".into(),
            kind,
            name: title.into(),
            artists: vec![Item {
                name: by.into(),
                ..Default::default()
            }],
            known_as: vec![known_as.into()],
            ..Default::default()
        };
        Card::new(&item, &Default::default())
    }

    /// Lists that are there, as if they had been loaded.
    pub(crate) fn fill(account: &Account, cards: Vec<Card>) {
        let mut known = account.shelves.lock().unwrap();
        for (shelf, kind) in known.shelves.iter_mut().zip(KINDS) {
            let its = |c: &&Card| c.item_type == super::super::rows::item_type(kind);
            shelf.begin();
            shelf.put(cards.iter().filter(its).cloned().collect());
            shelf.end(None);
        }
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
                album(&["Two", UNKNOWN], "jellyfin"),
                album(&["Three"], "spotify"),
            ],
            &[source("jellyfin", false), source("spotify", true)],
        );
        let names: Vec<_> = all.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["one", "Two"], "once each, of own files only");
        assert_eq!(all[1].cover.as_deref(), Some("the album's"));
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

    #[test]
    fn what_is_found_in_the_library() {
        let c = fjord_music_assistant::api::Client::new("http://music.example", "t").unwrap();
        let account = Account::new(c);
        fill(
            &account,
            vec![
                card(Kind::Track, "Paper Boat", "The Harbors", "spotify/track/a"),
                card(Kind::Track, "A Boat", "Someone", ""),
                card(Kind::Track, "Boat House", "Someone", ""),
                card(Kind::Artist, "Boat", "", ""),
            ],
        );
        account
            .shelves
            .lock()
            .unwrap()
            .favorite("ma:library://track/Boat House", true);
        let titles = |words: &str, kind| -> Vec<String> {
            let hits = &find(&account, &Query::new(words), Typos::None)[at(kind)];
            hits.best(9).map(|(_, c)| c.title.clone()).collect()
        };
        assert_eq!(titles("boat", Kind::Artist), ["Boat"]);
        assert_eq!(
            titles("boat", Kind::Track),
            ["A Boat", "Boat House", "Paper Boat"]
        );
        assert_eq!(
            titles("someone", Kind::Track),
            ["Boat House", "A Boat"],
            "the favorite before one that fits as well"
        );
        assert!(titles("baot", Kind::Track).is_empty());
        let known = account.shelves.lock().unwrap();
        let theirs = card(Kind::Track, "Paper Boat", "", "spotify/track/a");
        assert!(known.knows(at(Kind::Track), &theirs));
        assert!(!known.knows(at(Kind::Album), &theirs));
    }
}
