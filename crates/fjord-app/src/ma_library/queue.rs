// ── fjord-app · ma_library/queue.rs ──────────────────────────────────────────
//   Fjord's queue on the Music Assistant server, in the queue panel and Now Playing's Up Next: what
//   plays and what's coming, with the account's rights to change it. Without an account the panel has
//   only the song that plays (music_assistant.rs).
//   Coming           the server's answer, kept in VideoState (`ma.coming`); push_queue_display draws it.
//                    `source` = where the song that plays is from (Now Playing)
//   Coming::entries  the panel's rows
//   refresh          asks for it — the player's queue changed, or a panel that shows it opens; signed out: gone
//   Change / change  play, move, remove: shown at once, then asked for; the server's answer corrects it
//   clear            everything, and the music stops
//   wire             the refresh callback, for the places without the player's state
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Context;
use fjord_music_assistant::items::{Queue, QueueItem};
use slint::Global;
use tracing::debug;

use super::origin::Origins;
use super::rows::Place;
use super::{Account, Ctx, ask, covers, item_id, lyrics, play};
use crate::playback::{self, VideoState};
use crate::{AppState, MainWindow, QueueEntry, short_error, show_toast};

/// The panel lists this many songs after the one that plays; the rest is a number below them.
const LISTED: u32 = 100;
/// One change on the server is several events.
const SETTLES: Duration = Duration::from_millis(200);

pub(crate) type Video = Arc<Mutex<VideoState>>;

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    id: String,
    title: String,
    artist: String,
    cover: Option<String>,
}

/// What plays (the first row) and what comes after it.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Coming {
    queue: String,
    rows: Vec<Row>,
    /// Songs after the listed ones.
    more: u32,
    /// The first rows the server doesn't let go of any more: what plays and what it already handed
    /// over.
    locked: usize,
    /// "Spotify": where the song that plays is from.
    source: String,
}

/// A cover's place in the panel's pictures, next to Jellyfin's item ids.
fn picture_id(cover: &str) -> String {
    item_id(cover)
}

impl Coming {
    fn new(queue: &Queue, first: u32, items: &[QueueItem], origins: &Origins) -> Coming {
        let rows = items
            .iter()
            .map(|i| {
                let (title, artist) = i.title_and_artist();
                Row {
                    id: i.id.clone(),
                    title,
                    artist,
                    cover: i.cover.clone(),
                }
            })
            .collect::<Vec<_>>();
        let locked = queue
            .locked
            .map_or(1, |last| (last + 1).saturating_sub(first));
        Coming {
            queue: queue.id.clone(),
            more: queue.len.saturating_sub(first + rows.len() as u32),
            locked: (locked as usize).max(1),
            rows,
            source: items.first().map_or(String::new(), |playing| {
                // One that has only just begun: where it could be from.
                let known = Some(origins.playing(&playing.played_from));
                known.filter(|s| !s.is_empty()).unwrap_or_else(|| {
                    let song = playing.media.as_ref();
                    song.map(|m| origins.label(m)).unwrap_or_default()
                })
            }),
        }
    }

    pub(crate) fn upcoming(&self) -> i32 {
        (self.rows.len() as i32 - 1).max(0) + self.more()
    }

    pub(crate) fn source(&self) -> &str {
        &self.source
    }

    pub(crate) fn more(&self) -> i32 {
        self.more as i32
    }

    /// The rows, with the pictures that are known already (by `picture_id`).
    pub(crate) fn entries(&self, art: &HashMap<String, slint::Image>) -> Vec<QueueEntry> {
        let last = self.rows.len().saturating_sub(1);
        let mut entries = Vec::new();
        for (i, row) in self.rows.iter().enumerate() {
            let picture = row.cover.as_deref().map(picture_id).unwrap_or_default();
            let known = art.get(&picture).cloned();
            entries.push(QueueEntry {
                id: row.id.as_str().into(),
                index: i as i32,
                title: row.title.as_str().into(),
                artist: row.artist.as_str().into(),
                is_current: i == 0,
                is_queued: false,
                can_up: i > self.locked,
                // The songs that aren't listed would swallow the last one.
                can_down: i >= self.locked && i < last,
                can_remove: i >= self.locked,
                poster_id: picture.into(),
                has_poster: known.is_some(),
                poster: known.unwrap_or_default(),
            });
        }
        entries
    }

    /// The change as it will look; None when the server wouldn't do it.
    fn apply(&mut self, at: usize, change: Change) -> Option<()> {
        let free = self.locked..self.rows.len();
        match change {
            Change::Play => return (at < self.rows.len()).then_some(()),
            _ if !free.contains(&at) => return None,
            Change::Remove => {
                self.rows.remove(at);
            }
            Change::Move(by) => {
                let to = at.checked_add_signed(by as isize)?;
                if !free.contains(&to) {
                    return None;
                }
                let row = self.rows.remove(at);
                self.rows.insert(to, row);
            }
        }
        Some(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Play,
    Remove,
    /// Down (up when negative) by this many places.
    Move(i32),
}

// ── refresh ───────────────────────────────────────────────────────────────────
pub(super) fn wire(window: &MainWindow, ctx: &Ctx, video: &Video) {
    let (ctx, video) = (ctx.clone(), Arc::clone(video));
    AppState::get(window).on_refresh_server_queue(move || refresh(&ctx, &video));
}

/// A player's queue changed on the server (UI thread).
pub(super) fn changed(ctx: &Ctx, account: &Arc<Account>, queue: &str) {
    let ours = account.player.lock().unwrap().clone();
    if ours.is_none_or(|id| id == queue)
        && let Some(w) = ctx.window.upgrade()
    {
        AppState::get(&w).invoke_refresh_server_queue();
    }
}

/// Asks for the queue once the events for it stop coming; only the last request counts.
pub(crate) fn refresh(ctx: &Ctx, video: &Video) {
    let Some(account) = ctx.account() else {
        // Signed out: only the song that plays is known then, and no answer about it comes any more.
        let mut vs = video.lock().unwrap();
        if vs.ma.coming.take().is_some()
            && let Some(w) = ctx.window.upgrade()
        {
            let g = AppState::get(&w);
            g.set_music_bar_album_id("".into());
            g.set_lyrics_loading(false);
            crate::push_queue_display(&vs, &g);
        }
        return;
    };
    if !video.lock().unwrap().ma.active() {
        return;
    }
    let turn = account.queue_turn.fetch_add(1, Ordering::SeqCst) + 1;
    let (ctx2, video) = (ctx.clone(), Arc::clone(video));
    ask(
        ctx,
        {
            let ctx = ctx.clone();
            move |account| async move {
                tokio::time::sleep(SETTLES).await;
                if account.queue_turn.load(Ordering::SeqCst) != turn {
                    return Ok(None);
                }
                let id = play::player(&ctx, &account).await?;
                let queue = account.client.queue(&id).await?;
                // Another player's music, or nothing: this queue isn't what's heard.
                let Some(first) = queue.current.filter(|_| queue.live) else {
                    return Ok(None);
                };
                let items = account
                    .client
                    .queue_items(&id, first, LISTED + 1)
                    .await
                    .context("the queue's songs")?;
                Ok(Some((queue, first, items)))
            }
        },
        move |w, answer| {
            if account.queue_turn.load(Ordering::SeqCst) != turn {
                return;
            }
            // What the panel has stays when it can't be asked for (`ask` logs why).
            let Ok(Some((queue, first, items))) = answer else {
                return;
            };
            let playing = items.first().and_then(|i| i.media.as_ref());
            let album = playing
                .and_then(|m| m.album.as_ref())
                .map(|a| item_id(&a.uri));
            let coming = Coming::new(&queue, first, &items, &account.origins());
            debug!(
                "music assistant queue: {} coming, {} listed, {} locked",
                coming.upcoming(),
                coming.rows.len(),
                coming.locked
            );
            let g = AppState::get(w);
            let mut vs = video.lock().unwrap();
            if !vs.ma.active() || coming.rows.is_empty() {
                return;
            }
            vs.ma.coming = Some(coming);
            if let Some(playing) = items.first() {
                lyrics::follow(&ctx2, &video, &mut vs, &g, playing);
            }
            g.set_music_bar_album_id(album.unwrap_or_default().into());
            crate::push_queue_display(&vs, &g);
            drop(vs);
            fetch_pictures(&ctx2, &account, &g);
        },
    );
}

fn fetch_pictures(ctx: &Ctx, account: &Arc<Account>, g: &AppState) {
    use slint::Model;
    let (mut wanted, mut ready) = (Vec::new(), HashMap::new());
    for entry in g.get_queue_items().iter().filter(|e| !e.has_poster) {
        let id = entry.poster_id.to_string();
        let Some(cover) = super::uri(&id) else {
            continue;
        };
        match covers::known(account, cover) {
            Some(pixels) => {
                ready.insert(id, pixels);
            }
            None => wanted.push((id.clone(), cover.to_string())),
        }
    }
    show_pictures(g, &ready);
    covers::fill(ctx, account, wanted, Place::Rows);
}

/// Pictures that arrived, onto the panel's rows.
pub(super) fn show_pictures(g: &AppState, arrived: &HashMap<String, covers::Pixels>) {
    use slint::Model;
    let rows = g.get_queue_items();
    for (i, mut entry) in rows.iter().enumerate() {
        if let Some(pixels) = arrived.get(entry.poster_id.as_str()) {
            entry.has_poster = true;
            entry.poster = slint::Image::from_rgba8(pixels.clone());
            rows.set_row_data(i, entry);
        }
    }
}

// ── change ────────────────────────────────────────────────────────────────────
/// A row's Enter, ▲ ▼ or ✕. False when the row can't (the panel offers it only where it can).
pub(crate) fn change(ctx: &Ctx, video: &Video, at: i32, change: Change) -> bool {
    let (Some(w), Some(account), Ok(at)) =
        (ctx.window.upgrade(), ctx.account(), usize::try_from(at))
    else {
        return false;
    };
    let (queue, row) = {
        let mut vs = video.lock().unwrap();
        let Some(coming) = vs.ma.coming.as_mut() else {
            return false;
        };
        let Some(row) = coming.rows.get(at).map(|r| r.id.clone()) else {
            return false;
        };
        if coming.apply(at, change).is_none() {
            return false;
        }
        let queue = coming.queue.clone();
        crate::push_queue_display(&vs, &AppState::get(&w));
        (queue, row)
    };
    // An answer from before this change would undo it on the screen.
    account.queue_turn.fetch_add(1, Ordering::SeqCst);
    let (ctx2, video) = (ctx.clone(), Arc::clone(video));
    ask(
        ctx,
        move |account| async move {
            let client = &account.client;
            match change {
                Change::Play => client.play_queue_item(&queue, &row).await,
                Change::Remove => client.remove_queue_item(&queue, &row).await,
                Change::Move(by) => client.move_queue_item(&queue, &row, by).await,
            }
        },
        move |_, done| {
            if let Err(e) = done {
                let what = match change {
                    Change::Play => "play the song",
                    Change::Remove => "remove the song",
                    Change::Move(_) => "move the song",
                };
                let text = format!("Couldn't {what} — {}", short_error(&e));
                show_toast(ctx2.window.clone(), text);
            }
            refresh(&ctx2, &video);
        },
    );
    true
}

/// Empties the queue; what plays stops with it.
pub(crate) fn clear(ctx: &Ctx, video: &Video) {
    let queue = video
        .lock()
        .unwrap()
        .ma
        .coming
        .as_ref()
        .map(|c| c.queue.clone());
    let (Some(_), Some(queue)) = (ctx.account(), queue) else {
        let text = "Sign in to Music Assistant to change its queue (Settings → Integrations)";
        show_toast(ctx.window.clone(), text.into());
        return;
    };
    let (ctx2, video) = (ctx.clone(), Arc::clone(video));
    ask(
        ctx,
        move |account| async move { account.client.clear_queue(&queue).await },
        move |_, done| match done {
            // Not left to the server's stop: in a pause that keeps the song (`music_assistant::hold`).
            Ok(()) => {
                if video.lock().unwrap().ma.active() {
                    playback::do_stop_playback(&video, &ctx2.window, &ctx2.rt, &ctx2.state);
                }
            }
            Err(e) => {
                let text = format!("Couldn't clear the queue — {}", short_error(&e));
                show_toast(ctx2.window, text);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use fjord_music_assistant::items::{Item, Source};

    fn coming(rows: usize, locked: usize) -> Coming {
        Coming {
            queue: "q".into(),
            rows: (0..rows)
                .map(|i| Row {
                    id: format!("i{i}"),
                    title: format!("Song {i}"),
                    cover: Some(format!("c{i}")),
                    ..Default::default()
                })
                .collect(),
            locked,
            ..Default::default()
        }
    }

    fn ids(c: &Coming) -> Vec<&str> {
        c.rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn what_the_server_lets_go_of_can_be_changed() {
        // The first plays, the second is handed over.
        let mut c = coming(5, 2);
        let can = |c: &Coming| -> Vec<(bool, bool, bool)> {
            let rows = c.entries(&HashMap::new());
            rows.iter()
                .map(|e| (e.can_up, e.can_down, e.can_remove))
                .collect()
        };
        assert_eq!(
            can(&c),
            [
                (false, false, false),
                (false, false, false),
                (false, true, true),
                (true, true, true),
                (true, false, true),
            ]
        );
        assert_eq!(c.apply(1, Change::Remove), None);
        assert_eq!(c.apply(2, Change::Move(-1)), None);
        assert_eq!(c.apply(4, Change::Move(1)), None);
        c.apply(4, Change::Move(-1)).unwrap();
        assert_eq!(ids(&c), ["i0", "i1", "i2", "i4", "i3"]);
        c.apply(2, Change::Move(2)).unwrap();
        assert_eq!(ids(&c), ["i0", "i1", "i4", "i3", "i2"]);
        c.apply(3, Change::Remove).unwrap();
        assert_eq!(ids(&c), ["i0", "i1", "i4", "i2"]);
        // Playing changes nothing until the server does it.
        c.apply(1, Change::Play).unwrap();
        assert_eq!(c.apply(4, Change::Play), None);
        assert_eq!(ids(&c).len(), 4);
    }

    #[test]
    fn the_answer_starts_with_what_plays() {
        let queue = Queue {
            id: "q".into(),
            len: 300,
            current: Some(10),
            locked: Some(11),
            live: true,
            ..Default::default()
        };
        let source = |domain: &str, streaming| Source {
            domain: domain.into(),
            streaming,
            songs: true,
            ..Default::default()
        };
        let origins = Origins::new(&[source("jellyfin", false), source("spotify", true)]);
        let mut items: Vec<_> = (0..=LISTED)
            .map(|i| QueueItem {
                id: format!("i{i}"),
                name: format!("An Artist - Song {i}"),
                ..Default::default()
            })
            .collect();
        let c = Coming::new(&queue, 10, &items, &origins);
        assert_eq!((c.locked, c.more(), c.upcoming()), (2, 189, 289));
        assert_eq!(c.rows[0].title, "Song 0");
        assert_eq!((c.rows[0].artist.as_str(), c.source()), ("An Artist", ""));
        // Where it's from: by its services, better by the one it's played from.
        items[0].media = Some(Item {
            provider: "library".into(),
            services: vec!["jellyfin".into(), "spotify".into()],
            ..Default::default()
        });
        let source = |items: &[QueueItem]| Coming::new(&queue, 10, items, &origins).source;
        assert_eq!(source(&items), "Local, Spotify");
        items[0].played_from = "spotify".into();
        assert_eq!(source(&items), "Spotify");
        // What plays is never changed, whatever the server says.
        let ended = Queue {
            locked: None,
            ..queue
        };
        assert_eq!(Coming::new(&ended, 10, &items, &origins).locked, 1);
    }
}
