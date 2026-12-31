// ── fjord-app · keys/page_header.rs ──────────────────────────────────────────
//   MusicPage           the album/playlist page and the artist page share one header — ← Back,
//                       then ▶ Play All, ⇌ Shuffle and ♥, then the bio (only when there is one),
//                       then the page's own list (tracks / album grid) — as one table of their
//                       AppState fields and actions
//   header_keys         keys while the header has the focus; None = the list has it (Left from
//                       ▶ → Back, Right/Down from Back → ▶)
//   list_up_to_header   Up from the list's first row: the bio, else ▶ Play All
// ─────────────────────────────────────────────────────────────────────────────
use super::Action;
use crate::AppState;

/// The header's buttons (album-btn-focused / artist-btn-focused); -1 = the list has the keys.
const PLAY: i32 = 0;
const SHUFFLE: i32 = 1;
const FAVORITE: i32 = 2;
const BIO: i32 = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MusicPage {
    Album,
    Artist,
}

impl MusicPage {
    fn back_focused(self, g: &AppState) -> bool {
        match self {
            MusicPage::Album => g.get_album_back_focused(),
            MusicPage::Artist => g.get_artist_back_focused(),
        }
    }

    fn set_back_focused(self, g: &AppState, on: bool) {
        match self {
            MusicPage::Album => g.set_album_back_focused(on),
            MusicPage::Artist => g.set_artist_back_focused(on),
        }
    }

    fn btn(self, g: &AppState) -> i32 {
        match self {
            MusicPage::Album => g.get_album_btn_focused(),
            MusicPage::Artist => g.get_artist_btn_focused(),
        }
    }

    fn set_btn(self, g: &AppState, btn: i32) {
        match self {
            MusicPage::Album => g.set_album_btn_focused(btn),
            MusicPage::Artist => g.set_artist_btn_focused(btn),
        }
    }

    fn has_bio(self, g: &AppState) -> bool {
        match self {
            MusicPage::Album => !g.get_album_overview().is_empty(),
            MusicPage::Artist => !g.get_artist_overview().is_empty(),
        }
    }

    fn toggle_bio(self, g: &AppState) {
        match self {
            MusicPage::Album => g.set_album_overview_expanded(!g.get_album_overview_expanded()),
            MusicPage::Artist => g.set_artist_overview_expanded(!g.get_artist_overview_expanded()),
        }
    }

    fn play_all(self, g: &AppState, shuffled: bool) {
        match self {
            MusicPage::Album => g.invoke_play_album_all(shuffled),
            MusicPage::Artist => g.invoke_play_artist_all(shuffled),
        }
    }

    fn toggle_fav(self, g: &AppState) {
        match self {
            MusicPage::Album => g.invoke_toggle_album_fav(),
            MusicPage::Artist => g.invoke_toggle_artist_fav(),
        }
    }

    fn close(self, g: &AppState) {
        match self {
            MusicPage::Album => g.set_show_album(false),
            MusicPage::Artist => g.invoke_close_artist(),
        }
    }

    /// Down out of the header into the list: the album starts at its first track; the artist
    /// grid keeps the card it had — or, with no albums, the artist's Tracks start at the first.
    fn enter_list(self, g: &AppState) {
        match self {
            MusicPage::Album => g.set_album_focused_track(0),
            MusicPage::Artist => {
                use slint::Model;
                if g.get_artist_albums().row_count() == 0 && g.get_artist_tracks().row_count() > 0 {
                    g.set_artist_in_tracks(true);
                    g.set_artist_track_focused(0);
                }
            }
        }
    }
}

/// The header's keys (← Back, the buttons, the bio). `None` while the list has the focus —
/// the page's own handler takes the key then.
pub(crate) fn header_keys(page: MusicPage, action: &Action, g: &AppState) -> Option<bool> {
    if page.back_focused(g) {
        return Some(match action {
            Action::Confirm | Action::Back => {
                page.close(g);
                true
            }
            // Right from Back → ▶, like Down (9b: no dead keys at the edges).
            Action::Down | Action::Right => {
                page.set_back_focused(g, false);
                page.set_btn(g, PLAY);
                true
            }
            Action::Up => false, // let focus_bar_on_up have it
            _ => true,
        });
    }
    let btn = page.btn(g);
    if btn < 0 {
        return None;
    }
    Some(match action {
        Action::Left => {
            match btn {
                SHUFFLE | FAVORITE => page.set_btn(g, btn - 1),
                // Left from ▶ → Back (like Series/Season — Back sits top-left).
                PLAY => {
                    page.set_btn(g, -1);
                    page.set_back_focused(g, true);
                }
                _ => {}
            }
            true
        }
        Action::Right => {
            if btn < FAVORITE {
                page.set_btn(g, btn + 1);
            }
            true
        }
        Action::Confirm => {
            match btn {
                PLAY => page.play_all(g, false),
                SHUFFLE => page.play_all(g, true),
                FAVORITE => page.toggle_fav(g),
                _ => page.toggle_bio(g),
            }
            true
        }
        Action::Up => {
            if btn == BIO {
                page.set_btn(g, PLAY);
            } else {
                page.set_btn(g, -1);
                page.set_back_focused(g, true);
            }
            true
        }
        Action::Down => {
            if btn != BIO && page.has_bio(g) {
                page.set_btn(g, BIO);
            } else {
                page.set_btn(g, -1);
                page.enter_list(g);
            }
            true
        }
        Action::Back => {
            page.set_btn(g, -1);
            page.close(g);
            true
        }
        _ => true,
    })
}

/// Up from the list's first row: the bio (it sits between the header and the list), else ▶ Play All.
pub(crate) fn list_up_to_header(page: MusicPage, g: &AppState) {
    page.set_btn(g, if page.has_bio(g) { BIO } else { PLAY });
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::Global;

    #[test]
    fn album_and_artist_headers_move_the_same_way() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = crate::AppState::get(&w);
        for page in [MusicPage::Album, MusicPage::Artist] {
            // Back → Down → ▶ → Right → ⇌ → Right → ♥ → Down: no bio → the list.
            page.set_back_focused(&g, true);
            assert_eq!(header_keys(page, &Action::Down, &g), Some(true));
            assert_eq!((page.back_focused(&g), page.btn(&g)), (false, 0));
            for at in [SHUFFLE, FAVORITE, FAVORITE] {
                header_keys(page, &Action::Right, &g);
                assert_eq!(page.btn(&g), at, "♥ is the last button");
            }
            header_keys(page, &Action::Left, &g);
            assert_eq!(page.btn(&g), SHUFFLE);
            header_keys(page, &Action::Down, &g);
            assert_eq!(page.btn(&g), -1);
            assert_eq!(
                header_keys(page, &Action::Down, &g),
                None,
                "the list has the keys"
            );
            // Up from the list's first row → ▶ (no bio); Up → Back.
            list_up_to_header(page, &g);
            assert_eq!(page.btn(&g), 0);
            header_keys(page, &Action::Up, &g);
            assert!(page.back_focused(&g));
            assert_eq!(
                header_keys(page, &Action::Up, &g),
                Some(false),
                "Up from Back: the bar"
            );
            page.set_back_focused(&g, false);
        }
        // With a bio: ▶ → Down → bio → Down → the list; the list's Up → the bio.
        g.set_album_overview("A bio".into());
        g.set_album_btn_focused(0);
        header_keys(MusicPage::Album, &Action::Down, &g);
        assert_eq!(g.get_album_btn_focused(), BIO);
        g.set_album_focused_track(5);
        header_keys(MusicPage::Album, &Action::Down, &g);
        assert_eq!(
            (g.get_album_btn_focused(), g.get_album_focused_track()),
            (-1, 0)
        );
        list_up_to_header(MusicPage::Album, &g);
        assert_eq!(g.get_album_btn_focused(), BIO);
    }
}
