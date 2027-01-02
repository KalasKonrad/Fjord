// ── fjord-app · keys/library.rs ──────────────────────────────────────────────
//   dispatch_library   keyboard nav for the library grid (5 focus states: sidebar, grid, the top line's
//                      pills and — right of them — its search field, the letter strip). Up from the grid
//                      goes to the pills; Right goes on pills → search → letters, Left back; Down goes into
//                      the grid, unless it's empty. While the cursor is on the grid's Library entry
//                      (library-sidebar-focused) Up/Down move the sidebar, Right/Enter go into the
//                      grid (the search field when it's empty), building a waiting grid first. Back and Left
//                      at a row's or the line's start (not held) return to the sidebar; the grid stays shown.
//                      Enter on a card → library-activate (browse.rs). The line's cursor counts the views
//                      (AppState.library-views), then — while library-sortable — the five sorts and the filters
//   to_sidebar         the keys back to the grid's sidebar entry
//   pills / has_letters  how many pills the line has; whether the letter strip is there
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

// ── Library grid dispatch ─────────────────────────────────────────────────────

/// The keys back to the grid's Library entry in the sidebar; the grid stays shown and keeps its
/// cursor, search and sort for when Right/Enter go back in.
pub(crate) fn to_sidebar(g: &crate::AppState) {
    g.set_library_header_focused(false);
    g.set_library_sort_focused(false);
    g.set_library_scrubber_focused(false);
    g.set_library_sidebar_focused(true);
}

/// How many pills the top line has: Music's views, the five sorts, the filters.
pub(crate) fn pills(g: &crate::AppState) -> i32 {
    let sorts = if !g.get_library_sortable() {
        0
    } else if g.get_active_nav() == 4 {
        5 + 1 // Favorites
    } else if g.get_library_has_filters() {
        5 + 2 // Unwatched, Favorites
    } else {
        5
    };
    g.get_library_views().row_count() as i32 + sorts
}

/// The letter strip at the grid's right is there only in alphabetical order, without a search.
pub(crate) fn has_letters(g: &crate::AppState) -> bool {
    g.get_library_sort() == 0 && g.get_library_query().is_empty()
}

pub(crate) fn dispatch_library(action: &Action, repeat: bool, g: &crate::AppState) -> bool {
    // ── The sidebar has the keys (the cursor is on the grid's Library entry) ──
    if g.get_library_sidebar_focused() {
        return match action {
            Action::Up => {
                crate::browse::sidebar_nav(g, -1);
                true
            }
            Action::Down => {
                crate::browse::sidebar_nav(g, 1);
                true
            }
            Action::Right | Action::Confirm => {
                // A grid still waiting to be built (the cursor just passed onto it) is built now.
                crate::browse::open_waiting_grid(g);
                g.set_library_sidebar_focused(false);
                // An empty grid (nothing loaded yet, or no match) has no card to land on.
                if g.get_library_display().row_count() == 0 {
                    g.set_library_header_focused(true);
                }
                true
            }
            Action::SearchJump => {
                crate::browse::open_waiting_grid(g);
                g.set_library_sidebar_focused(false);
                g.set_library_header_focused(true);
                true
            }
            // Back on the sidebar does nothing, as on a dashboard's entry.
            _ => false,
        };
    }

    // ── The pills in the top line; the search field is right of them ──────────
    if g.get_library_sort_focused() {
        match action {
            Action::Left => {
                let c = g.get_library_sort_cursor();
                if c > 0 {
                    g.set_library_sort_cursor(c - 1);
                } else if !repeat {
                    // The line's start: to the sidebar, as from a row's first card.
                    to_sidebar(g);
                }
                return true;
            }
            Action::Right => {
                let c = g.get_library_sort_cursor();
                if c + 1 < pills(g) {
                    g.set_library_sort_cursor(c + 1);
                } else {
                    g.set_library_sort_focused(false);
                    g.set_library_header_focused(true);
                }
                return true;
            }
            Action::Confirm => {
                let c = g.get_library_sort_cursor();
                let sort = g.get_library_sort();
                let fw = g.get_library_filter_unwatched();
                let ff = g.get_library_filter_favorites();
                let views = g.get_library_views();
                if let Some(view) = views.row_data(c as usize) {
                    g.invoke_library_music_view_changed(view.id);
                    g.set_library_sort_focused(false);
                    return true;
                }
                match c - views.row_count() as i32 {
                    s @ 0..=4 => {
                        g.invoke_library_sort_apply(s, fw, ff);
                        g.set_library_sort_focused(false);
                    }
                    // The filters stay open for the next one.
                    5 if g.get_active_nav() != 4 => g.invoke_library_sort_apply(sort, !fw, ff),
                    _ => g.invoke_library_sort_apply(sort, fw, !ff),
                }
                return true;
            }
            // Back to the grid; an empty one has nothing to go to.
            Action::Back => {
                if g.get_library_display().row_count() > 0 {
                    g.set_library_sort_focused(false);
                } else {
                    to_sidebar(g);
                }
                return true;
            }
            Action::Down => {
                if g.get_library_display().row_count() > 0 {
                    g.set_library_sort_focused(false);
                }
                return true;
            }
            _ => return false,
        }
    }

    // ── Alphabet scrubber navigation ─────────────────────────────────────────
    if g.get_library_scrubber_focused() {
        match action {
            Action::Up => {
                let c = g.get_library_scrubber_cursor();
                if c > 0 {
                    g.set_library_scrubber_cursor(c - 1);
                }
                return true;
            }
            Action::Down => {
                let c = g.get_library_scrubber_cursor();
                if c < 26 {
                    g.set_library_scrubber_cursor(c + 1);
                }
                return true;
            }
            Action::Confirm => {
                let c = g.get_library_scrubber_cursor();
                let cols = g.get_library_columns();
                let offsets = g.get_library_alpha_offsets();
                if let Some(flat_idx) = offsets.row_data(c as usize)
                    && flat_idx >= 0
                {
                    g.set_library_focused(flat_idx);
                    g.set_library_focused_row(flat_idx / cols);
                }
                g.set_library_scrubber_focused(false);
                return true;
            }
            // Back to the search field, where Right came from.
            Action::Back | Action::Left => {
                g.set_library_scrubber_focused(false);
                g.set_library_header_focused(true);
                return true;
            }
            _ => return true, // swallow all other keys while scrubber is focused
        }
    }

    match action {
        Action::Back => {
            to_sidebar(g);
            true
        }
        Action::Left => {
            let f = g.get_library_focused();
            let cols = g.get_library_columns();
            if f % cols > 0 {
                g.set_library_focused(f - 1); // within row — no scroll
            } else if !repeat {
                // A row's first card: to the sidebar, as from a dashboard's first card (a held Left
                // stops here instead of running on into the sidebar).
                to_sidebar(g);
            }
            true
        }
        Action::Right => {
            let f = g.get_library_focused();
            let cols = g.get_library_columns();
            let count = g.get_library_display().row_count() as i32;
            if f % cols < cols - 1 && f + 1 < count {
                g.set_library_focused(f + 1); // within row — no scroll
            } else if f + 1 < count {
                let nf = f + 1;
                g.set_library_focused(nf);
                g.set_library_focused_row(nf / cols); // wrap to next row — scroll
            }
            true
        }
        Action::Up => {
            let f = g.get_library_focused();
            let cols = g.get_library_columns();
            if f >= cols {
                let nf = f - cols;
                g.set_library_focused(nf);
                g.set_library_focused_row(nf / cols);
            } else {
                // The line above: on the sort in use (the search field is right of the pills).
                g.set_library_sort_focused(true);
                g.set_library_sort_cursor(sort_bar_init_cursor(g));
            }
            true
        }
        Action::Down => {
            let f = g.get_library_focused();
            let cols = g.get_library_columns();
            if f + cols < g.get_library_display().row_count() as i32 {
                let nf = f + cols;
                g.set_library_focused(nf);
                g.set_library_focused_row(nf / cols);
                true
            } else {
                false // at last row — let focus_bar_on_down handle it
            }
        }
        Action::Confirm => {
            g.invoke_library_activate(g.get_library_focused());
            true
        }
        Action::OpenContextMenu => {
            let f = g.get_library_focused();
            if f < g.get_library_display().row_count() as i32 {
                let card = g.get_library_display().row_data(f as usize).unwrap();
                g.set_context_menu_title(card.title.clone());
                g.invoke_open_context_menu(
                    card.id,
                    card.has_played,
                    card.is_favorite,
                    card.resume_pct,
                    card.item_type,
                    card.series_id,
                );
            }
            true
        }
        Action::SearchJump => {
            g.set_library_header_focused(true);
            g.set_library_focused(0);
            g.set_library_focused_row(0);
            true
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::{ComponentHandle, Global};

    /// A key as the app routes it (keys::handle_key without the raw tiers and the key lookup).
    fn press(w: &crate::MainWindow, action: Action) {
        let g = crate::AppState::get(w);
        match active_mode(&g) {
            AppMode::Library => {
                dispatch_library(&action, false, &g);
            }
            AppMode::Browse => {
                crate::browse::handle_key(&action, &g);
            }
            mode => {
                assert_eq!(mode, AppMode::Dashboard);
                dispatch_dashboard(&action, false, w);
            }
        }
    }

    /// The sidebar's groups with the remote: Home's dashboards, then Library's grids; a grid shows
    /// as the cursor lands on it and Right/Back/Left move between it and the sidebar; a dashboard's
    /// Enter goes into its rows, not the grid.
    #[test]
    fn the_sidebar_groups_work_with_the_remote() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        w.show().unwrap();
        let g = crate::AppState::get(&w);
        g.set_show_login(false);
        crate::browse::wire_grid_wait(&w);
        let at = |nav: i32, grid: bool| {
            assert_eq!(
                (g.get_active_nav(), g.get_show_library()),
                (nav, grid),
                "cursor position"
            );
        };

        press(&w, Action::Down);
        at(1, false);
        // Enter on a dashboard's entry: its rows, not the TV Shows grid any more.
        press(&w, Action::Confirm);
        at(1, false);
        g.set_focused_section(-1);
        for _ in 0..3 {
            press(&w, Action::Down);
        }
        at(4, false);

        // Down from Music: past Library's heading to its first grid; the sidebar keeps the keys.
        press(&w, Action::Down);
        at(1, true);
        assert!(g.get_library_sidebar_focused() && g.get_sidebar_kb_active());
        assert_eq!(active_mode(&g), AppMode::Library);

        // Right into the grid, Left at a row's start back to the sidebar, Enter in, Back out.
        let cards: Vec<crate::CardItem> = (0..3).map(|_| crate::CardItem::default()).collect();
        g.set_library_display(slint::ModelRc::new(slint::VecModel::from(cards)));
        press(&w, Action::Right);
        assert!(!g.get_library_sidebar_focused() && !g.get_sidebar_kb_active());
        assert!(!g.get_library_header_focused());
        press(&w, Action::Left);
        assert!(g.get_library_sidebar_focused());
        press(&w, Action::Confirm);
        assert!(!g.get_library_sidebar_focused());
        press(&w, Action::Back);
        assert!(g.get_library_sidebar_focused());
        at(1, true);
        // A held Left stops at the row's start.
        press(&w, Action::Right);
        assert!(dispatch_library(&Action::Left, true, &g));
        assert!(!g.get_library_sidebar_focused());
        press(&w, Action::Back);

        // On through the grids to Search; Up comes back to the last grid.
        for nav in 2..=4 {
            press(&w, Action::Down);
            at(nav, true);
        }
        press(&w, Action::Down);
        assert_eq!(g.get_active_nav(), 5);
        assert!(g.get_show_browse() && !g.get_show_library());
        press(&w, Action::Up);
        at(4, true);
        assert!(g.get_library_sidebar_focused());
        for nav in (1..=3).rev() {
            press(&w, Action::Up);
            at(nav, true);
        }
        // Up from the first grid: Music's dashboard (Library's heading isn't a stop of its own).
        press(&w, Action::Up);
        at(4, false);
        assert!(!g.get_library_sidebar_focused());

        // The mouse opens a grid through the same function: the same state. Its argument is the
        // Library entry (Collections is the third).
        g.invoke_sidebar_open_grid(2);
        at(3, true);
        assert_eq!(g.get_library_entry(), 2);
        assert!(g.get_library_sidebar_focused() && g.get_sidebar_kb_active());
        g.invoke_sidebar_open_nav(0);
        at(0, false);
        assert!(!g.get_library_sidebar_focused());
    }

    /// The line above the grid with the remote: pills, search field, letters, and back; Down goes
    /// into the grid only when it has something.
    #[test]
    fn the_line_above_the_grid() {
        use slint::platform::Key::{DownArrow, LeftArrow, RightArrow};
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        w.show().unwrap();
        let g = crate::AppState::get(&w);
        g.set_show_login(false);
        g.invoke_sidebar_open_grid(0);
        g.set_library_has_filters(true);
        g.set_library_sort(1);
        let cards = |n: usize| {
            let cards: Vec<crate::CardItem> = vec![crate::CardItem::default(); n];
            g.set_library_display(slint::ModelRc::new(slint::VecModel::from(cards)));
        };
        cards(3);
        // What has the keys: the sidebar, the pills, the search field, the letters, or the grid.
        let at = || {
            let flags = [
                (g.get_library_sidebar_focused(), "sidebar"),
                (g.get_library_sort_focused(), "pills"),
                (g.get_library_header_focused(), "search"),
                (g.get_library_scrubber_focused(), "letters"),
            ];
            let on: Vec<_> = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
            assert!(on.len() < 2, "two at once: {on:?}");
            on.first().copied().unwrap_or("grid")
        };
        let field = |key: slint::platform::Key| {
            handle_library_search(&slint::SharedString::from(key), false, &w);
        };

        press(&w, Action::Right);
        assert_eq!(at(), "grid");
        // Up: the sort in use.
        press(&w, Action::Up);
        assert_eq!((at(), g.get_library_sort_cursor()), ("pills", 1));
        // Right through the sorts and both filters, then the field.
        for _ in 0..5 {
            press(&w, Action::Right);
        }
        assert_eq!((at(), g.get_library_sort_cursor()), ("pills", 6));
        press(&w, Action::Right);
        assert_eq!(at(), "search");
        // No letters unless it's sorted by name.
        field(RightArrow);
        assert_eq!(at(), "search");
        g.set_library_sort(0);
        field(RightArrow);
        assert_eq!(at(), "letters");
        press(&w, Action::Left);
        assert_eq!(at(), "search");
        // Back to the last pill; the line's start leads to the sidebar, but not with Left held.
        field(LeftArrow);
        assert_eq!((at(), g.get_library_sort_cursor()), ("pills", 6));
        for _ in 0..9 {
            dispatch_library(&Action::Left, true, &g);
        }
        assert_eq!((at(), g.get_library_sort_cursor()), ("pills", 0));
        press(&w, Action::Left);
        assert_eq!(at(), "sidebar");

        // With words in the field Left and Right move the caret first, and there are no letters.
        press(&w, Action::Right);
        press(&w, Action::SearchJump);
        g.set_library_query("ab".into());
        g.set_library_query_cursor(1);
        field(LeftArrow);
        assert_eq!(at(), "search");
        for _ in 0..3 {
            field(RightArrow);
        }
        assert_eq!(at(), "search");
        field(DownArrow);
        assert_eq!(at(), "grid");

        // Nothing matches: Down stays on the line, Back goes to the sidebar.
        press(&w, Action::Up);
        cards(0);
        press(&w, Action::Down);
        assert_eq!(at(), "pills");
        press(&w, Action::Back);
        assert_eq!(at(), "sidebar");
        press(&w, Action::Right);
        assert_eq!(at(), "search");
        field(DownArrow);
        assert_eq!(at(), "search");
    }

    /// Tab lights the sort bar only once the grid has the keys, not from its sidebar entry.
    #[test]
    fn tab_waits_for_the_grid() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        w.show().unwrap();
        let g = crate::AppState::get(&w);
        g.set_show_login(false);
        g.invoke_sidebar_select_grid(0);
        let tab = crate::keys::RawKey {
            key: "\t",
            shift: false,
            ctrl: false,
        };
        let tier =
            |g: &crate::AppState| crate::keys::open_raw_tier(g, &tab).map(|(name, ..)| *name);
        assert!(g.get_library_sidebar_focused());
        assert_eq!(tier(&g), None);
        g.set_library_sidebar_focused(false);
        assert_eq!(tier(&g), Some("library sort-bar Tab"));
    }

    /// A grid the server has nothing for is empty, not the grid shown before it.
    #[test]
    fn an_empty_grid_shows_no_old_cards() {
        use crate::CardItem;
        use slint::{ModelRc, VecModel};
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = crate::AppState::get(&w);
        let card = CardItem {
            title: "a film".into(),
            ..Default::default()
        };
        g.set_all_movies(ModelRc::new(VecModel::from(vec![card])));
        g.invoke_sidebar_select_grid(1);
        crate::browse::refresh_library_display(&w);
        assert_eq!(g.get_library_display().row_count(), 1);
        g.invoke_sidebar_select_grid(2);
        crate::browse::refresh_library_display(&w);
        assert_eq!(g.get_library_display().row_count(), 0);
    }

    /// Quick steps over the Library's entries don't build each grid: the cursor's last stop is
    /// built once it rests there (or at once on Right), and stepping off the grids drops the wait.
    #[test]
    fn the_grids_wait_while_the_cursor_passes_over_them() {
        use std::{cell::RefCell, rc::Rc, time::Duration};
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        w.show().unwrap();
        let g = crate::AppState::get(&w);
        g.set_show_login(false);
        crate::browse::wire_grid_wait(&w);
        let opened = Rc::new(RefCell::new(Vec::new()));
        let o = Rc::clone(&opened);
        g.on_open_library(move |nav| o.borrow_mut().push(nav));
        let tick = |ms| i_slint_backend_testing::mock_elapsed_time(Duration::from_millis(ms));

        // From Music's dashboard, a single press: the grid is built at once.
        g.invoke_sidebar_open_nav(4);
        crate::browse::forget_last_step();
        press(&w, Action::Down);
        assert_eq!(*opened.borrow(), [1]);
        assert!(!g.get_library_waiting());

        // Quick presses: the grids passed over only wait; each step restarts the wait.
        press(&w, Action::Down);
        press(&w, Action::Down);
        assert_eq!((g.get_active_nav(), g.get_show_library()), (3, true));
        assert!(g.get_library_waiting() && g.get_library_sidebar_focused());
        tick(100);
        press(&w, Action::Down);
        tick(100);
        assert_eq!(*opened.borrow(), [1]);
        // The cursor rests on the last one: it's built.
        tick(100);
        assert_eq!(*opened.borrow(), [1, 4]);
        assert!(!g.get_library_waiting());

        // Right into a grid that still waits builds it first.
        press(&w, Action::Up);
        assert!(g.get_library_waiting());
        press(&w, Action::Right);
        assert_eq!(*opened.borrow(), [1, 4, 3]);
        assert!(!g.get_library_waiting() && !g.get_library_sidebar_focused());

        // Stepping on past the grids drops the wait: nothing more is built.
        to_sidebar(&g);
        press(&w, Action::Down);
        assert!(g.get_library_waiting());
        press(&w, Action::Down);
        assert_eq!(g.get_active_nav(), 5);
        assert!(!g.get_library_waiting());
        tick(300);
        assert_eq!(*opened.borrow(), [1, 4, 3]);
    }
}
