// ── fjord-app · activity.rs ───────────────────────────────────────────────────
//   ActivityClock            lock-free, Clone-able "last user activity" timestamps — touch() by the
//                            key dispatch (keys::wire_key_dispatch) and the mouse tap below,
//                            touch_playback() by profile::wire_idle_lock_timer (while media plays);
//                            idle_for() for the idle lock, input_idle_for() (real input only) for
//                            the screensaver and the Now Playing auto-open (playback/timer.rs);
//                            pointer() = the last CursorMoved position (the screensaver re-sends it
//                            to Slint to hide the pointer)
//   FjordApplicationHandler  the one CustomApplicationHandler Slint allows (registered via
//                            slint::BackendSelector before MainWindow::new()), so it carries every
//                            concern needing that hook: (1) the mouse-activity tap — sees every
//                            raw CursorMoved/MouseInput/MouseWheel before Slint's hit-testing, so
//                            mouse activity over any element counts; (2) a one-time capture of the
//                            real wl_display/wl_surface once the winit Window exists, handed to
//                            hdr::spawn_worker and video_surface::set_wayland_handles; (3) the
//                            window-state log: fullscreen/maximized changes as winit reports them
//                            (KDE's configure), each saying whether Fjord asked for it; (4) the
//                            desktop's answer to web_browser.rs, which hands the focus over. Pure
//                            observation: always EventResult::Propagate.
//   set_fullscreen           every fullscreen change Fjord makes (toggle key/double-click, Launch
//                            fullscreen, Settings save): logs it and notes the request, so the
//                            window-state log can tell Fjord's changes from the desktop's
//   window_change_source     pure: "Fjord asked" / "not Fjord" for one window-state change (tested)
// ─────────────────────────────────────────────────────────────────────────────

use slint::winit_030::winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};
use slint::winit_030::{CustomApplicationHandler, EventResult, winit};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A fixed start `Instant` plus an `Arc<AtomicU64>` storing milliseconds-
/// since-start. Deliberately NOT part of `FjordState`/behind its `Mutex`:
/// the winit hook below fires on every raw `CursorMoved`, a high-frequency
/// event, and contending the whole app mutex for that on every pixel of
/// mouse movement would be wasteful and risks stalling unrelated UI-thread
/// work that also needs that lock. `Clone` is cheap (one `Arc` refcount
/// bump), so every consumer (the handler, `on_handle_key`,
/// `wire_idle_lock_timer`) just holds its own copy — never a channel, never
/// a second lock.
#[derive(Clone)]
pub(crate) struct ActivityClock {
    start: Instant,
    millis_since_start: Arc<AtomicU64>,
    /// The last real input only (keys, mouse) — `touch_playback` doesn't move it. The
    /// screensaver reads it: playback keeps the idle lock's clock fresh, but not this.
    input_millis_since_start: Arc<AtomicU64>,
    /// The pointer's last position over the window (physical px) from the same tap: two f32 bit
    /// patterns in one u64, u64::MAX = not seen yet. The screensaver re-sends it to Slint so the
    /// pointer's shape is looked at again without a real mouse event.
    pointer: Arc<AtomicU64>,
}

impl ActivityClock {
    /// Construct once, at the very top of `main()` — before
    /// `slint::BackendSelector::...select()` and before `MainWindow::new()`
    /// — so it can be cloned into the winit-level handler at select() time.
    pub(crate) fn new() -> Self {
        Self {
            start: Instant::now(),
            millis_since_start: Arc::new(AtomicU64::new(0)),
            input_millis_since_start: Arc::new(AtomicU64::new(0)),
            pointer: Arc::new(AtomicU64::new(u64::MAX)),
        }
    }

    fn now_ms(&self) -> u64 {
        self.start.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
    }

    /// Record "the user did something right now". Called from the winit-level
    /// mouse tap (CursorMoved/MouseInput/MouseWheel) and from `on_handle_key`
    /// on every keypress. Moves both readings.
    pub(crate) fn touch(&self) {
        let now = self.now_ms();
        self.millis_since_start.store(now, Ordering::Relaxed);
        self.input_millis_since_start.store(now, Ordering::Relaxed);
    }

    /// Record "media is playing" for the idle lock (`wire_idle_lock_timer`, see its doc comment
    /// for why that counts as activity) — not real input, so `input_idle_for` keeps counting.
    pub(crate) fn touch_playback(&self) {
        self.millis_since_start
            .store(self.now_ms(), Ordering::Relaxed);
    }

    /// Elapsed time since the last `touch()`/`touch_playback()` (or since construction) — the
    /// idle lock's measure.
    pub(crate) fn idle_for(&self) -> Duration {
        let last_ms = self.millis_since_start.load(Ordering::Relaxed);
        Duration::from_millis(self.now_ms().saturating_sub(last_ms))
    }

    /// Elapsed time since the last real input (`touch()`) — the screensaver's measure.
    pub(crate) fn input_idle_for(&self) -> Duration {
        let last_ms = self.input_millis_since_start.load(Ordering::Relaxed);
        Duration::from_millis(self.now_ms().saturating_sub(last_ms))
    }

    /// Records where the pointer is (physical px) — the tap's CursorMoved.
    pub(crate) fn note_pointer(&self, x: f64, y: f64) {
        let packed = (u64::from((x as f32).to_bits()) << 32) | u64::from((y as f32).to_bits());
        self.pointer.store(packed, Ordering::Relaxed);
    }

    /// The pointer's last position over the window (physical px); None before it ever moved.
    pub(crate) fn pointer(&self) -> Option<(f32, f32)> {
        let v = self.pointer.load(Ordering::Relaxed);
        (v != u64::MAX).then(|| (f32::from_bits((v >> 32) as u32), f32::from_bits(v as u32)))
    }
}

// ── window state ─────────────────────────────────────────────────────────────
/// Fjord's last fullscreen request: when, and on or off. Only the UI thread touches it (the
/// callers and the winit handler both run there); a Mutex because a static needs Sync.
static FULLSCREEN_ASKED: Mutex<Option<(Instant, bool)>> = Mutex::new(None);

/// How long after Fjord's request the compositor's answer still counts as that request's.
const FULLSCREEN_ANSWER_WINDOW: Duration = Duration::from_secs(3);

/// Every fullscreen change Fjord makes goes through here: it logs the change with its reason and
/// notes the request, so the window-state log in `FjordApplicationHandler` can tell it from one
/// the desktop made (2026-12-05: the HTPC's window left fullscreen mid-episode and the log
/// couldn't say why).
pub(crate) fn set_fullscreen(window: &slint::Window, on: bool, why: &str) {
    if window.is_fullscreen() != on {
        tracing::info!(
            "window: Fjord turns fullscreen {} ({why})",
            if on { "on" } else { "off" }
        );
    }
    if let Ok(mut asked) = FULLSCREEN_ASKED.lock() {
        *asked = Some((Instant::now(), on));
    }
    window.set_fullscreen(on);
}

/// Window state as (fullscreen, maximized).
type WindowState = (bool, bool);

fn describe_window_state((fullscreen, maximized): WindowState) -> &'static str {
    match (fullscreen, maximized) {
        (true, _) => "fullscreen",
        (false, true) => "maximized",
        (false, false) => "windowed",
    }
}

/// Who changed the window from `prev` to `now`: the first state is just "at start"; a fullscreen
/// change Fjord asked for (the same direction, within `FULLSCREEN_ANSWER_WINDOW`) is Fjord's;
/// anything else — including maximize, which Fjord never does — came from the desktop (a KDE
/// shortcut, the window menu, a window rule…).
fn window_change_source(
    prev: Option<WindowState>,
    now: WindowState,
    asked: Option<(Duration, bool)>,
) -> &'static str {
    let Some(prev) = prev else {
        return "at start";
    };
    let fjord_asked = asked.is_some_and(|(ago, on)| ago <= FULLSCREEN_ANSWER_WINDOW && on == now.0);
    if prev.0 != now.0 && fjord_asked {
        "as Fjord asked"
    } else if prev.0 == now.0 && fjord_asked {
        // Leaving fullscreen can land in maximized a moment later — still Fjord's request.
        "after Fjord's fullscreen change"
    } else {
        "not from Fjord — the desktop changed it"
    }
}

/// See this file's own header for the full rationale. Registered exactly
/// once, from `main()`, via `BackendSelector::with_winit_custom_application_handler`.
pub(crate) struct FjordApplicationHandler {
    pub(crate) clock: ActivityClock,
    /// Guards the one-time wl_display/wl_surface capture below. A plain bool: window_event takes
    /// `&mut self` and runs only on the winit event-loop thread.
    pub(crate) hdr_handles_captured: bool,
    /// The window state last logged; None until the first window event.
    pub(crate) window_state: Option<(bool, bool)>,
}

impl CustomApplicationHandler for FjordApplicationHandler {
    fn window_event(
        &mut self,
        _event_loop: &winit::event_loop::ActiveEventLoop,
        _window_id: winit::window::WindowId,
        winit_window: Option<&winit::window::Window>,
        _slint_window: Option<&slint::Window>,
        event: &winit::event::WindowEvent,
    ) -> EventResult {
        use winit::event::WindowEvent;
        if matches!(
            event,
            WindowEvent::CursorMoved { .. }
                | WindowEvent::MouseInput { .. }
                | WindowEvent::MouseWheel { .. }
        ) {
            self.clock.touch();
        }
        if let WindowEvent::CursorMoved { position, .. } = event {
            self.clock.note_pointer(position.x, position.y);
        }
        if let WindowEvent::ActivationTokenDone { token, .. } = event {
            crate::web_browser::focus_token(token);
        }

        // Fullscreen/maximized as the compositor last configured them. A state change resizes the
        // window or moves the focus, so those events are enough — not every frame's redraw.
        if matches!(
            event,
            WindowEvent::Resized(_)
                | WindowEvent::Focused(_)
                | WindowEvent::Occluded(_)
                | WindowEvent::ScaleFactorChanged { .. }
        ) && let Some(w) = winit_window
        {
            let now = (w.fullscreen().is_some(), w.is_maximized());
            if self.window_state != Some(now) {
                let asked = FULLSCREEN_ASKED
                    .lock()
                    .ok()
                    .and_then(|a| *a)
                    .map(|(at, on)| (at.elapsed(), on));
                let source = window_change_source(self.window_state, now, asked);
                let size = w.inner_size();
                tracing::info!(
                    "window: {} at {}x{} px — {source}",
                    describe_window_state(now),
                    size.width,
                    size.height
                );
                self.window_state = Some(now);
            }
        }

        // The real winit Window (and its wl_surface/wl_display) only exists once the event loop has
        // run past show()/run() (WinitWindowAdapter's ensure_window needs a live ActiveEventLoop) —
        // this is the first point it can be Some. Fires once per process.
        if !self.hdr_handles_captured
            && let Some(w) = winit_window
        {
            self.hdr_handles_captured = true;
            if let (Ok(dh), Ok(wh)) = (w.display_handle(), w.window_handle()) {
                if let (RawDisplayHandle::Wayland(wdh), RawWindowHandle::Wayland(wwh)) =
                    (dh.as_raw(), wh.as_raw())
                {
                    crate::hdr::spawn_worker(wdh.display, wwh.surface);
                    crate::video_surface::set_wayland_handles(wdh.display, wwh.surface);
                } else {
                    tracing::debug!(
                        "not running under Wayland — skipping HDR color-management worker"
                    );
                }
            } else {
                tracing::debug!(
                    "winit window handle unavailable on first window_event — skipping HDR color-management worker"
                );
            }
        }

        EventResult::Propagate
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn window_changes_say_whether_fjord_asked() {
        let fs = (true, false);
        let maxi = (false, true);
        let win = (false, false);
        let secs = Duration::from_secs;
        assert_eq!(window_change_source(None, fs, None), "at start");
        // F/F11: off, then KDE maximizes the window a moment later.
        assert_eq!(
            window_change_source(Some(fs), win, Some((secs(0), false))),
            "as Fjord asked"
        );
        assert_eq!(
            window_change_source(Some(win), maxi, Some((secs(1), false))),
            "after Fjord's fullscreen change"
        );
        assert_eq!(
            window_change_source(Some(win), fs, Some((secs(0), true))),
            "as Fjord asked"
        );
        // Dec 5: the window left fullscreen with no request from Fjord (or a stale one).
        let desktop = "not from Fjord — the desktop changed it";
        assert_eq!(window_change_source(Some(fs), win, None), desktop);
        assert_eq!(
            window_change_source(Some(fs), win, Some((secs(600), false))),
            desktop
        );
        // A request the other way round doesn't explain it either.
        assert_eq!(
            window_change_source(Some(fs), win, Some((secs(0), true))),
            desktop
        );
        assert_eq!(window_change_source(Some(win), maxi, None), desktop);
    }

    #[test]
    fn remembers_the_pointer() {
        let clock = ActivityClock::new();
        assert_eq!(clock.pointer(), None);
        clock.note_pointer(812.5, 64.0);
        assert_eq!(clock.pointer(), Some((812.5, 64.0)));
        clock.note_pointer(0.0, 1079.0);
        assert_eq!(clock.pointer(), Some((0.0, 1079.0)));
    }

    #[test]
    fn playback_keeps_the_idle_lock_clock_fresh_but_not_the_input_clock() {
        let clock = ActivityClock::new();
        std::thread::sleep(Duration::from_millis(30));
        clock.touch_playback();
        assert!(clock.idle_for() < Duration::from_millis(20));
        assert!(clock.input_idle_for() >= Duration::from_millis(30));
        clock.touch();
        assert!(clock.input_idle_for() < Duration::from_millis(20));
    }
}
