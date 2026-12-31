// ── fjord-app · ma_library/lyrics.rs ─────────────────────────────────────────
//   The lyrics of the song this Fjord plays from Music Assistant. The server looks for them in its
//   sources one after the other: between a hundredth of a second and half a minute.
//   Lyrics    whose they are and the lines, kept in VideoState (`ma.lyrics`)
//   follow    another song plays: the old ones go away, its own come when the server has them
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::time::Duration;

use fjord_music_assistant::items::{Kind, QueueItem};
use fjord_music_assistant::lyrics::Line;
use slint::Global;
use tracing::debug;

use super::queue::Video;
use super::{Ctx, ask};
use crate::AppState;
use crate::playback::{LyricLine, VideoState, show_lyrics};

/// A song that's skipped at once isn't worth the server's search.
const SETTLES: Duration = Duration::from_millis(1500);

#[derive(Default)]
pub(crate) struct Lyrics {
    /// The song in the queue they're for; the same one again after a jump in it.
    song: String,
    pub(crate) lines: Vec<LyricLine>,
}

/// As the screen wants them: 0 is no time, so a line right at the start is a hair later.
fn on_screen(lines: Vec<Line>) -> Vec<LyricLine> {
    let ms = |at: f64| ((at * 1000.0) as u64).max(1);
    lines
        .into_iter()
        .map(|l| (l.at.map_or(0, ms), l.text))
        .collect()
}

fn plays(vs: &VideoState, song: &str) -> bool {
    vs.ma.active() && vs.ma.lyrics.song == song
}

/// `playing` is the song in Fjord's queue there (UI thread, the video state locked).
pub(super) fn follow(
    ctx: &Ctx,
    video: &Video,
    vs: &mut VideoState,
    g: &AppState,
    playing: &QueueItem,
) {
    if vs.ma.lyrics.song == playing.id {
        return;
    }
    let song = playing.id.clone();
    vs.ma.lyrics = Lyrics {
        song: song.clone(),
        lines: Vec::new(),
    };
    show_lyrics(g, &[]);
    let media = playing.media.as_ref().filter(|m| m.kind == Kind::Track);
    let Some(address) = media.map(|m| m.uri.clone()) else {
        return;
    };
    g.set_lyrics_loading(true);
    let (video, video2, song2) = (Arc::clone(video), Arc::clone(video), song.clone());
    ask(
        ctx,
        move |account| async move {
            tokio::time::sleep(SETTLES).await;
            if !plays(&video2.lock().unwrap(), &song2) {
                return Ok(None);
            }
            account.client.lyrics(&address).await.map(Some)
        },
        move |w, answer| {
            let mut vs = video.lock().unwrap();
            if !plays(&vs, &song) {
                return;
            }
            // Why it failed is in the log (`ask`); for the person there are none.
            let lines = on_screen(answer.ok().flatten().unwrap_or_default());
            let timed = lines.iter().filter(|(at, _)| *at > 0).count();
            debug!(
                "music assistant lyrics: {} lines, {timed} timed",
                lines.len()
            );
            show_lyrics(&AppState::get(w), &lines);
            vs.ma.lyrics.lines = lines;
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::ComponentHandle;
    use std::sync::Mutex;

    #[test]
    fn lyrics_belong_to_the_song_that_plays() {
        i_slint_backend_testing::init_no_event_loop();
        let w = crate::MainWindow::new().unwrap();
        let g = AppState::get(&w);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let state = Arc::new(Mutex::new(crate::config::FjordState::new()));
        let ctx = Ctx::new(&state, &w.as_weak(), rt.handle());
        let video: Video = Arc::new(Mutex::new(VideoState::default()));
        let song = |id: &str, kind: Kind| QueueItem {
            id: id.into(),
            name: String::new(),
            duration: 0.0,
            cover: None,
            media: Some(fjord_music_assistant::items::Item {
                kind,
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut vs = video.lock().unwrap();
        follow(&ctx, &video, &mut vs, &g, &song("a", Kind::Track));
        assert!(g.get_lyrics_loading() && !g.get_lyrics_available());
        let line = |at, text: &str| Line {
            at,
            text: text.into(),
        };
        vs.ma.lyrics.lines = on_screen(vec![line(Some(0.0), "la"), line(None, "la la")]);
        assert_eq!(vs.ma.lyrics.lines, [(1, "la".into()), (0, "la la".into())]);
        show_lyrics(&g, &vs.ma.lyrics.lines);
        // The queue changed further down, or the server opened another stream after a jump.
        follow(&ctx, &video, &mut vs, &g, &song("a", Kind::Track));
        assert!(g.get_lyrics_available() && vs.ma.lyrics.lines.len() == 2);
        // A station isn't a song: nothing is looked for.
        follow(&ctx, &video, &mut vs, &g, &song("b", Kind::Radio));
        assert!(!g.get_lyrics_available() && !g.get_lyrics_loading());
        assert!(vs.ma.lyrics.lines.is_empty());
    }
}
