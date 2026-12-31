// ── fjord-app · music.rs ─────────────────────────────────────────────────────
//   Music bar, Now Playing, queue controls/panel and lyrics callbacks (moved from main(), 0.5.0
//   step 3). While Music Assistant's music plays, seek/prev/next/shuffle/repeat are its server's
//   (music_assistant.rs) and the queue panel shows and changes that server's (ma_library/queue.rs)
//   wire_music_bar         music bar, Now Playing, queue panel open
//   wire_queue             queue prev/next/shuffle/repeat, queue panel, lyrics
//   play_all               an artist's, album's or playlist's fetched tracks from the first one (artist
//                                   page, context menu); nothing once the session has changed
//   push_queue_display / spawn_queue_poster_loading  queue panel model + its posters (songs queued
//                                   during an album/playlist listed right after the current one);
//                                   queue-jump to a queued song joins it to the playlist; which rows
//                                   can move is decided here
//   open_queue_panel       the panel, with the cursor on what plays
//   set_queue_items        new rows; the cursor stays on its song
//   queue_cols / keep_queue_col  the focused row's buttons (▲ ▼ ✕) for the keys
// ─────────────────────────────────────────────────────────────────────────────

use fjord_music_assistant::Report;

use crate::{AppState, MainWindow};

// ── wire_music_bar (moved from main(), 0.5.0 step 3) ─────────────────────
/// Wires music bar, Now Playing, queue panel open: music_bar_play_pause, music_bar_stop,
/// music_bar_seek, music_bar_seek_rel, music_bar_open_album, open_now_playing, open_queue_panel.
pub(crate) fn wire_music_bar(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    video: &std::sync::Arc<std::sync::Mutex<crate::playback::VideoState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    let video = std::sync::Arc::clone(video);
    // ── Music bar callbacks ───────────────────────────────────────────────────
    {
        let ww_mb = window.as_weak();
        AppState::get(&window).on_music_bar_play_pause(move || {
            // Delegate to pause_play_toggle which also updates is_paused + music_bar_paused.
            if let Some(w) = ww_mb.upgrade() {
                AppState::get(&w).invoke_pause_play_toggle();
            }
        });
    }
    {
        let video_ms = Arc::clone(&video);
        let ww_ms = window.as_weak();
        let rt_ms = rt.handle().clone();
        let state_ms = Arc::clone(&state);
        AppState::get(&window).on_music_bar_stop(move || {
            crate::playback::do_stop_playback(&video_ms, &ww_ms, &rt_ms, &state_ms);
        });
    }
    {
        let video_msk = Arc::clone(&video);
        AppState::get(&window).on_music_bar_seek(move |ratio| {
            let mut vs = video_msk.lock().unwrap();
            if music_assistant::seek_to(&mut vs, ratio.into()) {
                return;
            }
            if let Some(p) = vs.player.as_ref() {
                let dur = p.get_duration();
                if dur > 0.0 {
                    p.seek_to(ratio as f64 * dur);
                }
            }
        });
    }
    {
        let video_msr = Arc::clone(&video);
        AppState::get(&window).on_music_bar_seek_rel(move |secs| {
            let mut vs = video_msr.lock().unwrap();
            if music_assistant::seek_by(&mut vs, secs.into()) {
                return;
            }
            if let Some(p) = vs.player.as_ref() {
                if secs >= 0.0 {
                    p.seek_forward(secs as f64);
                } else {
                    p.seek_backward(-secs as f64);
                }
            }
        });
    }
    {
        let state_mo = Arc::clone(&state);
        let ww_mo = window.as_weak();
        let rt_mo = rt.handle().clone();
        AppState::get(&window).on_music_bar_open_album(move || {
            let Some(w) = ww_mo.upgrade() else { return };
            let g = AppState::get(&w);
            let id = g.get_music_bar_album_id().to_string();
            if id.is_empty() {
                return;
            }
            if let Some(address) = ma_library::uri(&id) {
                ma_library::pages::open(&ma_library::Ctx::new(&state_mo, &ww_mo, &rt_mo), address);
                return;
            }
            let title = "".to_string(); // open_album_screen fetches the real title
            album::open_album_screen(
                id,
                title,
                Arc::clone(&state_mo),
                ww_mo.clone(),
                rt_mo.clone(),
            );
        });
    }
    {
        let ww_np = window.as_weak();
        AppState::get(&window).on_open_now_playing(move || {
            let Some(w) = ww_np.upgrade() else { return };
            let g = AppState::get(&w);
            g.set_now_playing_back_focused(false);
            g.set_now_playing_in_strip(false);
            g.set_now_playing_ctrl_focused(2); // play/pause
            g.set_now_playing_strip_focused(0);
            // Refreshes queue-items AND kicks off art loading (on_refresh_queue_display
            // → spawn_queue_poster_loading) — the Up Next strip reads the same model
            // the Queue Panel does, but nothing else triggers the art fetch for it.
            g.invoke_refresh_queue_display();
            g.set_show_now_playing(true);
            // The three entry paths (mouse click, m key, idle auto-open) can each
            // land here with the global FocusScope having lost focus in between —
            // most reliably on idle auto-open, since nothing guarantees fs still
            // holds focus after a stretch of mouse-only interaction. Re-grab
            // unconditionally, matching the pattern used by every other
            // screen-open site (season/person/detail/series/auth).
            w.invoke_grab_keyboard_focus();
        });
    }
    {
        let ww_qp = window.as_weak();
        // Mouse entry point for the queue panel (music-bar ⋮). Unlike the 'q' key path (keys.rs),
        // it re-grabs focus: after mouse-only use `fs` may not have it.
        AppState::get(&window).on_open_queue_panel(move || {
            let Some(w) = ww_qp.upgrade() else { return };
            open_queue_panel(&AppState::get(&w));
            w.invoke_grab_keyboard_focus();
        });
    }
}

/// The queue panel, with the cursor on what plays (else on the first row).
pub(crate) fn open_queue_panel(g: &AppState) {
    use slint::Model;
    g.invoke_refresh_queue_display();
    let current = g.get_queue_items().iter().position(|e| e.is_current);
    g.set_queue_panel_cursor(current.unwrap_or(0) as i32);
    g.set_queue_panel_col(0);
    // Left open when the panel closed by itself (the queue ended).
    g.set_show_queue_clear_confirm(false);
    g.set_show_queue_panel(true);
}

// ── wire_queue (moved from main(), 0.5.0 step 3) ─────────────────────────
/// Wires queue prev/next/shuffle/repeat, queue panel, lyrics: queue_prev_track, queue_next_track,
/// toggle_shuffle, cycle_repeat, refresh_queue_display, queue_jump, queue_remove, queue_clear,
/// toggle_lyrics.
pub(crate) fn wire_queue(
    window: &crate::MainWindow,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
    video: &std::sync::Arc<std::sync::Mutex<crate::playback::VideoState>>,
    rt: &tokio::runtime::Runtime,
) {
    // Moved verbatim from main(): names resolve as they did there.
    use crate::*;
    let window = slint::ComponentHandle::clone_strong(window);
    let state = std::sync::Arc::clone(state);
    let video = std::sync::Arc::clone(video);
    let ma = music_assistant::Ctx {
        window: window.as_weak(),
        video: Arc::clone(&video),
        state: Arc::clone(&state),
        rt: rt.handle().clone(),
    };
    // ── queue prev / next / shuffle / repeat ──────────────────────────────────
    {
        let video_qp = Arc::clone(&video);
        let state_qp = Arc::clone(&state);
        let ww_qp = window.as_weak();
        let rt_qp = rt.handle().clone();
        AppState::get(&window).on_queue_prev_track(move || {
            if music_assistant::button(&video_qp, &ww_qp, Report::Previous) {
                return;
            }
            let (item, should_seek_start) = {
                let mut vs = video_qp.lock().unwrap();
                let pos = vs.player.as_ref().map(|p| p.get_position()).unwrap_or(0.0);
                let qi = crate::playback::playlist_prev(&mut vs);
                // None means either seek-to-0 (pos >= 2s) or already at start
                (qi, pos >= 2.0)
            };
            match item {
                Some(qi) => {
                    let s = state_qp.lock().unwrap();
                    let Some(client) = s.client.as_ref().map(Arc::clone) else {
                        return;
                    };
                    let mut config = s.player_config();
                    config.start_position_secs = None;
                    drop(s);
                    let url = client.direct_play_url(&qi.id);
                    let am = qi.audio_meta.clone();
                    start_playback(
                        url,
                        qi.id.clone(),
                        &qi.item_type,
                        qi.title.clone(),
                        config,
                        client,
                        qi.series_id.clone(),
                        am,
                        &video_qp,
                        &ww_qp,
                        &rt_qp,
                        &state_qp,
                        None,
                    );
                }
                None if should_seek_start => {
                    // pos >= 2s and no prev: restart current track from 0
                    if let Some(p) = video_qp.lock().unwrap().player.as_ref() {
                        p.seek_to(0.0)
                    }
                }
                None => {} // already at start, nothing to do
            }
        });
    }
    {
        let video_qn = Arc::clone(&video);
        let state_qn = Arc::clone(&state);
        let ww_qn = window.as_weak();
        let rt_qn = rt.handle().clone();
        AppState::get(&window).on_queue_next_track(move || {
            if music_assistant::button(&video_qn, &ww_qn, Report::Next) {
                return;
            }
            let item = {
                let mut vs = video_qn.lock().unwrap();
                crate::playback::playlist_next(&mut vs)
            };
            if let Some(qi) = item {
                let s = state_qn.lock().unwrap();
                let Some(client) = s.client.as_ref().map(Arc::clone) else {
                    return;
                };
                let mut config = s.player_config();
                config.start_position_secs = None;
                drop(s);
                let url = client.direct_play_url(&qi.id);
                let am = qi.audio_meta.clone();
                start_playback(
                    url,
                    qi.id.clone(),
                    &qi.item_type,
                    qi.title.clone(),
                    config,
                    client,
                    qi.series_id.clone(),
                    am,
                    &video_qn,
                    &ww_qn,
                    &rt_qn,
                    &state_qn,
                    None,
                );
            }
        });
    }
    {
        let video_ts = Arc::clone(&video);
        let ww_ts = window.as_weak();
        let ma_ts = ma.clone();
        AppState::get(&window).on_toggle_shuffle(move || {
            if music_assistant::toggle_shuffle(&ma_ts) {
                return;
            }
            let shuffled = {
                let mut vs = video_ts.lock().unwrap();
                crate::playback::toggle_shuffle(&mut vs);
                vs.shuffle
            };
            if let Some(w) = ww_ts.upgrade() {
                let g = AppState::get(&w);
                g.set_queue_shuffle(shuffled);
                push_queue_display(&video_ts.lock().unwrap(), &g);
            }
        });
    }
    {
        let video_cr = Arc::clone(&video);
        let ww_cr = window.as_weak();
        AppState::get(&window).on_cycle_repeat(move || {
            use crate::playback::RepeatMode;
            if music_assistant::cycle_repeat(&ma) {
                return;
            }
            let next_mode = {
                let mut vs = video_cr.lock().unwrap();
                crate::playback::invalidate_preload(&mut vs);
                vs.repeat_mode = match vs.repeat_mode {
                    RepeatMode::Off => RepeatMode::All,
                    RepeatMode::All => RepeatMode::One,
                    RepeatMode::One => RepeatMode::Off,
                };
                info!("repeat mode -> {:?}", vs.repeat_mode);
                vs.repeat_mode as i32
            };
            if let Some(w) = ww_cr.upgrade() {
                AppState::get(&w).set_queue_repeat_mode(next_mode);
            }
        });
    }

    // ── queue panel: refresh / jump / remove / clear ──────────────────────────
    {
        let video_rq = Arc::clone(&video);
        let state_rq = Arc::clone(&state);
        let ww_rq = window.as_weak();
        let rt_rq = rt.handle().clone();
        AppState::get(&window).on_refresh_queue_display(move || {
            let Some(w) = ww_rq.upgrade() else { return };
            let g = AppState::get(&w);
            push_queue_display(&video_rq.lock().unwrap(), &g);
            if g.get_queue_on_server() {
                g.invoke_refresh_server_queue();
                return;
            }
            // Spawn poster loading for the freshly-built model
            let client = state_rq.lock().unwrap().client.as_ref().map(Arc::clone);
            if let Some(cli) = client {
                spawn_queue_poster_loading(cli, ww_rq.clone(), rt_rq.clone());
            }
        });
    }
    {
        let video_qj = Arc::clone(&video);
        let state_qj = Arc::clone(&state);
        let ww_qj = window.as_weak();
        let rt_qj = rt.handle().clone();
        AppState::get(&window).on_queue_jump(move |idx| {
            // idx is QueueEntry.index: the UNDERLYING position — 0..playlist.len()
            // are playlist tracks, after that context-menu queue items (CR10-6);
            // -1 is the synthetic now-playing row (already playing — nothing to do).
            if idx < 0 {
                return;
            }
            if video_qj.lock().unwrap().ma.active() {
                use ma_library::queue::{Change, change};
                let ctx = ma_library::Ctx::new(&state_qj, &ww_qj, &rt_qj);
                if change(&ctx, &video_qj, idx, Change::Play)
                    && let Some(w) = ww_qj.upgrade()
                {
                    AppState::get(&w).set_show_queue_panel(false);
                }
                return;
            }
            let item = {
                let mut vs = video_qj.lock().unwrap();
                let idx = idx as usize;
                if idx < vs.playlist.len() {
                    vs.playlist_index = idx;
                    vs.playlist[idx].clone()
                } else {
                    let qidx = idx - vs.playlist.len();
                    if qidx >= vs.queue.len() {
                        return;
                    }
                    let item = vs.queue.remove(qidx);
                    // A queued song played during an album/playlist joins it (queue.rs), so the
                    // playlist continues after it.
                    if item.item_type == "Audio" && vs.current_is_audio && !vs.playlist.is_empty() {
                        crate::playback::join_playlist(&mut vs, item.clone());
                    }
                    item
                }
            };
            let s = state_qj.lock().unwrap();
            let Some(client) = s.client.as_ref().map(Arc::clone) else {
                return;
            };
            let mut config = s.player_config();
            config.start_position_secs = None;
            drop(s);
            let url = client.direct_play_url(&item.id);
            let am = item.audio_meta.clone();
            if let Some(w) = ww_qj.upgrade() {
                AppState::get(&w).set_show_queue_panel(false);
            }
            start_playback(
                url,
                item.id.clone(),
                &item.item_type,
                item.title.clone(),
                config,
                client,
                item.series_id.clone(),
                am,
                &video_qj,
                &ww_qj,
                &rt_qj,
                &state_qj,
                None,
            );
        });
    }
    {
        let video_qr = Arc::clone(&video);
        let ctx_qr = ma_library::Ctx::new(&state, &window.as_weak(), rt.handle());
        AppState::get(&window).on_queue_remove(move |idx| {
            if idx < 0 {
                return;
            } // synthetic now-playing row
            let Some(w) = ctx_qr.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            let cursor = g.get_queue_panel_cursor();
            // On to the song after the removed one, not to another place where the same song is.
            let stay = |g: &AppState| {
                let end = g.get_queue_items().row_count() as i32 - 1;
                g.set_queue_panel_cursor(cursor.min(end));
                keep_queue_col(g);
            };
            if video_qr.lock().unwrap().ma.active() {
                use ma_library::queue::{Change, change};
                if change(&ctx_qr, &video_qr, idx, Change::Remove) {
                    stay(&g);
                }
                return;
            }
            {
                let mut vs = video_qr.lock().unwrap();
                let idx = idx as usize;
                // The currently-playing row can't be removed — the track keeps
                // playing regardless, and removing it shifted the is-current
                // highlight onto the wrong row (CR10-17).
                if !vs.playlist.is_empty() && idx == vs.playlist_index {
                    return;
                }
                if idx < vs.playlist.len() {
                    crate::playback::remove_from_playlist(&mut vs, idx);
                } else {
                    // Context-menu queue row (CR10-6)
                    let qidx = idx - vs.playlist.len();
                    if qidx >= vs.queue.len() {
                        return;
                    }
                    vs.queue.remove(qidx);
                }
                crate::playback::invalidate_preload(&mut vs);
                push_queue_display(&vs, &g);
            }
            if g.get_queue_items().row_count() == 0 {
                g.set_show_queue_panel(false);
            }
            stay(&g);
        });
    }
    // ▲ ▼: one place up or down; the cursor goes along, so the next press moves the same song.
    {
        let video_qm = Arc::clone(&video);
        let ctx_qm = ma_library::Ctx::new(&state, &window.as_weak(), rt.handle());
        AppState::get(&window).on_queue_move(move |idx, by| {
            let Some(w) = ctx_qm.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            let rows: Vec<crate::QueueEntry> = g.get_queue_items().iter().collect();
            let Some(at) = rows.iter().position(|e| e.index == idx) else {
                return;
            };
            let row = &rows[at];
            let to = at as i32 + by;
            if !(if by < 0 { row.can_up } else { row.can_down }) {
                return;
            }
            let Some(other) = rows.get(to as usize) else {
                return;
            };
            if video_qm.lock().unwrap().ma.active() {
                use ma_library::queue::{Change, change};
                if !change(&ctx_qm, &video_qm, idx, Change::Move(by)) {
                    return;
                }
            } else {
                let mut vs = video_qm.lock().unwrap();
                crate::playback::swap_upcoming(&mut vs, idx as usize, other.index as usize);
                push_queue_display(&vs, &g);
            }
            g.set_queue_panel_cursor(to);
            keep_queue_col(&g);
        });
    }
    {
        let video_qc = Arc::clone(&video);
        let ctx_qc = ma_library::Ctx::new(&state, &window.as_weak(), rt.handle());
        AppState::get(&window).on_queue_clear(move || {
            let Some(w) = ctx_qc.window.upgrade() else {
                return;
            };
            let g = AppState::get(&w);
            // The panel shows the server's queue: Jellyfin's isn't what the user means.
            if video_qc.lock().unwrap().ma.active() {
                ma_library::queue::clear(&ctx_qc, &video_qc);
                g.set_show_queue_panel(false);
                return;
            }
            {
                let mut vs = video_qc.lock().unwrap();
                vs.playlist.clear();
                vs.playlist_index = 0;
                vs.queue.clear();
                vs.shuffle_order.clear();
                crate::playback::invalidate_preload(&mut vs);
                push_queue_display(&vs, &g); // also zeroes queue-count (CR10-6)
            }
            g.set_show_queue_panel(false);
        });
    }

    // ── lyrics toggle ─────────────────────────────────────────────────────────
    {
        let ww_lyr = window.as_weak();
        AppState::get(&window).on_toggle_lyrics(move || {
            let Some(w) = ww_lyr.upgrade() else { return };
            let g = AppState::get(&w);
            if g.get_lyrics_available() {
                g.set_show_lyrics(!g.get_show_lyrics());
            }
        });
    }
}

// Rebuild queue-items model from current VideoState. The panel shows the
// CURRENT track and what will still play — finished/skipped playlist rows are
// hidden (they were "cleared from the queue"). With Repeat All/One every row
// plays again, so the full playlist stays visible. Playlist rows come first
// (shuffle-aware play order), then context-menu queue rows (is_queued=true).
// QueueEntry.index carries the UNDERLYING index (playlist idx, or
// playlist.len()+queue idx; -1 = synthetic now-playing row) — queue-jump and
// queue-remove consume it directly; the visible number is the display row.
// Also owns queue-count (upcoming playlist tracks + queued items) so callers
// can't drift on its meaning. poster-id is set so spawn_queue_poster_loading
// can fetch art; has_poster/poster are left false/default until the background
// task fills them via set_row_data.
// Must be called on the Slint UI thread (holds &AppState, not Weak).
pub(crate) fn push_queue_display(vs: &crate::playback::VideoState, g: &AppState) {
    // Moved from main.rs: names resolve as they did there.
    use crate::*;
    // This function always rebuilds queue-items from scratch (called from ~13
    // sites — most queue/playlist mutations, plus every natural track advance),
    // but only ONE call site (on_refresh_queue_display) pairs with
    // spawn_queue_poster_loading to actually fetch art. Without carrying
    // forward already-decoded posters here, every other mutation — including
    // the natural advance to track 2 — wiped the Up Next strip back to blank
    // placeholders, even though every track on the same album shares the same
    // poster_id (album_art_id) and its art was already sitting in the old
    // model. Snapshot the current model's known art by poster_id first so a
    // repeated poster_id is applied immediately with no network round trip;
    // a genuinely new poster_id still waits on spawn_queue_poster_loading.
    let known_art: HashMap<String, slint::Image> = {
        let old = g.get_queue_items();
        (0..old.row_count())
            .filter_map(|i| old.row_data(i))
            .filter(|e| e.has_poster)
            .map(|e| (e.poster_id.to_string(), e.poster.clone()))
            .collect()
    };
    let server = music_assistant::queue_entries(vs, &known_art);
    g.set_queue_on_server(server.is_some());
    let coming = vs.ma.coming.as_ref().filter(|_| server.is_some());
    g.set_queue_more(coming.map_or(0, |c| c.more()));
    g.set_music_bar_source(coming.map_or("", |c| c.source()).into());
    if let Some(entries) = server {
        g.set_queue_count(coming.map_or(0, |c| c.upcoming()));
        set_queue_items(g, entries);
        return;
    }
    let to_entry = |i: i32, qi: &crate::playback::QueueItem, is_current: bool, is_queued: bool| {
        let artist = qi
            .audio_meta
            .as_ref()
            .map(|(a, _)| a.as_str())
            .unwrap_or("")
            .to_string();
        // Audio items: poster-id = album_art_id; video items: poster-id = item id.
        let poster_id = qi
            .audio_meta
            .as_ref()
            .map(|(_, art)| art.as_str())
            .unwrap_or(qi.id.as_str())
            .to_string();
        let cached = known_art.get(&poster_id).cloned();
        crate::QueueEntry {
            id: qi.id.as_str().into(),
            index: i,
            title: qi.title.as_str().into(),
            artist: artist.as_str().into(),
            is_current,
            is_queued,
            can_up: false, // set below, by the row's neighbours
            can_down: false,
            can_remove: !is_current && i >= 0,
            poster_id: poster_id.as_str().into(),
            has_poster: cached.is_some(),
            poster: cached.unwrap_or_default(),
        }
    };

    let cur_id = vs.item_id.as_deref();
    // Current play IS the playlist row at playlist_index (normal album playback)?
    let cur_is_listed = cur_id.is_some()
        && vs
            .playlist
            .get(vs.playlist_index)
            .map(|q| Some(q.id.as_str()) == cur_id)
            .unwrap_or(false);

    let mut items: Vec<crate::QueueEntry> = Vec::new();

    // Off-list play (queue jump / single track): synthetic now-playing row on top.
    if let (Some(id), Some(np)) = (cur_id, vs.now_playing.as_ref())
        && !cur_is_listed
        && np.id == id
    {
        items.push(to_entry(-1, np, true, false));
    }

    if vs.repeat_mode != crate::playback::RepeatMode::Off {
        // Repeat: everything plays again — show the whole playlist.
        items.extend(
            vs.playlist.iter().enumerate().map(|(i, qi)| {
                to_entry(i as i32, qi, cur_is_listed && i == vs.playlist_index, false)
            }),
        );
    } else {
        // Play order from the current position (shuffle-aware); rows already
        // played are gone. When the current play is off-list, the slot at
        // playlist_index will not play (advance goes to the next one) — skip it.
        let order: Vec<usize> = if vs.shuffle && !vs.shuffle_order.is_empty() {
            let pos = vs
                .shuffle_order
                .iter()
                .position(|&i| i == vs.playlist_index)
                .unwrap_or(0);
            vs.shuffle_order[pos..].to_vec()
        } else {
            (vs.playlist_index..vs.playlist.len()).collect()
        };
        for (k, &i) in order.iter().enumerate() {
            if k == 0 && !cur_is_listed && cur_id.is_some() {
                continue;
            }
            if let Some(qi) = vs.playlist.get(i) {
                items.push(to_entry(
                    i as i32,
                    qi,
                    cur_is_listed && i == vs.playlist_index,
                    false,
                ));
            }
        }
    }

    // Queued rows keep index = playlist.len() + their queue position (queue-jump / -remove).
    // Songs queued during an album/playlist play before it continues (queue.rs), so they're
    // listed right after the current row; anything else queued (videos, or no playlist) after it all.
    let base = vs.playlist.len() as i32;
    let plays_first = |qi: &crate::playback::QueueItem| {
        vs.current_is_audio && !vs.playlist.is_empty() && qi.item_type == "Audio"
    };
    let (first, last): (Vec<_>, Vec<_>) = vs
        .queue
        .iter()
        .enumerate()
        .map(|(i, qi)| (plays_first(qi), to_entry(base + i as i32, qi, false, true)))
        .partition(|(f, _)| *f);
    let last_rows = last.len();
    let after_current = items.iter().position(|e| e.is_current).map_or(0, |p| p + 1);
    items.splice(
        after_current..after_current,
        first.into_iter().map(|(_, e)| e),
    );
    items.extend(last.into_iter().map(|(_, e)| e));
    // A song changes places with its neighbour of the same kind: the playlist's, the queue's before
    // the playlist goes on, or the queue's after it. With Repeat the whole playlist is listed as it
    // is, not as it's shuffled: nothing to move there.
    let group = |k: usize| match (&items[k], k + last_rows >= items.len()) {
        (e, _) if e.is_current => None,
        (e, after) if e.is_queued => Some(1 + after as i32),
        _ if vs.shuffle && vs.repeat_mode != crate::playback::RepeatMode::Off => None,
        _ => Some(0),
    };
    let groups: Vec<Option<i32>> = (0..items.len()).map(group).collect();
    for k in 1..items.len() {
        let same = groups[k].is_some() && groups[k] == groups[k - 1];
        items[k].can_up = same;
        items[k - 1].can_down = same;
    }
    set_queue_items(g, items);
    g.set_queue_count(crate::playback::upcoming_count(vs));
}

/// New rows for the panel: the cursor stays on its song, or in its place when that went.
fn set_queue_items(g: &AppState, items: Vec<crate::QueueEntry>) {
    use slint::{Model, ModelRc, VecModel};
    let cursor = g.get_queue_panel_cursor();
    if g.get_show_queue_panel()
        && let Ok(at) = usize::try_from(cursor)
    {
        let song = g.get_queue_items().row_data(at).map(|e| e.id);
        // The same song can be there twice: the nearest one.
        let now = (0..items.len())
            .filter(|&i| song.as_ref() == Some(&items[i].id))
            .min_by_key(|&i| i.abs_diff(at));
        let end = items.len().saturating_sub(1);
        g.set_queue_panel_cursor(now.unwrap_or(at).min(end) as i32);
    }
    g.set_queue_items(ModelRc::new(VecModel::from(items)));
}

/// What the focused row can do, by queue-panel-col: 0 the row itself, 1 ▲, 2 ▼, 3 ✕.
pub(crate) fn queue_cols(g: &AppState) -> Vec<i32> {
    use slint::Model;
    let cursor = usize::try_from(g.get_queue_panel_cursor()).ok();
    let Some(row) = cursor.and_then(|c| g.get_queue_items().row_data(c)) else {
        return vec![0];
    };
    let can = [true, row.can_up, row.can_down, row.can_remove];
    (0..4).filter(|&c| can[c as usize]).collect()
}

/// The keys stay on the same button while the row they're on now has it, else go to the row.
pub(crate) fn keep_queue_col(g: &AppState) {
    if !queue_cols(g).contains(&g.get_queue_panel_col()) {
        g.set_queue_panel_col(0);
    }
}

/// Puts songs in the queue's place; the one to start with.
fn queue_up(
    vs: &mut crate::playback::VideoState,
    tracks: Vec<crate::playback::QueueItem>,
    shuffled: bool,
) -> Option<crate::playback::QueueItem> {
    let start = match shuffled {
        true => crate::playback::shuffle_indices(tracks.len())
            .first()
            .copied()?,
        false => 0,
    };
    let first = tracks.get(start)?.clone();
    vs.playlist = tracks;
    vs.playlist_index = start;
    vs.shuffle = shuffled;
    crate::playback::rebuild_shuffle_order(vs);
    Some(first)
}

/// Plays fetched `tracks` from the first (UI thread): they become the playlist, songs queued before
/// stay in the queue and follow after (Phase 56). `shuffled` turns Shuffle on and starts with any of
/// them; without it Shuffle is off: they play in their order, from the first. Nothing when another
/// profile has come while they were fetched: its queue isn't theirs.
#[allow(clippy::too_many_arguments)] // start_playback's own list
pub(crate) fn play_all(
    tracks: Vec<crate::playback::QueueItem>,
    shuffled: bool,
    config: fjord_player::PlayerConfig,
    client: std::sync::Arc<fjord_api::JellyfinClient>,
    video: &std::sync::Arc<std::sync::Mutex<crate::playback::VideoState>>,
    ww: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
    state: &std::sync::Arc<std::sync::Mutex<crate::config::FjordState>>,
) {
    use slint::Global;
    if !crate::session_current(state, &client) {
        tracing::info!(
            "not playing {} track(s): their session has ended",
            tracks.len()
        );
        return;
    }
    let first = {
        let mut vs = video.lock().unwrap();
        let Some(first) = queue_up(&mut vs, tracks, shuffled) else {
            return;
        };
        if let Some(w) = ww.upgrade() {
            let g = AppState::get(&w);
            g.set_queue_shuffle(shuffled);
            push_queue_display(&vs, &g);
        }
        first
    };
    crate::playback::start_playback(
        client.direct_play_url(&first.id),
        first.id,
        "Audio",
        first.title,
        config,
        client,
        None,
        first.audio_meta,
        video,
        ww,
        rt,
        state,
        None,
    );
}

// Fetch album art for each QueueEntry and fill in poster/has_poster via set_row_data.
// Reads poster-ids from the current queue-items model snapshot.
pub(crate) fn spawn_queue_poster_loading(
    client: std::sync::Arc<fjord_api::JellyfinClient>,
    ww: slint::Weak<MainWindow>,
    rt: tokio::runtime::Handle,
) {
    // Moved from main.rs: names resolve as they did there.
    use crate::*;
    use slint::Model;
    // Snapshot poster_ids from the model (must be on UI thread; caller ensures this).
    let Some(w) = ww.upgrade() else { return };
    let model = AppState::get(&w).get_queue_items();
    let entries: Vec<(usize, String)> = (0..model.row_count())
        .filter_map(|i| {
            model.row_data(i).and_then(|e| {
                let pid = e.poster_id.to_string();
                // Music Assistant's come from its own server (ma_library/queue.rs).
                let ours = !pid.is_empty() && ma_library::uri(&pid).is_none();
                ours.then_some((i, pid))
            })
        })
        .collect();
    drop(w);
    if entries.is_empty() {
        return;
    }

    let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(8));
    for (row_idx, poster_id) in entries {
        let client2 = std::sync::Arc::clone(&client);
        let ww2 = ww.clone();
        let sem2 = std::sync::Arc::clone(&sem);
        rt.spawn(async move {
            let _permit = sem2.acquire().await;
            if let Some(bytes) = poster::fetch_poster_cached(&client2, &poster_id).await
                && let Some(spb) = poster::decode_poster_buffer(&bytes)
            {
                let _ = slint::invoke_from_event_loop(move || {
                    use slint::Model;
                    if let Some(w) = ww2.upgrade() {
                        let model = AppState::get(&w).get_queue_items();
                        if let Some(mut row) = model.row_data(row_idx) {
                            // Guard: poster-id must still match (playlist may have changed)
                            if row.poster_id.as_str() == poster_id.as_str() {
                                row.has_poster = true;
                                row.poster = slint::Image::from_rgba8(spb);
                                model.set_row_data(row_idx, row);
                            }
                        }
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::config::FjordState;
    use crate::playback::{QueueItem, VideoState, start_playback};

    #[test]
    fn shuffle_starts_with_any_song_and_play_all_with_the_first() {
        let song = |i: usize| QueueItem {
            id: i.to_string(),
            item_type: "Audio".into(),
            series_id: None,
            title: String::new(),
            audio_meta: None,
        };
        let songs: Vec<_> = (0..8).map(song).collect();
        let mut vs = VideoState::default();
        let mut starts = std::collections::HashSet::new();
        for _ in 0..200 {
            let first = queue_up(&mut vs, songs.clone(), true).unwrap();
            assert!(vs.shuffle);
            assert_eq!(first.id, vs.playlist[vs.playlist_index].id);
            assert_eq!(vs.shuffle_order[0], vs.playlist_index);
            let mut all = vs.shuffle_order.clone();
            all.sort();
            assert_eq!(all, (0..8).collect::<Vec<_>>());
            starts.insert(first.id);
        }
        assert!(starts.len() > 3, "{starts:?}");
        // Play All after it: in order, from the first.
        assert_eq!(queue_up(&mut vs, songs, false).unwrap().id, "0");
        assert!(!vs.shuffle && vs.shuffle_order.is_empty() && vs.playlist_index == 0);
        assert!(queue_up(&mut vs, Vec::new(), true).is_none());
    }

    /// Play All (or Play) pressed, then the profile switched while the server was asked: the
    /// answer starts nothing in the next profile and leaves its playlist alone.
    #[test]
    fn a_late_play_starts_nothing_in_the_next_profile() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let ww = slint::ComponentHandle::as_weak(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let client = |user: &str| {
            let url = "http://jellyfin.invalid".parse().unwrap();
            let c = fjord_api::JellyfinClient::new(url, user.into(), "t".into(), "d".into());
            Arc::new(c.unwrap())
        };
        let song = |id: &str| QueueItem {
            id: id.into(),
            item_type: "Audio".into(),
            series_id: None,
            title: id.into(),
            audio_meta: None,
        };
        let state = Arc::new(Mutex::new(FjordState::new()));
        state.lock().unwrap().client = Some(client("b"));
        let config = state.lock().unwrap().player_config();
        let video = Arc::new(Mutex::new(VideoState::default()));
        video.lock().unwrap().playlist = vec![song("theirs")];
        let generation = video.lock().unwrap().playback_generation;

        let late = vec![song("late 1"), song("late 2")];
        let old = client("a");
        play_all(
            late,
            false,
            config.clone(),
            Arc::clone(&old),
            &video,
            &ww,
            rt.handle(),
            &state,
        );
        start_playback(
            "http://jellyfin.invalid/film".into(),
            "film".into(),
            "Movie",
            "A film".into(),
            config,
            old,
            None,
            None,
            &video,
            &ww,
            rt.handle(),
            &state,
            None,
        );
        let vs = video.lock().unwrap();
        assert!(vs.player.is_none() && vs.now_playing.is_none());
        assert_eq!(vs.playback_generation, generation);
        assert_eq!(vs.playlist.len(), 1);
        assert_eq!(vs.playlist[0].id, "theirs");
    }

    /// The queue panel with the real keys: Right walks the row's ▲ ▼ ✕ as far as it has them, the
    /// cursor goes with a moved song, and stays in its place when one is removed.
    #[test]
    fn the_keys_change_the_queue() {
        use slint::platform::Key::{DownArrow, Escape, LeftArrow, Return, RightArrow, UpArrow};
        use slint::{Global, Model};
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(FjordState::new()));
        let video = Arc::new(Mutex::new(VideoState::default()));
        wire_music_bar(&w, &state, &video, &rt);
        wire_queue(&w, &state, &video, &rt);
        g.set_show_login(false);
        g.set_is_audio_playing(true);
        {
            let song = |id: &str| QueueItem {
                id: id.into(),
                item_type: "Audio".into(),
                series_id: None,
                title: id.into(),
                audio_meta: None,
            };
            let mut vs = video.lock().unwrap();
            vs.playlist = ["1", "2", "3", "4"].map(song).to_vec();
            vs.item_id = Some("1".into());
        }
        let press = |k: slint::platform::Key| {
            let key = slint::SharedString::from(k);
            crate::keys::handle_key(&key, false, false, false, &state, &w, rt.handle());
        };
        let shown = || -> Vec<String> {
            let rows = g.get_queue_items();
            rows.iter().map(|e| e.id.to_string()).collect()
        };
        let at = || (g.get_queue_panel_cursor(), g.get_queue_panel_col());
        open_queue_panel(&g);
        assert_eq!(shown(), ["1", "2", "3", "4"]);
        assert_eq!(at(), (0, 0), "on the song that plays");
        press(RightArrow);
        assert_eq!(at(), (0, 0), "which stays where it is");
        press(DownArrow);
        press(RightArrow);
        assert_eq!(at(), (1, 2), "nothing to move above: ▼ first");
        press(Return);
        assert_eq!(shown(), ["1", "3", "2", "4"]);
        assert_eq!(at(), (2, 2), "the cursor goes along");
        press(LeftArrow);
        assert_eq!(at(), (2, 1));
        press(Return);
        assert_eq!(shown(), ["1", "2", "3", "4"]);
        assert_eq!(at(), (1, 0), "no ▲ here any more");
        press(DownArrow);
        for _ in 0..4 {
            press(RightArrow);
        }
        assert_eq!(at(), (2, 3));
        press(Return);
        assert_eq!(shown(), ["1", "2", "4"]);
        assert_eq!(at(), (2, 3), "on the next song's ✕");
        press(Return);
        assert_eq!(shown(), ["1", "2"]);
        assert_eq!(at(), (1, 3));
        press(UpArrow);
        assert_eq!(at(), (0, 0));
        press(UpArrow);
        press(Return);
        assert!(g.get_show_queue_clear_confirm());
        press(Escape);
        assert!(!g.get_show_queue_clear_confirm() && g.get_show_queue_panel());
        press(DownArrow);
        press(LeftArrow);
        assert!(!g.get_show_queue_panel());
    }
}
