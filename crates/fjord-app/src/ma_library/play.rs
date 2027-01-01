// ── fjord-app · ma_library/play.rs ───────────────────────────────────────────
//   Plays Music Assistant's things on this Fjord: the server is asked to, and sends the sound to Fjord as
//   its player (music_assistant.rs).
//   When             now / next / at the end
//   press            a card's Enter / click: a song or a station plays, anything else opens its page
//   library_press    the same in the library's grid; in its list of songs, the ones below it follow
//   item             a card or a menu row: a song plays now and what was coming stays; an album, playlist,
//                    artist or station replaces the queue
//   similar          songs like a song, album, artist or playlist, without an end
//   list             Play All, Shuffle
//   list_from / songs_from  a row of the open page: an album or playlist / an artist's songs from there on
//   with_songs       an artist without songs of their own there: their albums
//   player           Fjord's own player on the server (kept until the players change)
//   start            the request: the same one again while it's on its way is one press too many
//   announce / answered  "Starting the playlist…" (AppState.music-starting), from the press until the music
//                    is there: the server looks up every song first
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail, ensure};
use fjord_music_assistant::api::{Client, Enqueue, split_uri};
use fjord_music_assistant::items::Kind;
use slint::{Global, Model, ModelRc};
use tracing::{debug, warn};

use super::{Account, Ctx, ask, pages, uri};
use crate::{AppState, CardItem, MainWindow, TrackItem, short_error, show_toast};

/// Songs of the library's list that come along with the one pressed: hours of music, and the server
/// looks each of them up.
const FOLLOWING: usize = 100;

/// How long after the server's answer its music may take.
const MUSIC_COMES: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Now,
    Next,
    Last,
}

fn is_song(address: &str) -> bool {
    matches!(split_uri(address), Some((_, Kind::Track, _)))
}

/// An album, artist or playlist: songs in an order.
fn is_list(address: &str) -> bool {
    matches!(
        split_uri(address),
        Some((_, Kind::Album | Kind::Artist | Kind::Playlist, _))
    )
}

/// A card's Enter / click: a song or a station plays, anything else opens its page.
pub(crate) fn press(ctx: &Ctx, address: &str) {
    match split_uri(address) {
        Some((_, Kind::Track | Kind::Radio, _)) => item(ctx, address, When::Now),
        _ => pages::open(ctx, address),
    }
}

/// Song `at` of `list` and the ones below it.
fn from_there(list: &ModelRc<CardItem>, at: usize) -> Vec<String> {
    let below = list.iter().skip(at).take(FOLLOWING);
    below
        .filter_map(|c| uri(&c.id).map(str::to_string))
        .collect()
}

/// Card `at` of the library's grid. In the whole list of songs it's where to start; of what a search
/// found, it's the one that was looked for.
pub(crate) fn library_press(ctx: &Ctx, g: &AppState, at: usize, address: &str) {
    if g.get_library_list() && g.get_library_query().is_empty() {
        let songs = from_there(&g.get_library_display(), at);
        start(ctx, songs, Enqueue::Replace, None, None);
    } else {
        press(ctx, address);
    }
}

pub(crate) fn item(ctx: &Ctx, address: &str, when: When) {
    if when == When::Now && is_list(address) {
        return list(ctx, address, None, Some(false));
    }
    let how = match when {
        When::Now if is_song(address) => Enqueue::Play,
        When::Now => Enqueue::Replace,
        When::Next => Enqueue::Next,
        When::Last => Enqueue::Add,
    };
    start(ctx, vec![address.into()], how, None, None);
}

pub(crate) fn similar(ctx: &Ctx, address: &str) {
    let Some(asked) = ctx.account() else {
        return;
    };
    let ctx2 = ctx.clone();
    let address = address.to_string();
    // The server asks its services first: some seconds until the first song.
    let at = announce(ctx, &asked, "Looking for similar songs…");
    ask(
        ctx,
        |account| async move {
            let queue = player(&ctx2, &account).await?;
            account.client.play_similar(&queue, &address).await
        },
        {
            let ctx = ctx.clone();
            move |w, played| {
                answered(&ctx, w, &asked, at, played.is_ok());
                if let Err(e) = played {
                    warn!("music assistant similar songs: {e:#}");
                    let text = format!("Couldn't play similar songs — {}", short_error(&e));
                    show_toast(ctx.window.clone(), text);
                }
            }
        },
    );
}

/// The whole list, from `song` on when that's given. `shuffled`: starting with any of its songs, or in
/// its order; None = as the queue's Shuffle is.
pub(crate) fn list(ctx: &Ctx, address: &str, song: Option<&str>, shuffled: Option<bool>) {
    let song = song.map(str::to_string);
    start(ctx, vec![address.into()], Enqueue::Replace, song, shuffled);
}

/// What to ask for so that row `at` of a page's songs starts, and the ones below it follow.
#[derive(Debug, PartialEq)]
enum From {
    /// The whole list, at this song.
    Song(String),
    Songs(Vec<String>),
}

/// The server looks for the song by its address and takes the first: where the song is in the list
/// again further down, that row's are asked for one by one.
fn from_row(rows: &ModelRc<TrackItem>, at: i32) -> Option<From> {
    let songs: Vec<String> = rows
        .iter()
        .map(|t| uri(&t.id).unwrap_or_default().to_string())
        .collect();
    let at = usize::try_from(at).ok()?;
    let song = songs.get(at)?;
    Some(if songs[..at].contains(song) {
        From::Songs(songs[at..].to_vec())
    } else {
        From::Song(song.clone())
    })
}

/// The album or playlist whose songs are `rows`, from row `at` on.
pub(crate) fn list_from(ctx: &Ctx, address: &str, rows: &ModelRc<TrackItem>, at: i32) {
    match from_row(rows, at) {
        Some(From::Song(song)) => list(ctx, address, Some(&song), None),
        Some(From::Songs(songs)) => start(ctx, songs, Enqueue::Replace, None, None),
        None => {}
    }
}

/// An artist's songs (they're no list on the server), from row `at` on.
pub(crate) fn songs_from(ctx: &Ctx, rows: &ModelRc<TrackItem>, at: i32) {
    let below = rows.iter().skip(at.max(0) as usize);
    let songs = below.filter_map(|t| uri(&t.id).map(str::to_string));
    start(ctx, songs.collect(), Enqueue::Replace, None, None);
}

pub(super) async fn player(ctx: &Ctx, account: &Account) -> Result<String> {
    if let Some(id) = account.player.lock().unwrap().clone() {
        return Ok(id);
    }
    let me = crate::music_assistant::identity(&ctx.state.lock().unwrap().config.device);
    let Some(me) = me else {
        bail!("Fjord isn't set up as a player (Settings → Integrations)");
    };
    let player = account
        .client
        .my_player(me)
        .await?
        .context("Music Assistant doesn't list this Fjord as a player")?;
    ensure!(
        player.available,
        "Fjord isn't connected to Music Assistant right now"
    );
    *account.player.lock().unwrap() = Some(player.id.clone());
    Ok(player.id)
}

/// An artist who is only named on albums has no songs of their own on the server: it's those albums then
/// (shelves::with_album_artists).
async fn with_songs(client: &Client, addresses: Vec<String>) -> Vec<String> {
    let [one] = &addresses[..] else {
        return addresses;
    };
    let artist = matches!(split_uri(one), Some(("library", Kind::Artist, _)));
    if !artist || !client.tracks(one).await.is_ok_and(|songs| songs.is_empty()) {
        return addresses;
    }
    let mut albums = client.artist_albums(one).await.unwrap_or_default();
    if albums.is_empty() {
        return addresses;
    }
    albums.sort_by_key(|a| std::cmp::Reverse(a.year.unwrap_or(0)));
    albums.into_iter().map(|a| a.uri).collect()
}

/// What the person reads meanwhile.
fn starting(addresses: &[String]) -> &'static str {
    match addresses.first().and_then(|a| split_uri(a)) {
        Some((_, Kind::Album, _)) => "Starting the album…",
        Some((_, Kind::Artist, _)) => "Starting the artist's songs…",
        Some((_, Kind::Playlist, _)) => "Starting the playlist…",
        Some((_, Kind::Radio, _)) => "Starting the radio…",
        _ => "Starting the song…",
    }
}

/// Music is asked for now: what the server sends from here on isn't from before a stop any more
/// (music_assistant::load). `text` is on the screen until the music is there; for a show of 240 songs
/// that's 15 to 20 seconds.
fn announce(ctx: &Ctx, account: &Account, text: &str) -> Instant {
    let at = Instant::now();
    *account.asked_to_play.lock().unwrap() = Some(at);
    if let Some(w) = ctx.window.upgrade() {
        AppState::get(&w).set_music_starting(text.into());
    }
    at
}

/// The server's answer to what was asked for at `at`. Its first song is sent just before that; if it
/// isn't here yet, music_assistant::load takes the text away.
fn answered(ctx: &Ctx, w: &MainWindow, account: &Arc<Account>, at: Instant, played: bool) {
    let is_last = move |account: &Account| account.asked_to_play() == Some(at);
    if !is_last(account) {
        return;
    }
    let g = AppState::get(w);
    debug!(
        "music assistant: answered after {:.1} s: {played}",
        at.elapsed().as_secs_f32()
    );
    if !played || g.get_is_audio_playing() {
        g.set_music_starting("".into());
        return;
    }
    let (window, account) = (ctx.window.clone(), Arc::clone(account));
    slint::Timer::single_shot(MUSIC_COMES, move || {
        let Some(w) = window.upgrade().filter(|_| is_last(&account)) else {
            return;
        };
        let g = AppState::get(&w);
        if !g.get_music_starting().is_empty() {
            warn!("music assistant: no music {MUSIC_COMES:?} after the answer");
            g.set_music_starting("".into());
            show_toast(window, "No music came from Music Assistant".into());
        }
    });
}

pub(super) type Request = (Vec<String>, Enqueue, Option<String>, Option<bool>);

fn start(
    ctx: &Ctx,
    addresses: Vec<String>,
    how: Enqueue,
    from: Option<String>,
    shuffled: Option<bool>,
) {
    let Some(account) = ctx.account() else {
        // Its page is still open.
        let text = "Sign in to Music Assistant to play its music (Settings → Integrations)";
        show_toast(ctx.window.clone(), text.into());
        return;
    };
    if addresses.is_empty() {
        return;
    }
    let request: Request = (addresses.clone(), how, from.clone(), shuffled);
    {
        let mut starting = account.starting.lock().unwrap();
        if starting.as_ref() == Some(&request) {
            return;
        }
        *starting = Some(request.clone());
    }
    let at = matches!(how, Enqueue::Play | Enqueue::Replace)
        .then(|| announce(ctx, &account, starting(&addresses)));
    let (ctx2, asked) = (ctx.clone(), Arc::clone(&account));
    ask(
        ctx,
        |account| async move {
            let queue = player(&ctx2, &account).await?;
            let addresses = with_songs(&account.client, addresses).await;
            let from = from.as_deref();
            let client = &account.client;
            client.play(&queue, &addresses, how, from, shuffled).await
        },
        {
            let ctx = ctx.clone();
            move |w, played| {
                let mut starting = asked.starting.lock().unwrap();
                if starting.as_ref() == Some(&request) {
                    *starting = None;
                }
                drop(starting);
                if let Some(at) = at {
                    answered(&ctx, w, &asked, at, played.is_ok());
                }
                match (played, how) {
                    (Err(e), _) => {
                        warn!("music assistant play: {e:#}");
                        // It may be another one by now.
                        *asked.player.lock().unwrap() = None;
                        let what = match how {
                            Enqueue::Next | Enqueue::Add => "add to the queue",
                            _ => "play",
                        };
                        let text = format!("Couldn't {what} — {}", short_error(&e));
                        show_toast(ctx.window.clone(), text);
                    }
                    // Unlike a song that starts, nothing on the screen says this worked.
                    (Ok(()), Enqueue::Next) => show_toast(ctx.window.clone(), "Plays next".into()),
                    (Ok(()), Enqueue::Add) => {
                        show_toast(ctx.window.clone(), "Added to the queue".into())
                    }
                    (Ok(()), _) => {}
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use slint::ComponentHandle;

    use super::*;

    #[test]
    fn something_says_that_music_is_on_its_way() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = Client::new("http://127.0.0.1:9", "t").unwrap();
        let account = Arc::new(Account::new(client));
        let state = Arc::new(std::sync::Mutex::new(crate::config::FjordState::new()));
        state.lock().unwrap().ma_account = Some(Arc::clone(&account));
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        let text = || g.get_music_starting().to_string();

        list(&ctx, "library://playlist/1", None, Some(true));
        assert_eq!(text(), "Starting the playlist…");
        let first = account.asked_to_play().unwrap();
        // What's put into the queue doesn't play now.
        g.set_music_starting("".into());
        item(&ctx, "library://album/1", When::Last);
        assert_eq!(text(), "");

        // Another one since: the first one's answer isn't the last word.
        item(&ctx, "library://radio/1", When::Now);
        assert_eq!(text(), "Starting the radio…");
        let second = account.asked_to_play().unwrap();
        answered(&ctx, &w, &account, first, true);
        answered(&ctx, &w, &account, first, false);
        assert_eq!(text(), "Starting the radio…");

        // Answered, but nothing plays yet: it stays, though not for ever.
        answered(&ctx, &w, &account, second, true);
        assert_eq!(text(), "Starting the radio…");
        i_slint_backend_testing::mock_elapsed_time(MUSIC_COMES + Duration::from_secs(1));
        assert_eq!(text(), "");

        similar(&ctx, "library://track/1");
        assert_eq!(text(), "Looking for similar songs…");
        let third = account.asked_to_play().unwrap();
        g.set_is_audio_playing(true);
        answered(&ctx, &w, &account, third, true);
        assert_eq!(text(), "");

        // The person signs out, or another profile comes.
        item(&ctx, "library://track/1", When::Now);
        assert_eq!(text(), "Starting the song…");
        super::super::reset(&g);
        assert_eq!(text(), "");
    }

    #[test]
    fn a_song_of_the_list_brings_the_ones_below_it() {
        let card = |n: usize| CardItem {
            id: format!("ma:library://track/{n}").into(),
            ..Default::default()
        };
        let list =
            |n: usize| -> ModelRc<CardItem> { (0..n).map(card).collect::<Vec<_>>()[..].into() };
        assert_eq!(
            from_there(&list(3), 1),
            ["library://track/1", "library://track/2"]
        );
        assert_eq!(from_there(&list(500), 7).len(), FOLLOWING);
        assert!(from_there(&list(3), 3).is_empty());
    }

    /// A playlist with a song twice: the second one brings what's below it, not below the first.
    #[test]
    fn a_song_thats_there_twice_starts_where_it_was_pressed() {
        let rows: Vec<TrackItem> = [1, 2, 1, 3]
            .iter()
            .map(|n| TrackItem {
                id: format!("ma:library://track/{n}").into(),
                ..Default::default()
            })
            .collect();
        let rows: ModelRc<TrackItem> = rows[..].into();
        let song = |n: usize| format!("library://track/{n}");
        assert_eq!(from_row(&rows, 0), Some(From::Song(song(1))));
        assert_eq!(from_row(&rows, 1), Some(From::Song(song(2))));
        assert_eq!(
            from_row(&rows, 2),
            Some(From::Songs(vec![song(1), song(3)]))
        );
        assert_eq!(from_row(&rows, 4), None);
        assert_eq!(from_row(&rows, -1), None);
    }
}
