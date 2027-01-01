// ── fjord-app · ma_library/find.rs ───────────────────────────────────────────
//   What a search's words mean in music: the person's own from the lists Fjord has (shelves.rs), at once, and
//   what their music services have besides, once the server has asked them. For the Music grid (grid.rs) and
//   the sidebar's Search (crate::search), which show the same answers.
//   want       the words changed: the services are asked once typing pauses, one request at a time, always for
//              all kinds. Spotify lets the server ask twice a second and a request more only makes the queue
//              longer; what's typed on meanwhile is asked for after the answer, and only the last of it
//   look       a first answer with a few of each, soon; `DEEPER` later, if the words are still the same, more.
//              An answer the server cut off (`GAVE_UP`) is asked for again
//   Lookup     the words, the answers so far, whether a request is on its way, why one failed
//   found      own and theirs for the words as they are now. Until the answer is here: what the last one had
//              that still fits
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Result, bail};
use fjord_music_assistant::items::{Item, Source};
use tracing::debug;

use super::rows::Card;
use super::shelves::{self, Hits, KINDS};
use super::{Account, Ctx, ask, grid};
use crate::config::BoundedCache;
use crate::matching::{self, Query, Typos};
use crate::short_error;

/// Typing pauses this long before the services are asked.
const SETTLES: Duration = Duration::from_millis(400);
/// The words stay for this long: more of the same.
const DEEPER: Duration = Duration::from_secs(3);
/// One letter finds everything and nothing.
const LEAST: usize = 2;
/// Of each kind. Spotify gives ten for one request.
const FEW: u32 = 10;
const MORE: u32 = 30;
/// The server waits 8 s for a service, then answers without it and doesn't say so. The service's answer
/// is kept when it comes, so the same question again is quick.
const GAVE_UP: Duration = Duration::from_millis(7500);
const TRIES: usize = 3;

type Cards = [Vec<Card>; 5];

#[derive(Clone)]
struct Answer {
    cards: Arc<Cards>,
    /// As many as there are to show.
    whole: bool,
}

pub(super) struct Lookup {
    /// "" = nothing to ask for.
    wanted: String,
    since: Instant,
    running: bool,
    /// What's being asked for.
    asking: String,
    answers: BoundedCache<Answer>,
    last: Option<Arc<Cards>>,
    failed: Option<(String, String)>,
}

impl Default for Lookup {
    fn default() -> Self {
        Lookup {
            wanted: String::new(),
            since: Instant::now(),
            running: false,
            asking: String::new(),
            answers: BoundedCache::new(40),
            last: None,
            failed: None,
        }
    }
}

impl Lookup {
    /// How long until the wanted words are to be asked for, and how many; None = there's nothing to do.
    fn next(&self) -> Option<(Duration, u32)> {
        let failed = self.failed.as_ref().is_some_and(|(w, _)| *w == self.wanted);
        if self.wanted.is_empty() || failed {
            return None;
        }
        let (pause, many) = match self.answers.get(&self.wanted) {
            Some(answer) if answer.whole => return None,
            Some(_) => (DEEPER, MORE),
            None => (SETTLES, FEW),
        };
        Some((pause.saturating_sub(self.since.elapsed()), many))
    }

    fn answered(&mut self, words: String, cards: Cards, many: u32) {
        let cards = Arc::new(cards);
        self.last = Some(Arc::clone(&cards));
        let whole = many >= MORE || cards.iter().all(|l| l.len() < many as usize);
        self.answers.insert(words, Answer { cards, whole });
    }
}

/// The words as they're asked for.
fn key(words: &str) -> String {
    let words: Vec<&str> = words.split_whitespace().collect();
    words.join(" ").to_lowercase()
}

/// The ones worth asking: own files are in the library, all of them.
fn services(sources: &[Source]) -> Vec<String> {
    let streaming = sources.iter().filter(|s| s.streaming && s.available);
    streaming.map(|s| s.domain.clone()).collect()
}

fn worth_asking(account: &Account, key: &str) -> bool {
    key.chars().count() >= LEAST && !services(&account.sources.lock().unwrap()).is_empty()
}

// ── want ──────────────────────────────────────────────────────────────────────
/// UI thread. "" = the search is over.
pub(super) fn want(ctx: &Ctx, account: &Arc<Account>, words: &str) {
    let key = key(words);
    let key = if worth_asking(account, &key) {
        key
    } else {
        String::new()
    };
    {
        let mut lookup = account.lookup.lock().unwrap();
        lookup.failed = None;
        if lookup.wanted != key {
            lookup.wanted = key;
            lookup.since = Instant::now();
        }
        if lookup.running || lookup.next().is_none() {
            return;
        }
        lookup.running = true;
    }
    go(ctx, account);
}

fn go(ctx: &Ctx, account: &Arc<Account>) {
    let (ctx2, account2) = (ctx.clone(), Arc::clone(account));
    ask(
        ctx,
        |account| async move {
            let Some((words, many)) = settled(&account).await else {
                return Ok(None);
            };
            let cards = look(&account, &words, many).await?;
            Ok(Some((words, cards, many)))
        },
        move |w, answer| {
            let on = {
                let mut lookup = account2.lookup.lock().unwrap();
                match answer {
                    Ok(Some((words, cards, many))) => lookup.answered(words, cards, many),
                    Ok(None) => {}
                    Err(e) => {
                        let words = std::mem::take(&mut lookup.asking);
                        // More of what's there already is nothing anybody waits for.
                        if let Some(answer) = lookup.answers.get(&words) {
                            let whole = Answer {
                                whole: true,
                                ..answer
                            };
                            lookup.answers.insert(words, whole);
                        } else {
                            lookup.failed = Some((words, short_error(&e)));
                        }
                    }
                }
                lookup.running = lookup.next().is_some();
                lookup.running
            };
            if on {
                go(&ctx2, &account2);
            }
            grid::found(&ctx2, w);
            crate::search::changed(&ctx2, w);
        },
    );
}

/// Waits until the words stay as they are: them, and how many are wanted. None = there's nothing to ask
/// any more.
async fn settled(account: &Account) -> Option<(String, u32)> {
    loop {
        let wait = {
            let mut lookup = account.lookup.lock().unwrap();
            let (wait, many) = lookup.next()?;
            if wait.is_zero() {
                lookup.asking = lookup.wanted.clone();
                return Some((lookup.wanted.clone(), many));
            }
            wait
        };
        // Not longer than typing pauses: other words want their answer sooner than more of these.
        tokio::time::sleep(wait.min(SETTLES)).await;
    }
}

async fn look(account: &Account, words: &str, many: u32) -> Result<Cards> {
    for _ in 0..TRIES {
        // On its own line: the lock is held to the end of a statement, and `origins` takes it too.
        let sources = account.sources.lock().unwrap().clone();
        let origins = account.origins();
        let begun = Instant::now();
        let found = account
            .client
            .search(words, &KINDS, many, &services(&sources))
            .await?;
        let mut found = found.without_own_files(&sources);
        let took = begun.elapsed();
        let mut names = Vec::new();
        let cards = KINDS.map(|kind| {
            let mut items = found.take(kind);
            // A server before `providers` answers with the library's too.
            items.retain(|i: &Item| !i.in_library());
            names.push(items.len().to_string());
            account.remember(&items);
            items.iter().map(|i| Card::new(i, &origins)).collect()
        });
        debug!(
            "music assistant search: {} (of up to {many}) in {:.1} s",
            names.join(" + "),
            took.as_secs_f32()
        );
        let cards: Cards = cards;
        if took < GAVE_UP || cards.iter().any(|l| !l.is_empty()) {
            return Ok(cards);
        }
        if account.lookup.lock().unwrap().wanted != words {
            break;
        }
    }
    bail!("they took too long to answer")
}

// ── found ─────────────────────────────────────────────────────────────────────
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum State {
    /// There's nothing more to come.
    Done,
    /// The person's own lists aren't here yet.
    Loading,
    Asking,
    Failed(String),
}

impl State {
    /// What the search says of it.
    pub(crate) fn note(&self) -> String {
        match self {
            State::Done => String::new(),
            State::Loading => "Loading your music…".into(),
            State::Asking => "Searching your music services…".into(),
            State::Failed(why) => format!("Couldn't search your music services — {why}"),
        }
    }
}

/// By KINDS.
pub(crate) struct Found {
    pub(super) own: [Hits; 5],
    pub(super) theirs: Cards,
    pub(crate) state: State,
    /// Something is just what was typed.
    pub(crate) fits: bool,
}

pub(crate) fn found(account: &Account, words: &str, typos: Typos) -> Found {
    let query = Query::new(words);
    let (theirs, state) = theirs(account, &key(words), &query);
    let own = if query.is_empty() {
        Default::default()
    } else {
        shelves::find(account, &query, typos)
    };
    let fits_there = || {
        let mut all = theirs.iter();
        all.any(|cards| !matching::ranks(&query, cards, Typos::None).is_empty())
    };
    let fits = (typos == Typos::None && own.iter().any(|h| h.len() > 0)) || fits_there();
    Found {
        own,
        theirs,
        state,
        fits,
    }
}

fn theirs(account: &Account, key: &str, query: &Query) -> (Cards, State) {
    let known = account.shelves.lock().unwrap();
    let loading = known.shelves.iter().any(|s| s.awaited());
    let mut state = if loading { State::Loading } else { State::Done };
    if !worth_asking(account, key) {
        return (Default::default(), state);
    }
    let lookup = account.lookup.lock().unwrap();
    let (cards, exact) = match (lookup.answers.get(key), &lookup.last) {
        (Some(answer), _) => (answer.cards, true),
        (None, Some(last)) => (Arc::clone(last), false),
        (None, None) => (Default::default(), false),
    };
    if !exact && state == State::Done {
        state = match &lookup.failed {
            Some((words, why)) if words == key => State::Failed(why.clone()),
            _ => State::Asking,
        };
    }
    let cards = std::array::from_fn(|shelf| {
        let all = &cards[shelf];
        let new = |c: &&Card| !known.knows(shelf, c);
        if exact {
            return all.iter().filter(new).cloned().collect();
        }
        let still = matching::ranks(query, all, Typos::None);
        let mut still: Vec<usize> = still.into_iter().map(|(_, i)| i).collect();
        still.sort_unstable();
        let still = still.into_iter().map(|i| &all[i]);
        still.filter(new).cloned().collect()
    });
    (cards, state)
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::shelves::tests::{card, fill};
    use super::*;
    use fjord_music_assistant::api::Client;
    use fjord_music_assistant::items::Kind;

    /// An account with these music sources: domain, and whether it's a streaming service. Nobody
    /// answers at its server's address.
    pub(crate) fn account(services: &[(&str, bool)]) -> Account {
        let account = Account::new(Client::new("http://127.0.0.1:9", "t").unwrap());
        let source = |(domain, streaming): &(&str, bool)| Source {
            domain: (*domain).into(),
            available: true,
            streaming: *streaming,
            songs: true,
        };
        *account.sources.lock().unwrap() = services.iter().map(source).collect();
        account
    }

    /// What a search for these words found at the services; there's no more of it.
    pub(crate) fn answered(account: &Account, words: &str, cards: Vec<(Kind, Card)>) {
        let mut answer = Cards::default();
        for (kind, card) in cards {
            answer[shelves::at(kind)].push(card);
        }
        let mut lookup = account.lookup.lock().unwrap();
        lookup.answered(key(words), answer, MORE);
    }

    /// A card of a service's: title, its id there.
    pub(crate) fn theirs(kind: Kind, title: &str, id: &str) -> Card {
        let item = Item {
            uri: format!("spotify--a1://{}/{id}", kind.wire()),
            provider: "spotify--a1".into(),
            kind,
            name: title.into(),
            known_as: vec![format!("spotify/{}/{id}", kind.wire())],
            ..Default::default()
        };
        Card::new(&item, &Default::default())
    }

    fn answer(songs: Vec<Card>) -> Cards {
        let mut cards = Cards::default();
        cards[shelves::at(Kind::Track)] = songs;
        cards
    }

    /// The question itself, to a server that isn't there. On a thread of its own: should it wait for
    /// itself, that's the only way to notice.
    #[test]
    fn asking_the_services_comes_to_an_end() {
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let account = account(&[("jellyfin", false), ("spotify", true)]);
            let rt = tokio::runtime::Runtime::new().unwrap();
            let _ = done.send(rt.block_on(look(&account, "paper", FEW)).is_err());
        });
        let refused = ended.recv_timeout(Duration::from_secs(10));
        assert_eq!(refused, Ok(true), "no end, or an answer from nobody");
    }

    #[test]
    fn one_question_at_a_time_and_only_the_last_words() {
        let mut l = Lookup::default();
        assert_eq!(l.next(), None, "nothing typed");
        l.wanted = "paper".into();
        let (wait, many) = l.next().unwrap();
        assert!(wait > Duration::from_millis(300) && many == FEW);
        l.since -= SETTLES;
        assert_eq!(l.next(), Some((Duration::ZERO, FEW)));
        // Ten songs could be more, asked for when the words stay.
        let songs = (0..10).map(|i| theirs(Kind::Track, "Paper", &i.to_string()));
        l.answered("paper".into(), answer(songs.collect()), FEW);
        let (wait, many) = l.next().unwrap();
        assert!(wait > SETTLES && many == MORE);
        l.answered("paper".into(), answer(Vec::new()), MORE);
        assert_eq!(l.next(), None);
        // Few enough to be all there is.
        l.wanted = "paper boat".into();
        l.answered("paper boat".into(), answer(Vec::new()), FEW);
        assert_eq!(l.next(), None);
        // Asked again only when it's typed again.
        l.wanted = "lamp".into();
        l.failed = Some(("lamp".into(), "no answer".into()));
        assert_eq!(l.next(), None);
        l.wanted = "lamps".into();
        assert!(l.next().is_some());
    }

    #[test]
    fn own_music_comes_at_once_and_only_once() {
        let account = account(&[("jellyfin", false), ("spotify", true)]);
        fill(
            &account,
            vec![card(
                Kind::Track,
                "Paper Boat",
                "The Harbors",
                "spotify/track/a",
            )],
        );
        let shown = |words: &str| {
            let found = found(&account, words, Typos::None);
            let song = shelves::at(Kind::Track);
            let theirs = found.theirs[song].iter().map(|c| c.title.clone());
            let theirs: Vec<String> = theirs.collect();
            (found.own[song].len(), theirs, found.state)
        };
        assert_eq!(shown("p"), (1, vec![], State::Done), "one letter");
        assert_eq!(shown("paper"), (1, vec![], State::Asking));
        let songs = vec![
            theirs(Kind::Track, "Paper Boat", "a"),
            theirs(Kind::Track, "Paper Moon", "b"),
            theirs(Kind::Track, "Something Else", "c"),
        ];
        let mut lookup = account.lookup.lock().unwrap();
        lookup.answered("paper".into(), answer(songs), FEW);
        drop(lookup);
        let all = vec!["Paper Moon".to_string(), "Something Else".into()];
        assert_eq!(shown(" Paper "), (1, all, State::Done), "not the own one");
        // Typed on: what still fits stays until the answer is there.
        assert_eq!(
            shown("paper mo"),
            (0, vec!["Paper Moon".into()], State::Asking)
        );
        account.lookup.lock().unwrap().failed = Some(("paper mo".into(), "no answer".into()));
        assert_eq!(shown("paper mo").2, State::Failed("no answer".into()));
        // Typos: nothing is just what was typed.
        let slip = found(&account, "papre boat", Typos::Allowed);
        assert!(slip.own[shelves::at(Kind::Track)].len() == 1 && !slip.fits);
        assert!(found(&account, "paper", Typos::None).fits);
    }

    #[test]
    fn nobody_is_asked_where_there_is_nobody() {
        let account = account(&[("jellyfin", false)]);
        assert_eq!(
            found(&account, "paper", Typos::None).state,
            State::Done,
            "own files only"
        );
    }

    /// The server gives a service up without saying so: asked again.
    #[test]
    fn the_words_are_asked_for_as_they_are_meant() {
        assert_eq!(key("  Paper   BOAT "), "paper boat");
        let source = |domain: &str, streaming, available| Source {
            domain: domain.into(),
            streaming,
            available,
            songs: true,
        };
        let all = [
            source("jellyfin", false, true),
            source("spotify", true, true),
            source("tidal", true, false),
        ];
        assert_eq!(services(&all), ["spotify"]);
    }
}
