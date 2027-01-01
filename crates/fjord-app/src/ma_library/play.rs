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
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result, bail, ensure};
use fjord_music_assistant::api::{Client, Enqueue, split_uri};
use fjord_music_assistant::items::Kind;
use slint::{Global, Model, ModelRc};
use tracing::warn;

use super::{Account, Ctx, ask, pages, uri};
use crate::{AppState, CardItem, TrackItem, short_error, show_toast};

/// Songs of the library's list that come along with the one pressed: hours of music, and the server
/// looks each of them up.
const FOLLOWING: usize = 100;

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
    let ctx2 = ctx.clone();
    let address = address.to_string();
    if let Some(account) = ctx.account() {
        now(&account);
    }
    ask(
        ctx,
        |account| async move {
            let queue = player(&ctx2, &account).await?;
            account.client.play_similar(&queue, &address).await
        },
        {
            let window = ctx.window.clone();
            // The server asks its services first: some seconds until the first song.
            show_toast(window.clone(), "Looking for similar songs…".into());
            move |_, played| {
                if let Err(e) = played {
                    warn!("music assistant similar songs: {e:#}");
                    let text = format!("Couldn't play similar songs — {}", short_error(&e));
                    show_toast(window, text);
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

/// Music is asked for now: what the server sends from here on isn't from before a stop any more
/// (music_assistant::load).
fn now(account: &Account) {
    *account.asked_to_play.lock().unwrap() = Some(Instant::now());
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
    if matches!(how, Enqueue::Play | Enqueue::Replace) {
        now(&account);
    }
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
                    (Ok(()), _) => tracing::debug!(
                        "music assistant: playing, bar shown: {}",
                        AppState::get(w).get_is_audio_playing()
                    ),
                }
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
