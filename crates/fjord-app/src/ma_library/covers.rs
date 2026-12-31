// ── fjord-app · ma_library/covers.rs ─────────────────────────────────────────
//   The pictures of Music Assistant's things: through the server's image proxy, kept on disk
//   (~/.cache/fjord/music_covers) by the proxy's id, for every profile.
//   Pixels / Covers   a decoded picture; the decoded ones an account keeps (the same cover is on many cards)
//   bytes             one picture: disk, else the server; only what is an image is kept
//   get               decoded for a card or a page
//   fill              the pictures of a list of cards (or the queue's rows): a few at a time, in the list's
//                     order and in batches; the grid's hundreds are smaller, and not kept twice
//   fill_soon         the same for a search, whose cards change with every letter: only the last ones'
//   tidy              files nobody fetched for KEPT_DAYS go (when an account starts)
// ─────────────────────────────────────────────────────────────────────────────
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use slint::{Global, Rgba8Pixel, SharedPixelBuffer};
use tracing::debug;

use super::rows::Place;
use super::{Account, Ctx, is_current};
use crate::config::BoundedCache;
use crate::{AppState, poster};

pub(crate) type Pixels = SharedPixelBuffer<Rgba8Pixel>;

/// One of the sizes the server makes.
const SIZE: u32 = 512;
/// A card or a page's cover is at most this wide on a 4K screen.
const SHOWN: u32 = 420;
/// In the library's grid, with hundreds of them.
const SHOWN_IN_GRID: u32 = 320;
const AT_ONCE: usize = 6;
const BATCH: Duration = Duration::from_millis(150);
const KEPT_DAYS: u64 = 60;
/// Between two letters it's less.
const TYPING: Duration = Duration::from_millis(250);

pub(crate) struct Covers(BoundedCache<Pixels>);

impl Default for Covers {
    fn default() -> Self {
        // About 0.7 MB each, and shared with the cards that show them.
        Covers(BoundedCache::new(150))
    }
}

fn folder() -> PathBuf {
    crate::config::xdg_cache_base()
        .join("fjord")
        .join("music_covers")
}

/// The picture as the server sends it. `cover` is an `Item::cover`: 64 hex digits, checked again
/// here because it becomes a file's name.
pub(super) async fn bytes(account: &Account, cover: &str) -> Option<Vec<u8>> {
    if !fjord_music_assistant::api::is_cover_id(cover) {
        return None;
    }
    from(&folder(), account, cover).await
}

async fn from(folder: &Path, account: &Account, cover: &str) -> Option<Vec<u8>> {
    let path = folder.join(cover);
    if let Ok(bytes) = tokio::fs::read(&path).await {
        return Some(bytes);
    }
    let bytes = match account.client.cover(cover, SIZE).await {
        Ok(bytes) if poster::is_image(&bytes) => bytes,
        Ok(_) => return None,
        Err(e) => {
            debug!("music assistant cover: {:#}", e);
            return None;
        }
    };
    let _ = tokio::fs::create_dir_all(folder).await;
    // Whole or not at all: another task may fetch the same one.
    let part = path.with_extension("part");
    if tokio::fs::write(&part, &bytes).await.is_ok() {
        let _ = tokio::fs::rename(&part, &path).await;
    }
    Some(bytes)
}

/// Decoded, from what the account has already when it can.
pub(super) async fn get(account: &Account, cover: &str) -> Option<Pixels> {
    if let Some(pixels) = known(account, cover) {
        return Some(pixels);
    }
    let pixels = poster::decode_scaled(&bytes(account, cover).await?, SHOWN)?;
    let mut covers = account.covers.lock().unwrap();
    covers.0.insert(cover.to_string(), pixels.clone());
    Some(pixels)
}

pub(super) fn known(account: &Account, cover: &str) -> Option<Pixels> {
    account.covers.lock().unwrap().0.get(cover)
}

/// Puts the pictures onto the cards that wait for one: `wanted` is card id → cover.
pub(super) fn fill(ctx: &Ctx, account: &Arc<Account>, wanted: Vec<(String, String)>, place: Place) {
    if wanted.is_empty() || place == Place::List {
        return;
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        let mut cards: Vec<(String, Vec<String>)> = Vec::new();
        let mut at: HashMap<String, usize> = HashMap::new();
        for (id, cover) in wanted {
            let i = *at.entry(cover.clone()).or_insert(cards.len());
            match cards.get_mut(i) {
                Some((_, ids)) if ids.contains(&id) => {}
                Some((_, ids)) => ids.push(id),
                None => cards.push((cover, vec![id])),
            }
        }
        let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut tasks = tokio::task::JoinSet::new();
        for (cover, ids) in cards {
            let (account, gate) = (Arc::clone(&account), Arc::clone(&gate));
            tasks.spawn(async move {
                let _turn = gate.acquire_owned().await.ok()?;
                let pixels = match place {
                    Place::Rows => get(&account, &cover).await?,
                    Place::Grid | Place::List => {
                        poster::decode_scaled(&bytes(&account, &cover).await?, SHOWN_IN_GRID)?
                    }
                };
                Some((ids, pixels))
            });
        }
        let mut batch: HashMap<String, Pixels> = HashMap::new();
        let mut last = tokio::time::Instant::now();
        while let Some(done) = tasks.join_next().await {
            if let Ok(Some((ids, pixels))) = done {
                batch.extend(ids.into_iter().map(|id| (id, pixels.clone())));
            }
            if last.elapsed() >= BATCH || tasks.is_empty() {
                show(&ctx, &account, std::mem::take(&mut batch), place);
                last = tokio::time::Instant::now();
            }
        }
    });
}

pub(super) fn fill_soon(
    ctx: &Ctx,
    account: &Arc<Account>,
    wanted: Vec<(String, String)>,
    place: Place,
) {
    let turn = account.found_turn.fetch_add(1, Ordering::SeqCst) + 1;
    if wanted.is_empty() {
        return;
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(TYPING).await;
        if account.found_turn.load(Ordering::SeqCst) == turn {
            fill(&ctx, &account, wanted, place);
        }
    });
}

fn show(ctx: &Ctx, account: &Arc<Account>, batch: HashMap<String, Pixels>, place: Place) {
    if batch.is_empty() {
        return;
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    let _ = slint::invoke_from_event_loop(move || {
        let Some(w) = ctx.window.upgrade() else {
            return;
        };
        if !is_current(&ctx.state, &account) {
            return;
        }
        let g = AppState::get(&w);
        let models = match place {
            Place::Rows => {
                super::queue::show_pictures(&g, &batch);
                super::rows::models(&g)
            }
            Place::Grid | Place::List => super::grid::models(&g),
        };
        super::rows::patch(&models, |card| {
            if let Some(pixels) = batch.get(card.id.as_str()) {
                card.poster = slint::Image::from_rgba8(pixels.clone());
                card.has_poster = true;
            }
        });
    });
}

/// Blocking: a folder listing.
pub(super) fn tidy() {
    let removed = tidy_folder(&folder(), Duration::from_secs(KEPT_DAYS * 24 * 3600));
    if removed > 0 {
        debug!("music assistant covers: {removed} old file(s) removed");
    }
}

fn tidy_folder(folder: &Path, older: Duration) -> usize {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return 0;
    };
    let old = |e: &std::fs::DirEntry| {
        let modified = e.metadata().and_then(|m| m.modified()).ok()?;
        Some(modified.elapsed().ok()? > older)
    };
    entries
        .flatten()
        .filter(|e| old(e) == Some(true) && std::fs::remove_file(e.path()).is_ok())
        .count()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_old_files_go() {
        let dir = std::env::temp_dir().join(format!("fjord-covers-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for (name, age) in [("old", 100), ("new", 1)] {
            let file = std::fs::File::create(dir.join(name)).unwrap();
            let then = std::time::SystemTime::now() - Duration::from_secs(age);
            file.set_modified(then).unwrap();
        }
        assert_eq!(tidy_folder(&dir, Duration::from_secs(50)), 1);
        assert!(dir.join("new").exists() && !dir.join("old").exists());
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(tidy_folder(&dir, Duration::from_secs(50)), 0);
    }
}
