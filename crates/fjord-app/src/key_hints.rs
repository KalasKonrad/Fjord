// ── fjord-app · key_hints.rs ─────────────────────────────────────────────────
//   Settings → Interface "Key hints" (per profile, default on): a small pill at the right end of
//   its own strip at the window's bottom (main.slint's KeyHintPill, AppState.hint-bar-h — no page
//   draws there) naming what the main buttons do where the cursor is — for people who don't use
//   Fjord every day.
//   InputKind       Remote | Keyboard | Pad — what the last key came from; the hints use that
//                   device's names. note_pad (gamepad.rs, every pad input) / pad_key (its key going
//                   through AppState.handle-key) / note_key (every key, keys::wire_key_dispatch):
//                   keys only a keyboard has (letters, Space, Tab, F-keys, Ctrl) → Keyboard; the
//                   ones a remote has too keep the current names (after the pad: Remote)
//   Place           what the cursor's place offers: Sidebar, Content (with or without Options),
//                   Popup, Select, or nothing (video, the on-screen keyboard, start-up, rebinding)
//                   — place_now from the raw-key tiers (tier_place: every tier named, tested) and
//                   active_mode
//   hints           (Place, InputKind, Keybindings) → [(key, label)] — the keyboard's and pad's
//                   names come from the bindings — unit-tested
//   refresh / wire_key_hints  AppState.key-hints: after every key, and every 250 ms for what the
//                   mouse and async work change
// ─────────────────────────────────────────────────────────────────────────────
use std::cell::{Cell, RefCell};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use slint::{ComponentHandle, Global, Model, ModelRc, Timer, TimerMode, VecModel};

use crate::config::FjordState;
use crate::keys::{
    Action, AppMode, Keybindings, RawKey, action_pad_labels, active_mode, key, key_display_name,
    open_raw_tier,
};
use crate::{AppState, KeyHint, MainWindow};

/// What the last key came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InputKind {
    /// A remote — or a keyboard used only with the keys a remote has too.
    Remote,
    Keyboard,
    Pad,
}

thread_local! {
    static INPUT: Cell<InputKind> = const { Cell::new(InputKind::Remote) };
    static PAD_KEY: Cell<bool> = const { Cell::new(false) };
    static TICK: RefCell<Option<Timer>> = const { RefCell::new(None) };
}

/// A game pad input: the hints name the pad's buttons from now on.
pub(crate) fn note_pad() {
    INPUT.with(|i| i.set(InputKind::Pad));
}

/// Runs `f` — the pad's key going through AppState.handle-key — so `note_key` leaves it to the pad.
pub(crate) fn pad_key<R>(f: impl FnOnce() -> R) -> R {
    PAD_KEY.with(|p| p.set(true));
    let r = f();
    PAD_KEY.with(|p| p.set(false));
    r
}

/// A key from Slint. A remote and a keyboard both arrive as keys (on Wayland nothing says which
/// device sent one), so it goes by the key: one only a keyboard has switches to the keyboard's
/// names; one a remote has too keeps the names shown, except that it ends the pad's.
pub(crate) fn note_key(key: &str, ctrl: bool) {
    if PAD_KEY.with(Cell::get) {
        return;
    }
    INPUT.with(|i| {
        let next = match (keyboard_only(key, ctrl), i.get()) {
            (true, _) => InputKind::Keyboard,
            (false, InputKind::Pad) => InputKind::Remote,
            (false, kind) => kind,
        };
        i.set(next);
    });
}

/// A key no remote sends: Ctrl+anything, a letter or punctuation, Space, Tab, an F-key. Digits,
/// arrows, Enter, Escape, Backspace, Delete, Home/End/Page keys and the rest are on remotes too.
fn keyboard_only(key: &str, ctrl: bool) -> bool {
    if ctrl {
        return true;
    }
    let mut chars = key.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return false;
    };
    match c {
        ' ' | '\t' => true,
        c if c.is_ascii_digit() => false,
        c if c.is_alphabetic() || c.is_ascii_punctuation() => true,
        // Slint's F1–F24 (i-slint-common key_codes.rs; F11 is keys::key::F11).
        '\u{F704}'..='\u{F71B}' => true,
        _ => false,
    }
}

/// What the cursor's place offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
    /// No pill.
    Nothing,
    /// The sidebar has the keys: Up/Down choose, OK opens.
    Sidebar,
    /// A page, row or grid; `options` when the focused thing has a context menu.
    Content { options: bool },
    /// A menu or panel over the page: Back closes it.
    Popup,
    /// A picker or confirm: only OK is sure to do something.
    Select,
}

/// The place for a raw-key tier (keys/tiers.rs), by its name — None for a name this doesn't know
/// (a test checks that every tier has one).
fn tier_place(tier: &str) -> Option<Place> {
    Some(match tier {
        // Their own keys are on screen (the keyboard, the bar's hint), or nothing can be done.
        "on-screen keyboard"
        | "rebind capture"
        | "quit from the startup gate"
        | "connecting"
        | "offline"
        | "loading"
        | "library sort-bar Tab" => Place::Nothing,
        "profile picker"
        | "account picker"
        | "sidebar profile menu"
        | "playlist picker"
        | "remember-login confirm"
        | "Sign Out confirm"
        | "Cancel Request confirm" => Place::Select,
        "login"
        | "Connect Seerr"
        | "Manage Profiles"
        | "Dashboard rows editor"
        | "Bonfire group"
        | "profile edit"
        | "library search"
        | "Browse All search"
        | "Discover search" => Place::Content { options: false },
        _ => return None,
    })
}

/// Where the cursor is, for the hints.
pub(crate) fn place_now(g: &AppState) -> Place {
    if !g.get_settings_key_hints() || g.get_is_playing() || g.get_screensaver_active() {
        return Place::Nothing;
    }
    // The tiers that own the keys whatever they are (an arrow stands for any key).
    let any = RawKey {
        key: key::UP,
        shift: false,
        ctrl: false,
    };
    if let Some((tier, _, _)) = open_raw_tier(g, &any) {
        return tier_place(tier).unwrap_or(Place::Content { options: false });
    }
    // A bottom bar (music bar, mini player) has the keys: OK presses its button.
    if g.get_bar_focus() {
        return Place::Select;
    }
    let sidebar = g.get_sidebar_kb_active();
    match active_mode(g) {
        AppMode::Player => Place::Nothing,
        AppMode::ContextMenu
        | AppMode::QueuePanel
        | AppMode::NowPlaying
        | AppMode::CalendarDayPopup => Place::Popup,
        AppMode::Dashboard
        | AppMode::Discover
        | AppMode::Settings
        | AppMode::Browse
        | AppMode::Library
            if sidebar =>
        {
            Place::Sidebar
        }
        AppMode::Library => Place::Content {
            options: !(g.get_library_header_focused()
                || g.get_library_sort_focused()
                || g.get_library_back_focused()
                || g.get_library_scrubber_focused()),
        },
        AppMode::Browse => Place::Content {
            options: g.get_current_item() >= 0,
        },
        AppMode::Dashboard
        | AppMode::Discover
        | AppMode::Person
        | AppMode::Season
        | AppMode::Series
        | AppMode::Detail
        | AppMode::Artist
        | AppMode::Collection
        | AppMode::Album => Place::Content { options: true },
        AppMode::Settings
        | AppMode::RequestOptions
        | AppMode::RequestDetail
        | AppMode::Calendar
        | AppMode::Blocklist
        | AppMode::BonfireAdmin => Place::Content { options: false },
    }
}

/// A button a hint names.
#[derive(Clone)]
enum Button {
    UpDown,
    Act(Action),
}

/// The hints for `place`, named for `input`: (the button's name, what it does). A button with no
/// binding for that device is left out.
pub(crate) fn hints(
    place: Place,
    input: InputKind,
    kb: &Keybindings,
) -> Vec<(String, &'static str)> {
    use Button::{Act, UpDown};
    let rows: &[(Button, &str)] = match place {
        Place::Nothing => &[],
        Place::Sidebar => &[(UpDown, "Choose"), (Act(Action::Confirm), "Open")],
        Place::Content { options: true } => &[
            (Act(Action::Confirm), "Select"),
            (Act(Action::OpenContextMenu), "Options"),
            (Act(Action::Back), "Go back"),
        ],
        Place::Content { options: false } => &[
            (Act(Action::Confirm), "Select"),
            (Act(Action::Back), "Go back"),
        ],
        Place::Popup => &[
            (Act(Action::Confirm), "Select"),
            (Act(Action::Back), "Close"),
        ],
        Place::Select => &[(Act(Action::Confirm), "Select")],
    };
    rows.iter()
        .filter_map(|(button, label)| Some((button_name(button.clone(), input, kb)?, *label)))
        .collect()
}

fn button_name(button: Button, input: InputKind, kb: &Keybindings) -> Option<String> {
    let action = match button {
        Button::UpDown => {
            return Some(
                if input == InputKind::Keyboard {
                    "↑↓"
                } else {
                    "▲▼"
                }
                .into(),
            );
        }
        Button::Act(action) => action,
    };
    match input {
        InputKind::Remote => Some(
            match action {
                Action::Confirm => "OK",
                Action::Back => "Back",
                _ => "Menu",
            }
            .into(),
        ),
        InputKind::Pad => match action {
            Action::Confirm => Some("A".into()),
            Action::Back => Some("B".into()),
            _ => action_pad_labels(&action, &kb.pad_normal)
                .split("  ")
                .next()
                .filter(|l| !l.is_empty())
                .map(str::to_string),
        },
        InputKind::Keyboard => keyboard_name(&action, kb),
    }
}

/// The shortest plain key bound to `action` ("Esc" over "Bksp", a letter in capitals); keys with
/// a modifier only when there's nothing else, and never a key Fjord has no name for.
fn keyboard_name(action: &Action, kb: &Keybindings) -> Option<String> {
    kb.normal
        .iter()
        .filter(|(_, a)| *a == action)
        .filter_map(|(combo, _)| {
            let name = key_display_name(&combo.key);
            let printable = name
                .chars()
                .all(|c| !c.is_control() && !('\u{E000}'..='\u{F8FF}').contains(&c));
            if !printable || name.trim().is_empty() {
                return None;
            }
            let name = if name.chars().count() == 1 {
                name.to_uppercase()
            } else {
                name
            };
            let mods = [
                (combo.ctrl, "Ctrl+"),
                (combo.alt, "Alt+"),
                (combo.shift, "Shift+"),
            ];
            let prefix: String = mods.iter().filter(|(on, _)| *on).map(|(_, p)| *p).collect();
            Some((!prefix.is_empty(), format!("{prefix}{name}")))
        })
        .min_by(|a, b| (a.0, a.1.len(), &a.1).cmp(&(b.0, b.1.len(), &b.1)))
        .map(|(_, name)| name)
}

/// Puts the hints for the cursor's place into AppState.key-hints (only when they changed).
pub(crate) fn refresh(w: &MainWindow, state: &Arc<Mutex<FjordState>>) {
    let g = AppState::get(w);
    let place = place_now(&g);
    let input = INPUT.with(Cell::get);
    let rows = if place == Place::Nothing {
        Vec::new()
    } else {
        let s = state.lock().unwrap();
        hints(place, input, &s.keybindings)
    };
    let current = g.get_key_hints();
    let same = current.row_count() == rows.len()
        && rows.iter().enumerate().all(|(i, (k, l))| {
            current
                .row_data(i)
                .is_some_and(|h| h.key.as_str() == k && h.label.as_str() == *l)
        });
    if !same {
        let model: Vec<KeyHint> = rows
            .into_iter()
            .map(|(k, l)| KeyHint {
                key: k.into(),
                label: l.into(),
            })
            .collect();
        g.set_key_hints(ModelRc::new(VecModel::from(model)));
    }
}

/// Keeps the hints current for what changes without a key (the mouse, pages opening when data
/// lands): every 250 ms. Keys refresh them at once (keys::wire_key_dispatch).
pub(crate) fn wire_key_hints(window: &MainWindow, state: &Arc<Mutex<FjordState>>) {
    let ww = window.as_weak();
    let state = Arc::clone(state);
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(250), move || {
        if let Some(w) = ww.upgrade() {
            refresh(&w, &state);
        }
    });
    TICK.with(|t| *t.borrow_mut() = Some(timer));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::RAW_TIERS;

    fn names(place: Place, input: InputKind) -> Vec<String> {
        let kb = crate::keys::default_keybindings();
        hints(place, input, &kb)
            .into_iter()
            .map(|(k, l)| format!("{k} {l}"))
            .collect()
    }

    /// Each device's names: the remote's own words, the keyboard's bound keys, the pad's buttons.
    #[test]
    fn the_hints_name_the_device_in_use() {
        let options = Place::Content { options: true };
        assert_eq!(
            names(options, InputKind::Remote),
            ["OK Select", "Menu Options", "Back Go back"]
        );
        assert_eq!(
            names(options, InputKind::Keyboard),
            ["Enter Select", "C Options", "Esc Go back"]
        );
        assert_eq!(
            names(options, InputKind::Pad),
            ["A Select", "X Options", "B Go back"]
        );
        assert_eq!(
            names(Place::Sidebar, InputKind::Remote),
            ["▲▼ Choose", "OK Open"]
        );
        assert_eq!(
            names(Place::Sidebar, InputKind::Keyboard),
            ["↑↓ Choose", "Enter Open"]
        );
        assert_eq!(
            names(Place::Popup, InputKind::Remote),
            ["OK Select", "Back Close"]
        );
        assert_eq!(names(Place::Select, InputKind::Pad), ["A Select"]);
        assert!(names(Place::Nothing, InputKind::Remote).is_empty());
    }

    /// A rebound key shows as bound; an action with no key for the device is left out.
    #[test]
    fn the_keyboard_and_pad_names_follow_the_bindings() {
        let mut kb = crate::keys::default_keybindings();
        kb.normal.retain(|_, a| *a != Action::OpenContextMenu);
        kb.pad_normal.retain(|_, a| *a != Action::OpenContextMenu);
        let options = Place::Content { options: true };
        assert_eq!(
            hints(options, InputKind::Keyboard, &kb).len(),
            2,
            "no context-menu key: no Options hint"
        );
        assert_eq!(hints(options, InputKind::Pad, &kb).len(), 2);
        kb.normal
            .insert(crate::keys::KeyCombo::plain("o"), Action::OpenContextMenu);
        assert!(hints(options, InputKind::Keyboard, &kb).contains(&("O".into(), "Options")));
    }

    /// Letters and the like mean a keyboard; arrows, OK, Back and digits could be a remote, and
    /// keep the names shown — except after the pad, which they end.
    #[test]
    fn the_last_key_decides_the_names() {
        let now = || INPUT.with(Cell::get);
        INPUT.with(|i| i.set(InputKind::Remote));
        note_key(key::DOWN, false);
        assert_eq!(now(), InputKind::Remote);
        note_key("c", false);
        assert_eq!(now(), InputKind::Keyboard);
        note_key(key::RETURN, false);
        assert_eq!(
            now(),
            InputKind::Keyboard,
            "Enter keeps the keyboard's names"
        );
        note_pad();
        pad_key(|| note_key(key::RETURN, false));
        assert_eq!(now(), InputKind::Pad, "the pad's own key");
        note_key(key::ESCAPE, false);
        assert_eq!(now(), InputKind::Remote);
        note_key("5", false);
        assert_eq!(now(), InputKind::Remote, "remotes have digits");
        note_key(key::F11, false);
        assert_eq!(now(), InputKind::Keyboard);
        INPUT.with(|i| i.set(InputKind::Remote));
        note_key(key::LEFT, true);
        assert_eq!(now(), InputKind::Keyboard, "Ctrl+anything");
    }

    /// Every raw-key tier has a place for the hints, so a new tier can't be forgotten here.
    #[test]
    fn every_raw_tier_has_a_place() {
        for (name, _, _) in RAW_TIERS {
            assert!(
                tier_place(name).is_some(),
                "keys/tiers.rs's {name:?} needs a hint place"
            );
        }
    }

    /// The real window: the sidebar, a dashboard's rows, a menu, video and the switch.
    #[test]
    fn the_place_follows_the_screen() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        w.show().unwrap();
        let g = AppState::get(&w);
        g.set_show_login(false);
        g.invoke_sidebar_open_nav(0);
        assert_eq!(place_now(&g), Place::Sidebar);
        g.set_focused_section(0);
        assert_eq!(place_now(&g), Place::Content { options: true });
        g.set_show_context_menu(true);
        assert_eq!(place_now(&g), Place::Popup);
        g.set_show_context_menu(false);
        g.invoke_sidebar_open_nav(10);
        g.set_settings_section("ui".into());
        assert_eq!(place_now(&g), Place::Content { options: false });
        g.set_is_playing(true);
        assert_eq!(place_now(&g), Place::Nothing);
        g.set_is_playing(false);
        g.set_show_onscreen_keyboard(true);
        assert_eq!(place_now(&g), Place::Nothing);
        g.set_show_onscreen_keyboard(false);
        g.set_settings_key_hints(false);
        assert_eq!(place_now(&g), Place::Nothing);
    }

    /// The hints' own strip: there while they're on, gone with the switch and during video.
    #[test]
    fn the_strip_is_there_only_with_the_hints() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        assert!(g.get_hint_bar_h() > 0.0);
        g.set_is_playing(true);
        assert_eq!(g.get_hint_bar_h(), 0.0);
        g.set_is_playing(false);
        g.set_settings_key_hints(false);
        assert_eq!(g.get_hint_bar_h(), 0.0);
    }
}
