// ── fjord-app · ma_library/play.rs ───────────────────────────────────────────
//   Plays Music Assistant's things on this Fjord: the server is asked to, and sends the sound to Fjord as
//   its player (music_assistant.rs).
//   When             now / next / at the end
//   item             a card or a menu row: a song plays now and what was coming stays; an album, playlist or
//                    artist replaces the queue
//   list / artist_songs   Play All, or a song in the list: the list from there on
//   player           Fjord's own player on the server (kept until the players change)
//   start            the request: the same one again while it's on its way is one press too many
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;

use anyhow::{Context, Result, bail, ensure};
use fjord_music_assistant::api::{Enqueue, split_uri};
use fjord_music_assistant::items::Kind;
use slint::Global;
use tracing::warn;

use super::{Account, Ctx, ask, pages};
use crate::{AppState, short_error, show_toast};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum When {
    Now,
    Next,
    Last,
}

fn is_song(address: &str) -> bool {
    matches!(split_uri(address), Some((_, Kind::Track, _)))
}

/// A card's Enter / click: a song plays, anything else opens its page.
pub(crate) fn press(ctx: &Ctx, address: &str) {
    if is_song(address) {
        item(ctx, address, When::Now);
    } else {
        pages::open(ctx, address);
    }
}

pub(crate) fn item(ctx: &Ctx, address: &str, when: When) {
    let how = match when {
        When::Now if is_song(address) => Enqueue::Play,
        When::Now => Enqueue::Replace,
        When::Next => Enqueue::Next,
        When::Last => Enqueue::Add,
    };
    start(ctx, vec![address.into()], how, None);
}

/// The whole list, from `song` on when that's given.
pub(crate) fn list(ctx: &Ctx, address: &str, song: Option<&str>) {
    let song = song.map(str::to_string);
    start(ctx, vec![address.into()], Enqueue::Replace, song);
}

/// The artist page's songs, from `song` on.
pub(crate) fn artist_songs(ctx: &Ctx, song: &str) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let songs = pages::artist_songs(&w);
    let from = songs.iter().position(|s| s == song).unwrap_or(0);
    start(ctx, songs[from..].to_vec(), Enqueue::Replace, None);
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

pub(super) type Request = (Vec<String>, Enqueue, Option<String>);

fn start(ctx: &Ctx, addresses: Vec<String>, how: Enqueue, from: Option<String>) {
    let Some(account) = ctx.account() else {
        // Its page is still open.
        let text = "Sign in to Music Assistant to play its music (Settings → Integrations)";
        show_toast(ctx.window.clone(), text.into());
        return;
    };
    if addresses.is_empty() {
        return;
    }
    let request: Request = (addresses.clone(), how, from.clone());
    {
        let mut starting = account.starting.lock().unwrap();
        if starting.as_ref() == Some(&request) {
            return;
        }
        *starting = Some(request.clone());
    }
    let (ctx2, asked) = (ctx.clone(), Arc::clone(&account));
    ask(
        ctx,
        |account| async move {
            let queue = player(&ctx2, &account).await?;
            let from = from.as_deref();
            let client = &account.client;
            client.play(&queue, &addresses, how, from, None).await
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
