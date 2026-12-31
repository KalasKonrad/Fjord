// ── fjord-music-assistant · lyrics.rs ────────────────────────────────────────
//   A song's lyrics as the server gives them: [plain text, text with times (LRC)].
//   Line    one line, with the time it's sung at when that's known
//   read    the timed ones when there are any, else the plain ones
//   lrc     "[01:02.50]words": several times on a line, [offset:], word times inside a line
// ─────────────────────────────────────────────────────────────────────────────
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    /// Seconds from the song's start.
    pub at: Option<f64>,
    pub text: String,
}

pub(crate) fn read(answer: &Value) -> Vec<Line> {
    let text = |i: usize| answer.get(i).and_then(Value::as_str).unwrap_or("");
    let timed = lrc(text(1));
    if !timed.is_empty() {
        return timed;
    }
    let plain = text(0).trim();
    if plain.is_empty() {
        return Vec::new();
    }
    let line = |l: &str| Line {
        at: None,
        text: l.trim().into(),
    };
    plain.lines().map(line).collect()
}

/// "01:02.50" or "1:02" → 62.5
fn seconds(stamp: &str) -> Option<f64> {
    let (minutes, rest) = stamp.split_once(':')?;
    let minutes: u32 = minutes.trim().parse().ok()?;
    let rest: f64 = rest.trim().replace([':', ','], ".").parse().ok()?;
    (0.0..60.0)
        .contains(&rest)
        .then(|| f64::from(minutes) * 60.0 + rest)
}

/// The text without the times some have in front of every word: "<00:12.00>A <00:12.40>line".
fn without_word_times(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, after)) = rest.split_once('<') {
        out += before;
        match after.split_once('>') {
            Some((stamp, after)) if seconds(stamp).is_some() => rest = after,
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out += rest;
    out.trim().to_string()
}

fn lrc(text: &str) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut offset = 0.0;
    for line in text.lines() {
        let mut rest = line.trim();
        let mut times = Vec::new();
        while let Some((tag, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
            if let Some(at) = seconds(tag) {
                times.push(at);
            } else if let Some(ms) = tag.strip_prefix("offset:") {
                // Positive = the words come earlier.
                offset = ms.trim().parse::<f64>().unwrap_or(0.0) / 1000.0;
            } else if times.is_empty() && !tag.contains(':') {
                // "[Chorus]"
                break;
            }
            rest = after.trim_start();
        }
        let words = without_word_times(rest);
        lines.extend(times.into_iter().map(|at| (at, words.clone())));
    }
    lines.sort_by(|a, b| a.0.total_cmp(&b.0));
    lines
        .into_iter()
        .map(|(at, text)| Line {
            at: Some((at - offset).max(0.0)),
            text,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn timed(text: &str) -> Vec<(f64, String)> {
        let lines = read(&json!(["plain", text]));
        lines.into_iter().map(|l| (l.at.unwrap(), l.text)).collect()
    }

    #[test]
    fn lines_with_times() {
        let text =
            "[ar: An Artist]\n[length: 03:10]\n[00:12.50]A line\n[01:02]Another\n[00:20.00]\n";
        assert_eq!(
            timed(text),
            [
                (12.5, "A line".into()),
                (20.0, String::new()),
                (62.0, "Another".into())
            ]
        );
        // A chorus with all its times on one line; words with times of their own.
        assert_eq!(
            timed("[offset:+500]\n[00:10.00][00:30.00] <00:10.00>La <00:10.40>la\n"),
            [(9.5, "La la".into()), (29.5, "La la".into())]
        );
        assert_eq!(timed("[00:01.00]a < b")[0].1, "a < b");
    }

    #[test]
    fn plain_text_when_there_are_no_times() {
        let lines = read(&json!(["First\n\n[Chorus] Second ", null]));
        let texts: Vec<&str> = lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["First", "", "[Chorus] Second"]);
        assert!(lines.iter().all(|l| l.at.is_none()));
        assert!(read(&json!([null, null])).is_empty());
        assert!(read(&json!(["", "[ti: A Song]"])).is_empty());
        assert!(read(&Value::Null).is_empty());
    }
}
