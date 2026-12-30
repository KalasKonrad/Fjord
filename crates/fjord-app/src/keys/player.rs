// ── fjord-app · keys/player.rs ───────────────────────────────────────────────
//   dispatch_player    ask-timed overlay; ask overlay; Up Next banner; panel nav (the Sync panel's
//                      four −/+ buttons too — unit-tested); the controls bar
//                      with the remote (Up/Down: seek bar ↔ buttons — AppState.osd-focused/-buttons,
//                      Left/Right along the row, Enter presses — AppState.osd-press; Back hides the
//                      bar first); OK = play/pause otherwise; player controls; chapter-prev/next
//                      (,/.); sub/audio delay (z/Z/x/X)
//   handle_key_queue_panel / handle_key_now_playing  queue panel (a row's Enter plays; Right and Left
//                      over its ▲ ▼ ✕: queue-panel-col, music::queue_cols) and Now Playing screen keys
//                     (np_rows / np_step / np_down: Now Playing's two control rows, unit-tested)
//                      (transport row 0-7, 8 = ☾ screensaver when it has a time)
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

// ── Player dispatch ───────────────────────────────────────────────────────────

pub(crate) fn dispatch_player(action: Action, window: &crate::MainWindow) -> bool {
    let g = crate::AppState::get(window);
    let panel = g.get_player_open_panel();

    // Ask-timed overlay: Left/Right toggle focus; Enter activates; Back/Esc dismisses
    if g.get_show_skip_timed() {
        match action {
            Action::Left | Action::Right | Action::SeekBackward | Action::SeekForward => {
                // Logged: if show-skip-timed were ever stuck true outside a real Intro Skipper
                // prompt, this branch would swallow Left/Right silently.
                debug!(
                    "dispatch_player: {action:?} intercepted by show-skip-timed overlay, not seeking"
                );
                g.set_skip_timed_focused(1 - g.get_skip_timed_focused());
                return true;
            }
            Action::Confirm => {
                if g.get_skip_timed_focused() == 0 {
                    g.invoke_skip_segment();
                } else {
                    g.invoke_dismiss_skip_timed();
                }
                return true;
            }
            Action::Back | Action::MinimizePlayer => {
                g.invoke_dismiss_skip_timed();
                return true;
            }
            _ => {}
        }
    }

    // Ask-mode skip segment overlay: Enter skips
    if g.get_show_skip_segment() && action == Action::Confirm {
        g.invoke_skip_segment();
        return true;
    }

    // Up Next banner: Left/Right toggles focus, Enter activates focused button
    if g.get_show_next_ep_banner() {
        match action {
            Action::Left | Action::Right | Action::SeekBackward | Action::SeekForward => {
                // Debug logging added 2026-08-28 — same reasoning as the
                // show-skip-timed branch above.
                debug!(
                    "dispatch_player: {action:?} intercepted by show-next-ep-banner, not seeking"
                );
                g.set_next_ep_banner_focused(1 - g.get_next_ep_banner_focused());
                return true;
            }
            Action::Confirm => {
                if g.get_next_ep_banner_focused() == 0 {
                    g.invoke_play_next_ep();
                } else {
                    g.invoke_cancel_auto_advance();
                }
                return true;
            }
            _ => {}
        }
    }

    if action == Action::MinimizePlayer || action == Action::Back {
        if panel != 0 {
            g.set_player_open_panel(0);
            g.set_player_panel_cursor(0);
        } else if action == Action::Back && g.get_controls_visible() {
            // Back hides the controls first (9c P1); the next Back stops.
            g.set_controls_visible(false);
        } else if action == Action::MinimizePlayer {
            g.invoke_minimize_player();
        } else {
            g.invoke_stop_playback();
        }
        return true;
    }

    // The Sync panel: two rows (subtitles, audio) of −/+ — cursor 0 Sub −, 1 Sub +, 2 Audio −,
    // 3 Audio +. Up/Down pick the row, Left/Right the button, Enter presses it and the panel stays
    // open (Back closes it, above).
    if panel == 5 {
        let c = g.get_player_panel_cursor().clamp(0, 3);
        let (row, plus) = (c / 2, c % 2);
        let handled = match action {
            Action::Up | Action::VolumeUp => Some(plus),
            Action::Down | Action::VolumeDown => Some(2 + plus),
            Action::Left | Action::SeekBackward => Some(row * 2),
            Action::Right | Action::SeekForward => Some(row * 2 + 1),
            Action::Confirm => {
                match c {
                    0 => g.invoke_sub_delay_dec(),
                    1 => g.invoke_sub_delay_inc(),
                    2 => g.invoke_audio_delay_dec(),
                    _ => g.invoke_audio_delay_inc(),
                }
                Some(c)
            }
            _ => None,
        };
        if let Some(next) = handled {
            g.set_player_panel_cursor(next);
            return true;
        }
    }

    if panel != 0 {
        match action {
            // Up/Down reach the player as Up/Down (since 9c P1); an older saved keymap may still
            // send VolumeUp/VolumeDown for them, so match both forms.
            Action::Up | Action::VolumeUp => {
                let c = g.get_player_panel_cursor();
                if c > 0 {
                    g.set_player_panel_cursor(c - 1);
                }
                return true;
            }
            Action::Down | Action::VolumeDown => {
                let c = g.get_player_panel_cursor();
                let max = match panel {
                    1 => g.get_sub_tracks().row_count() as i32,
                    2 => (g.get_audio_tracks().row_count() as i32 - 1).max(0),
                    3 => (g.get_video_tracks().row_count() as i32 - 1).max(0),
                    _ => (g.get_chapter_entries().row_count() as i32 - 1).max(0),
                };
                if c < max {
                    g.set_player_panel_cursor(c + 1);
                }
                return true;
            }
            Action::Confirm => {
                g.invoke_commit_panel_selection();
                g.set_player_open_panel(0);
                g.set_player_panel_cursor(0);
                return true;
            }
            _ => {}
        }
    }

    // ── The controls bar with the remote (9c P1/P2) ───────────────────────────
    // Up/Down bring the controls up (keys/mod.rs shows them) and step between the seek bar
    // (osd-focused -1) and the button row (Down lands on ⏯); while a button has the focus,
    // Left/Right move along the row and Enter presses it (AppState.osd-press — the mouse's path
    // too). OK anywhere else — the controls hidden or the seek bar — is play/pause (P2).
    // A skip prompt or Up Next on screen has the keys (above): the bar shows no ring then
    // (AppState.osd-ring) and Down doesn't give it one.
    let prompt_up = g.get_osd_prompt_up();
    let osd = if g.get_controls_visible() && !prompt_up {
        g.get_osd_focused()
    } else {
        -1
    };
    match action {
        Action::Up => {
            g.set_osd_focused(-1);
            return true;
        }
        Action::Down => {
            if osd < 0 && !prompt_up {
                g.set_osd_focused(2);
            }
            return true;
        }
        Action::SeekBackward | Action::SeekForward if osd >= 0 => {
            let slots = super::stops(&g.get_osd_buttons());
            let pos = slots.iter().position(|&s| s == osd).unwrap_or(0) as i32;
            let dir = if action == Action::SeekForward { 1 } else { -1 };
            let next = (pos + dir).clamp(0, slots.len() as i32 - 1);
            g.set_osd_focused(slots[next as usize]);
            return true;
        }
        Action::Confirm if osd >= 0 => {
            g.invoke_osd_press(osd);
            return true;
        }
        _ => {}
    }
    let action = if action == Action::Confirm {
        Action::PausePlay
    } else {
        action
    };

    match action {
        // Ignore PausePlay while the seek bar is held — Space during scrub would toggle mpv
        // back to playing while the seek bar still shows the frozen drag position.
        Action::PausePlay if g.get_seek_dragging() => true,
        Action::PausePlay => {
            if g.get_is_paused() {
                // Resuming: immediately hide everything, even if full controls were up from mouse.
                g.set_controls_visible(false);
                g.set_pause_bar_visible(false);
            } else {
                // Pausing: hide the full controls bar and show only the minimal pause bar.
                g.set_controls_visible(false);
                g.set_pause_bar_visible(true);
            }
            g.invoke_pause_play_toggle();
            true
        }
        Action::SeekBackward => {
            g.invoke_seek_acc(-(g.get_settings_seek_step_secs() as f32));
            true
        }
        Action::SeekForward => {
            g.invoke_seek_acc(g.get_settings_seek_step_secs() as f32);
            true
        }
        Action::SeekBackwardLong => {
            g.invoke_seek_acc(-(g.get_settings_seek_step_long_secs() as f32));
            true
        }
        Action::SeekForwardLong => {
            g.invoke_seek_acc(g.get_settings_seek_step_long_secs() as f32);
            true
        }
        Action::VolumeUp => {
            g.invoke_volume_up();
            true
        }
        Action::VolumeDown => {
            g.invoke_volume_down();
            true
        }
        Action::Mute => {
            g.invoke_mute_toggle();
            true
        }
        Action::ToggleStats => {
            g.invoke_toggle_stats();
            true
        }
        Action::Fullscreen => {
            g.invoke_toggle_fullscreen();
            true
        }
        Action::PanelSubtitles => {
            g.set_player_open_panel(if panel == 1 { 0 } else { 1 });
            g.set_player_panel_cursor(0);
            true
        }
        Action::PanelAudio => {
            g.set_player_open_panel(if panel == 2 { 0 } else { 2 });
            g.set_player_panel_cursor(0);
            true
        }
        Action::PanelVideo => {
            g.set_player_open_panel(if panel == 3 { 0 } else { 3 });
            g.set_player_panel_cursor(0);
            true
        }
        Action::SeekToPercent(p) => {
            g.invoke_seek_to(p as f32 / 100.0);
            true
        }
        Action::NextChapter => {
            g.invoke_chapter_next();
            true
        }
        Action::PrevChapter => {
            g.invoke_chapter_prev();
            true
        }
        Action::SubDelayIncrease => {
            g.invoke_sub_delay_inc();
            true
        }
        Action::SubDelayDecrease => {
            g.invoke_sub_delay_dec();
            true
        }
        Action::AudioDelayIncrease => {
            g.invoke_audio_delay_inc();
            true
        }
        Action::AudioDelayDecrease => {
            g.invoke_audio_delay_dec();
            true
        }
        // Playlist prev/next fire in player mode too (e.g. audio queued into video player).
        Action::PrevTrack => {
            g.invoke_queue_prev_track();
            true
        }
        Action::NextTrack => {
            g.invoke_queue_next_track();
            true
        }
        Action::OpenQueuePanel => {
            if g.get_show_queue_panel() {
                g.set_show_queue_panel(false);
            } else {
                crate::music::open_queue_panel(&g);
            }
            true
        }
        _ => false,
    }
}

// ── Queue panel dispatch ──────────────────────────────────────────────────────

// Cursor -1 = Clear All button in the header; 0.. = list rows.
pub(crate) fn handle_key_queue_panel(action: &Action, g: &crate::AppState) -> bool {
    use slint::Model;

    // Clear-queue confirmation (see show-queue-clear-confirm in app_state.slint) — checked first,
    // like every ConfirmDialog gate: takes all panel input while open.
    if g.get_show_queue_clear_confirm() {
        match action {
            Action::Left => g.set_queue_clear_confirm_focused(0),
            Action::Right => g.set_queue_clear_confirm_focused(1),
            Action::Confirm => {
                if g.get_queue_clear_confirm_focused() == 1 {
                    g.invoke_queue_clear();
                }
                g.set_show_queue_clear_confirm(false);
            }
            Action::Back => g.set_show_queue_clear_confirm(false),
            _ => {}
        }
        return true;
    }

    let col = g.get_queue_panel_col();
    match action {
        // Right goes to the row's ▲ ▼ ✕, Left back over them.
        Action::Right | Action::Left if *action == Action::Right || col > 0 => {
            let cols = crate::music::queue_cols(g);
            let to = if *action == Action::Right {
                cols.iter().copied().find(|&c| c > col)
            } else {
                cols.iter().copied().rfind(|&c| c < col)
            };
            if let Some(to) = to {
                g.set_queue_panel_col(to);
            }
            true
        }
        Action::Back | Action::OpenQueuePanel | Action::Left => {
            // Left closes too — the panel slides in from the right edge.
            g.set_show_queue_panel(false);
            true
        }
        Action::Up => {
            let c = g.get_queue_panel_cursor();
            if c >= 0 {
                g.set_queue_panel_cursor(c - 1); // top row → Clear All button (-1)
                crate::music::keep_queue_col(g);
            }
            true
        }
        Action::Down => {
            let c = g.get_queue_panel_cursor();
            let max = (g.get_queue_items().row_count() as i32 - 1).max(0);
            if c < max {
                g.set_queue_panel_cursor(c + 1);
                crate::music::keep_queue_col(g);
            }
            true
        }
        Action::Confirm => {
            let c = g.get_queue_panel_cursor();
            if c < 0 {
                // Confirmation dialog, 2026-08-22 — see show-queue-clear-
                // confirm's own doc comment in app_state.slint.
                g.set_queue_clear_confirm_focused(0);
                g.set_show_queue_clear_confirm(true);
                return true;
            }
            // Rows carry their UNDERLYING index (played rows are hidden, so the
            // visual position no longer matches the playlist position).
            if let Some(row) = g.get_queue_items().row_data(c as usize) {
                match col {
                    1 => g.invoke_queue_move(row.index, -1),
                    2 => g.invoke_queue_move(row.index, 1),
                    3 => g.invoke_queue_remove(row.index),
                    _ => g.invoke_queue_jump(row.index),
                }
            }
            true
        }
        Action::DeleteItem => {
            let c = g.get_queue_panel_cursor();
            if c < 0 {
                return true;
            }
            if let Some(row) = g.get_queue_items().row_data(c as usize) {
                g.invoke_queue_remove(row.index);
            }
            true
        }
        _ => true, // absorb all other keys while panel is open
    }
}

/// Now Playing's two control rows, left to right (now_playing.slint): the transport ⏮ ⏯ ⏭
/// (1, 2, 3), then ⇌ ↻ 🔉 🔊 ☾ Open Album (4, 5, 6, 7, 8, 0 — ☾ only with the screensaver on).
fn np_rows(screensaver: bool) -> [Vec<i32>; 2] {
    let mut second = vec![4, 5, 6, 7];
    if screensaver {
        second.push(8);
    }
    second.push(0);
    [vec![1, 2, 3], second]
}

/// Left (-1) / Right (+1) within the focused control's row; stays at the row's ends.
fn np_step(c: i32, dir: i32, screensaver: bool) -> i32 {
    let rows = np_rows(screensaver);
    let row = rows.iter().find(|r| r.contains(&c)).unwrap_or(&rows[0]);
    let at = row.iter().position(|&x| x == c).unwrap_or(0) as i32;
    row[(at + dir).clamp(0, row.len() as i32 - 1) as usize]
}

/// Down from the transport row: the control below (⏮ → ↻, ⏯ → 🔉, ⏭ → 🔊); None from the
/// second row (→ the Up Next strip).
fn np_down(c: i32) -> Option<i32> {
    match c {
        1 => Some(5),
        2 => Some(6),
        3 => Some(7),
        _ => None,
    }
}

// Cursor split: !now-playing-in-strip = the two control rows (np_rows); in-strip = index into
// queue-items. Global pre-dispatch already handles PrevTrack/NextTrack/ToggleShuffle/
// CycleRepeat/ToggleLyrics/Space-pause before this runs, so only navigation reaches here.
pub(crate) fn handle_key_now_playing(action: &Action, g: &crate::AppState) -> bool {
    use slint::Model;

    // ── Back button focused (top-left, like every other detail screen) ───────
    if g.get_now_playing_back_focused() {
        return match action {
            Action::Confirm | Action::Back => {
                g.set_show_now_playing(false);
                true
            }
            Action::Down => {
                g.set_now_playing_back_focused(false);
                true
            }
            _ => true,
        };
    }

    match action {
        Action::Back => {
            g.set_show_now_playing(false);
            true
        }
        Action::Up => {
            let c = g.get_now_playing_ctrl_focused();
            if g.get_now_playing_in_strip() {
                // strip → the second row (where it was, else its first control)
                g.set_now_playing_in_strip(false);
                if np_down(c).is_some() {
                    g.set_now_playing_ctrl_focused(4);
                }
            } else if np_down(c).is_none() {
                g.set_now_playing_ctrl_focused(2); // second row → ⏯
            } else {
                g.set_now_playing_back_focused(true); // transport row → Back
            }
            true
        }
        Action::Down => {
            let c = g.get_now_playing_ctrl_focused();
            if g.get_now_playing_in_strip() {
                return true;
            }
            match np_down(c) {
                Some(below) => g.set_now_playing_ctrl_focused(below),
                None if g.get_queue_items().row_count() > 0 => g.set_now_playing_in_strip(true),
                None => {}
            }
            true
        }
        Action::Left => {
            if g.get_now_playing_in_strip() {
                let c = g.get_now_playing_strip_focused();
                if c > 0 {
                    g.set_now_playing_strip_focused(c - 1);
                }
            } else {
                let c = g.get_now_playing_ctrl_focused();
                g.set_now_playing_ctrl_focused(np_step(c, -1, g.get_screensaver_enabled()));
            }
            true
        }
        Action::Right => {
            if g.get_now_playing_in_strip() {
                let c = g.get_now_playing_strip_focused();
                let max = g.get_queue_items().row_count() as i32 - 1;
                if c < max {
                    g.set_now_playing_strip_focused(c + 1);
                }
            } else {
                let c = g.get_now_playing_ctrl_focused();
                g.set_now_playing_ctrl_focused(np_step(c, 1, g.get_screensaver_enabled()));
            }
            true
        }
        Action::Confirm => {
            if g.get_now_playing_in_strip() {
                let c = g.get_now_playing_strip_focused();
                if let Some(row) = g.get_queue_items().row_data(c.max(0) as usize) {
                    g.invoke_queue_jump(row.index);
                }
            } else {
                match g.get_now_playing_ctrl_focused() {
                    0 => {
                        g.invoke_music_bar_open_album();
                        g.set_show_now_playing(false);
                    }
                    1 => g.invoke_queue_prev_track(),
                    2 => g.invoke_music_bar_play_pause(),
                    3 => g.invoke_queue_next_track(),
                    4 => g.invoke_toggle_shuffle(),
                    5 => g.invoke_cycle_repeat(),
                    6 => g.invoke_volume_down(),
                    8 => g.invoke_toggle_screensaver(),
                    _ => g.invoke_volume_up(),
                }
            }
            true
        }
        _ => true, // absorb all other keys while the screen is open
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_playing_controls_move_in_two_rows() {
        // Transport row: ⏮ ⏯ ⏭, stops at its ends.
        assert_eq!(np_step(2, 1, true), 3);
        assert_eq!(np_step(3, 1, true), 3);
        assert_eq!(np_step(1, -1, true), 1);
        // Second row: ⇌ ↻ 🔉 🔊 (☾) Open Album.
        assert_eq!(np_step(7, 1, true), 8);
        assert_eq!(np_step(7, 1, false), 0, "no ☾ without the screensaver");
        assert_eq!(np_step(0, 1, true), 0);
        assert_eq!(np_step(0, -1, true), 8);
        assert_eq!(np_step(4, -1, true), 4);
        // Down: transport → the control below; the second row → the strip.
        assert_eq!(np_down(2), Some(6));
        assert_eq!(np_down(0), None);
        assert_eq!(np_down(8), None);
    }

    /// Up Next (or a skip prompt) has the keys: Down brings the controls up without a bar ring, so
    /// only the prompt's button is lit; once it's gone, Down focuses ⏯ as usual.
    #[test]
    fn a_prompt_keeps_the_bar_unfocused() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = crate::AppState::get(&w);
        g.set_is_playing(true);
        g.set_controls_visible(true);
        g.set_show_next_ep_banner(true);
        dispatch_player(Action::Down, &w);
        assert_eq!(g.get_osd_focused(), -1);
        // A bar focus from before the banner showed isn't drawn while it's there.
        g.set_osd_focused(4);
        assert!(!g.invoke_osd_ring(4));
        g.set_show_next_ep_banner(false);
        assert!(g.invoke_osd_ring(4));
        g.set_osd_focused(-1);
        dispatch_player(Action::Down, &w);
        assert_eq!(g.get_osd_focused(), 2);
    }

    /// The Sync panel with the remote: Sync ▾ opens it on Sub −; Right/Down/Left/Up walk the four
    /// buttons; Enter presses the focused one and the panel stays open; Back closes it.
    #[test]
    fn sync_panel_works_with_the_remote() {
        use std::cell::Cell;
        use std::rc::Rc;
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = crate::AppState::get(&w);
        let pressed = Rc::new(Cell::new(""));
        let p = Rc::clone(&pressed);
        g.on_sub_delay_dec(move || p.set("sub-"));
        let p = Rc::clone(&pressed);
        g.on_sub_delay_inc(move || p.set("sub+"));
        let p = Rc::clone(&pressed);
        g.on_audio_delay_dec(move || p.set("audio-"));
        let p = Rc::clone(&pressed);
        g.on_audio_delay_inc(move || p.set("audio+"));
        g.set_is_playing(true);
        g.set_controls_visible(true);
        g.invoke_osd_press(11);
        assert_eq!(
            (g.get_player_open_panel(), g.get_player_panel_cursor()),
            (5, 0)
        );
        assert!(dispatch_player(Action::Confirm, &w));
        assert_eq!(pressed.get(), "sub-");
        assert_eq!(g.get_player_open_panel(), 5, "Enter keeps the panel open");
        dispatch_player(Action::SeekForward, &w);
        dispatch_player(Action::Down, &w);
        assert_eq!(g.get_player_panel_cursor(), 3);
        dispatch_player(Action::Confirm, &w);
        assert_eq!(pressed.get(), "audio+");
        dispatch_player(Action::SeekBackward, &w);
        dispatch_player(Action::Up, &w);
        assert_eq!(g.get_player_panel_cursor(), 0);
        assert_eq!(
            g.get_osd_focused(),
            11,
            "the bar's focus stays on Sync ▾ behind the panel"
        );
        dispatch_player(Action::Back, &w);
        assert_eq!(g.get_player_open_panel(), 0);
    }
}
