// ── fjord-app · keys/library.rs ──────────────────────────────────────────────
//   dispatch_library   keyboard nav for the library grid (5 focus states: sidebar → grid → search →
//                      sort → back). While the cursor is on the grid's Library entry
//                      (library-sidebar-focused) Up/Down move the sidebar, Right/Enter go into the
//                      grid (the search field when it's empty), building a waiting grid first. Back, the Back button and Left at a
//                      row's start (not held) return to the sidebar; the grid stays shown. Enter on a
//                      card → open-detail (open_item.rs picks the page)
//   to_sidebar         the keys back to the grid's sidebar entry
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

// ── Library grid dispatch ─────────────────────────────────────────────────────

/// The keys back to the grid's Library entry in the sidebar; the grid stays shown and keeps its
/// cursor, search and sort for when Right/Enter go back in.
pub(crate) fn to_sidebar(g: &crate::AppState) {
    g.set_library_back_focused(false);
    g.set_library_header_focused(false);
    g.set_library_sort_focused(false);
    g.set_library_scrubber_focused(false);
    g.set_library_sidebar_focused(true);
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

    // ── Back button focused (top bar) ─────────────────────────────────────────
    if g.get_library_back_focused() {
        return match action {
            Action::Confirm | Action::Back => {
                to_sidebar(g);
                true
            }
            Action::Down => {
                g.set_library_back_focused(false);
                g.set_library_sort_focused(true);
                g.set_library_sort_cursor(sort_bar_init_cursor(g));
                true
            }
            Action::Up => false, // let focus_bar_on_up handle mini-player
            _ => true,
        };
    }

    // ── Sort bar navigation ───────────────────────────────────────────────────
    if g.get_library_sort_focused() {
        match action {
            Action::Left => {
                let c = g.get_library_sort_cursor();
                if c > 0 {
                    g.set_library_sort_cursor(c - 1);
                }
                return true;
            }
            Action::Right => {
                let c = g.get_library_sort_cursor();
                let nav = g.get_active_nav();
                // Music: cursor 0-2=view, 3-7=sort, 8=Favorites. Others: 0-4=sort, 5-6=filters or 0-4.
                let max = if nav == 4 {
                    8
                } else if g.get_library_has_filters() {
                    6
                } else {
                    4
                };
                if c < max {
                    g.set_library_sort_cursor(c + 1);
                } else if g.get_library_sort() == 0 && g.get_library_query().is_empty() {
                    // Right past last pill when sorted A-Z: enter the alphabet scrubber.
                    g.set_library_sort_focused(false);
                    g.set_library_scrubber_focused(true);
                    g.set_library_scrubber_cursor(0);
                }
                return true;
            }
            Action::Confirm => {
                let c = g.get_library_sort_cursor();
                let nav = g.get_active_nav();
                let sort = g.get_library_sort();
                let fw = g.get_library_filter_unwatched();
                let ff = g.get_library_filter_favorites();
                if nav == 4 {
                    // Music: 0=Artists, 1=Albums, 2=Playlists, 3-7=sort(c-3), 8=Favorites
                    match c {
                        0 => {
                            g.invoke_library_music_view_changed(0);
                            g.set_library_sort_focused(false);
                        }
                        1 => {
                            g.invoke_library_music_view_changed(1);
                            g.set_library_sort_focused(false);
                        }
                        2 => {
                            g.invoke_library_music_view_changed(2);
                            g.set_library_sort_focused(false);
                        }
                        3..=7 => {
                            g.invoke_library_sort_apply(c - 3, fw, ff);
                            g.set_library_sort_focused(false);
                        }
                        _ => g.invoke_library_sort_apply(sort, fw, !ff), // 8=Favorites, stays open
                    }
                } else {
                    match c {
                        0..=4 => {
                            g.invoke_library_sort_apply(c, fw, ff);
                            g.set_library_sort_focused(false);
                        }
                        5 => g.invoke_library_sort_apply(sort, !fw, ff),
                        _ => g.invoke_library_sort_apply(sort, fw, !ff),
                    }
                }
                return true;
            }
            Action::Back => {
                g.set_library_sort_focused(false);
                g.set_library_sort_cursor(sort_bar_init_cursor(g));
                return true;
            }
            Action::Up => {
                g.set_library_sort_focused(false);
                g.set_library_back_focused(true);
                return true;
            }
            Action::Down => {
                g.set_library_sort_focused(false);
                g.set_library_header_focused(true);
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
                let cols = g.get_library_cols();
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
            Action::Back | Action::Left => {
                g.set_library_scrubber_focused(false);
                g.set_library_sort_focused(true);
                g.set_library_sort_cursor(sort_bar_init_cursor(g));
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
            let cols = g.get_library_cols();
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
            let cols = g.get_library_cols();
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
            let cols = g.get_library_cols();
            if f >= cols {
                let nf = f - cols;
                g.set_library_focused(nf);
                g.set_library_focused_row(nf / cols);
            } else {
                g.set_library_header_focused(true);
            }
            true
        }
        Action::Down => {
            let f = g.get_library_focused();
            let cols = g.get_library_cols();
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
            let f = g.get_library_focused();
            if f < g.get_library_display().row_count() as i32 {
                let card = g.get_library_display().row_data(f as usize).unwrap();
                // The item's page by its type (open_item.rs) — a BoxSet opens the collection.
                g.invoke_open_detail(card.id, card.item_type);
            }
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
