// ── fjord-app · playback/lyrics.rs ───────────────────────────────────────────
//   The lyrics of the song that plays, for the music bar's overlay and Now Playing.
//   LyricLine        (when it's sung, in ms; the words). 0 = no time is known
//   VideoState::lyric_lines   the playing song's: Jellyfin's, or Music Assistant's while its music plays
//   show_lyrics      puts them on the screen; none = the ♪ button and the overlay go away
//   spawn_lyrics     asks Jellyfin for a song's (10.9+), for the song that started then
//   active_line      the line that's sung at a position
// ─────────────────────────────────────────────────────────────────────────────
use super::*;

pub(crate) type LyricLine = (u64, String);

impl VideoState {
    pub(crate) fn lyric_lines(&self) -> &[LyricLine] {
        if self.ma.active() {
            &self.ma.lyrics.lines
        } else {
            &self.lyrics
        }
    }
}

/// UI thread.
pub(crate) fn show_lyrics(g: &AppState, lines: &[LyricLine]) {
    let entries = lines.iter().map(|(ms, text)| crate::LyricEntry {
        text: text.as_str().into(),
        start_ms: *ms as i32,
    });
    g.set_lyrics_lines(ModelRc::new(VecModel::from(entries.collect::<Vec<_>>())));
    g.set_lyrics_active_idx(-1);
    g.set_lyrics_loading(false);
    g.set_lyrics_available(!lines.is_empty());
    if lines.is_empty() {
        g.set_show_lyrics(false);
        // The ♪ button (slot 9) is gone: the keys can't stay on it.
        if g.get_music_bar_focused() == 9 {
            g.set_music_bar_focused(8);
        }
    }
}

/// `my_gen` is the playback they're for: another song by the time they come has its own.
pub(super) fn spawn_lyrics(
    client: Arc<JellyfinClient>,
    item_id: String,
    video: &Arc<Mutex<VideoState>>,
    window: &slint::Weak<MainWindow>,
    rt: &tokio::runtime::Handle,
    my_gen: u64,
) {
    let (video, window) = (Arc::clone(video), window.clone());
    rt.spawn(async move {
        let lines = match client.get_lyrics(&item_id).await {
            Ok(Some(lines)) => lines,
            Ok(None) => {
                debug!("no lyrics for {item_id} (not found or server too old)");
                return;
            }
            Err(e) => {
                debug!("lyrics fetch failed for {item_id}: {e:#}");
                return;
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            let mut vs = video.lock().unwrap();
            if vs.playback_generation != my_gen {
                return;
            }
            if let Some(w) = window.upgrade() {
                let g = AppState::get(&w);
                if g.get_is_audio_playing() {
                    show_lyrics(&g, &lines);
                }
            }
            vs.lyrics = lines;
        });
    });
}

/// The last line that has begun; -1 = none has, or the lines have no times.
pub(super) fn active_line(lines: &[LyricLine], position: f64) -> i32 {
    let ms = (position * 1000.0) as u64;
    lines
        .iter()
        .rposition(|(at, _)| *at > 0 && *at <= ms)
        .map_or(-1, |i| i as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_line_sung_now() {
        let lines = |at: &[u64]| at.iter().map(|ms| (*ms, "la".into())).collect::<Vec<_>>();
        let timed = lines(&[1000, 2500, 4000]);
        assert_eq!(active_line(&timed, 0.9), -1);
        assert_eq!(active_line(&timed, 1.0), 0);
        assert_eq!(active_line(&timed, 3.9), 1);
        assert_eq!(active_line(&timed, 300.0), 2);
        assert_eq!(active_line(&lines(&[0, 0]), 300.0), -1, "without times");
    }

    #[test]
    fn a_song_without_lyrics_has_no_button() {
        i_slint_backend_testing::init_no_event_loop();
        let w = MainWindow::new().unwrap();
        let g = AppState::get(&w);
        g.set_lyrics_loading(true);
        show_lyrics(&g, &[(1000, "la".into()), (2000, "la la".into())]);
        assert!(g.get_lyrics_available() && !g.get_lyrics_loading());
        g.set_show_lyrics(true);
        g.set_lyrics_active_idx(1);
        g.set_music_bar_focused(9);
        show_lyrics(&g, &[]);
        assert!(!g.get_lyrics_available() && !g.get_show_lyrics());
        assert_eq!(
            (g.get_lyrics_active_idx(), g.get_music_bar_focused()),
            (-1, 8)
        );
    }
}
