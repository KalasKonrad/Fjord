// ── fjord-app · matching.rs ──────────────────────────────────────────────────
//   Which things a search's words mean, and which of them first: the library grids, and what Search finds
//   among the things Fjord has already.
//   fold      a text as it's compared: small letters without accents, words with one space between them
//   Query     the words of a search
//   Named     what a thing is known by: its title, who it's by and what it's on, its year
//   rank      how well a thing fits (0 = its title is just that); None = it doesn't. Every word has to be
//             somewhere, in any order: "song artist" finds the song
//   BEGINS    a rank up to it: what was typed is the title, or how it begins
//   Typos     words with a letter wrong, missing or swapped — asked for only when nothing fits without
//   ranks     the ones that fit and how well, best first
// ─────────────────────────────────────────────────────────────────────────────
use icu_normalizer::DecomposingNormalizerBorrowed;

use crate::CardItem;

// ── fold ──────────────────────────────────────────────────────────────────────
/// "Beyoncé – Déjà Vu" → "beyonce deja vu", "Don't" → "dont", "A & B" → "a and b". Appended to `out`.
pub(crate) fn fold(text: &str, out: &mut String) {
    let decomposed;
    let text = if text.is_ascii() {
        text
    } else {
        decomposed = DecomposingNormalizerBorrowed::new_nfkd().normalize(text);
        &*decomposed
    };
    let mut before = ' ';
    let mut chars = text.chars().peekable();
    let space = |out: &mut String| {
        if !out.is_empty() && !out.ends_with(' ') {
            out.push(' ');
        }
    };
    while let Some(c) = chars.next() {
        let inside = before.is_alphanumeric() && chars.peek().is_some_and(|n| n.is_alphanumeric());
        match c {
            'a'..='z' | '0'..='9' => out.push(c),
            'A'..='Z' => out.push(c.to_ascii_lowercase()),
            // Accents, on their own after the letter now.
            '\u{300}'..='\u{36f}' => continue,
            '\'' | '`' | '’' | '‘' | 'ʼ' | '´' => continue,
            '&' => {
                space(out);
                out.push_str("and ");
            }
            // P!nk, A$AP
            '!' if inside => out.push('i'),
            '$' if inside => out.push('s'),
            'ø' | 'Ø' => out.push('o'),
            'æ' | 'Æ' => out.push_str("ae"),
            'œ' | 'Œ' => out.push_str("oe"),
            'ß' => out.push_str("ss"),
            'ł' | 'Ł' => out.push('l'),
            'đ' | 'Đ' | 'ð' | 'Ð' => out.push('d'),
            'þ' | 'Þ' => out.push_str("th"),
            'ı' => out.push('i'),
            _ if c.is_alphanumeric() => out.extend(c.to_lowercase()),
            _ => space(out),
        }
        before = c;
    }
    if out.ends_with(' ') {
        out.pop();
    }
}

fn folded(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    fold(text, &mut out);
    out
}

/// Without "the", "a" or "an" before it, unless that's all there is.
fn bare(folded: &str) -> &str {
    ["the ", "a ", "an "]
        .iter()
        .find_map(|article| folded.strip_prefix(article))
        .unwrap_or(folded)
}

// ── Query ─────────────────────────────────────────────────────────────────────
#[derive(Clone, Debug, Default)]
pub(crate) struct Query {
    whole: String,
    words: Vec<Word>,
    /// Only signs ("+", "÷"): looked for as they are.
    signs: String,
}

#[derive(Clone, Debug)]
struct Word {
    text: String,
    letters: Vec<char>,
    /// As a year, if it can be one.
    year: Option<i32>,
}

impl Query {
    pub(crate) fn new(text: &str) -> Query {
        let whole = folded(text);
        let words = whole.split(' ').filter(|w| !w.is_empty()).map(|w| Word {
            text: w.into(),
            letters: w.chars().collect(),
            year: w.parse().ok().filter(|y| (1800..2200).contains(y)),
        });
        let words: Vec<Word> = words.collect();
        Query {
            signs: match words.is_empty() {
                true => text.trim().to_lowercase(),
                false => String::new(),
            },
            whole,
            words,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.words.is_empty() && self.signs.is_empty()
    }
}

/// What a thing is known by.
pub(crate) trait Named {
    fn title(&self) -> &str;
    /// Who it's by, what it's on.
    fn beside(&self) -> [&str; 2];
    /// 0 = not known.
    fn year(&self) -> i32;
}

impl Named for CardItem {
    fn title(&self) -> &str {
        &self.title
    }

    /// An album is found by its artist too, a song also by its album.
    fn beside(&self) -> [&str; 2] {
        match self.item_type.as_str() {
            "MusicAlbum" | "Audio" => [&self.subtitle, &self.album],
            _ => ["", ""],
        }
    }

    fn year(&self) -> i32 {
        self.year
    }
}

/// A film or show.
impl Named for fjord_api::models::MediaItem {
    fn title(&self) -> &str {
        &self.name
    }

    fn beside(&self) -> [&str; 2] {
        ["", ""]
    }

    fn year(&self) -> i32 {
        self.production_year.unwrap_or(0) as i32
    }
}

// ── rank ──────────────────────────────────────────────────────────────────────
pub(crate) const BEGINS: u32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Typos {
    None,
    Allowed,
}

/// How a word is in a text; the smaller the better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Found {
    Whole,
    /// A word begins with it.
    Begins,
    Inside,
    /// This many letters off.
    Off(u8),
}

/// `text` is folded.
fn find_word(word: &Word, text: &str, last: bool, typos: Typos) -> Option<Found> {
    let mut best: Option<Found> = None;
    let mut at = 0;
    for piece in text.split(' ') {
        let found = match piece.strip_prefix(word.text.as_str()) {
            Some("") => Some(Found::Whole),
            Some(_) => Some(Found::Begins),
            None if together(&word.text, &text[at..]) => Some(Found::Whole),
            None if piece.contains(&word.text) => Some(Found::Inside),
            None if typos == Typos::Allowed => off(&word.letters, piece, last).map(Found::Off),
            None => None,
        };
        best = match (best, found) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if best == Some(Found::Whole) {
            break;
        }
        at += piece.len() + 1;
    }
    best
}

/// "acdc" for "ac dc …": several words written as one.
fn together(word: &str, mut text: &str) -> bool {
    let mut rest = word;
    while !rest.is_empty() {
        let (piece, after) = text.split_once(' ').unwrap_or((text, ""));
        match rest.strip_prefix(piece) {
            Some(left) if !piece.is_empty() => rest = left,
            _ => return false,
        }
        text = after;
    }
    true
}

/// How many letters `word` is off from `text`, or from its beginning while it's being typed (`last`);
/// None = too many for its length.
fn off(word: &[char], text: &str, last: bool) -> Option<u8> {
    const LONGEST: usize = 24;
    let allowed = match word.len() {
        0..=3 => return None,
        4..=7 => 1,
        8..=LONGEST => 2,
        _ => return None,
    };
    let mut other = ['\0'; LONGEST];
    let mut n = 0;
    for c in text.chars() {
        if n == LONGEST {
            break;
        }
        other[n] = c;
        n += 1;
    }
    if n + allowed < word.len() || (!last && n > word.len() + allowed) {
        return None;
    }
    // While it's typed, only as much of the other word as this one could be.
    let other = &other[..n.min(word.len() + allowed)];
    let width = other.len() + 1;
    let mut rows = [[0u8; LONGEST + 1]; 3];
    for (i, cell) in rows[0].iter_mut().enumerate() {
        *cell = i as u8;
    }
    for (i, &a) in word.iter().enumerate() {
        let [before, above, row] = {
            let at = |back: usize| (i + 4 - back) % 3;
            [at(2), at(1), at(0)]
        };
        rows[row][0] = i as u8 + 1;
        for j in 1..width {
            let b = other[j - 1];
            let mut cost = (rows[above][j - 1] + u8::from(a != b))
                .min(rows[above][j] + 1)
                .min(rows[row][j - 1] + 1);
            // Two letters swapped are one slip.
            if i > 0 && j > 1 && a == other[j - 2] && word[i - 1] == b {
                cost = cost.min(rows[before][j - 2] + 1);
            }
            rows[row][j] = cost;
        }
        if rows[row][..width].iter().all(|c| *c as usize > allowed) {
            return None;
        }
    }
    let end = &rows[word.len() % 3][..width];
    let distance = if last {
        *end.iter().min()?
    } else {
        end[width - 1]
    };
    (distance as usize <= allowed).then_some(distance)
}

/// Reused for every thing.
#[derive(Default)]
struct Texts {
    title: String,
    beside: [String; 2],
}

fn rank_with(query: &Query, thing: &impl Named, typos: Typos, texts: &mut Texts) -> Option<u32> {
    if !query.signs.is_empty() {
        let title = thing.title().to_lowercase();
        return title.contains(&query.signs).then_some(0);
    }
    texts.title.clear();
    fold(thing.title(), &mut texts.title);
    let title = texts.title.as_str();
    if title == query.whole || bare(title) == bare(&query.whole) {
        return Some(0);
    }
    let begins = title.strip_prefix(query.whole.as_str());
    let begins = begins.or_else(|| bare(title).strip_prefix(query.whole.as_str()));
    match begins {
        Some(rest) if rest.starts_with(' ') => return Some(1),
        Some(_) => return Some(BEGINS),
        None => {}
    }
    for (text, beside) in texts.beside.iter_mut().zip(thing.beside()) {
        text.clear();
        fold(beside, text);
    }
    let (mut in_title, mut worst, mut years, mut off) = (0, Found::Whole, 0, 0);
    for (i, word) in query.words.iter().enumerate() {
        let last = i + 1 == query.words.len();
        let there = find_word(word, &texts.title, last, typos);
        let beside = texts.beside.iter().filter(|t| !t.is_empty());
        let beside = beside.filter_map(|t| find_word(word, t, last, typos)).min();
        let found = match (there, beside) {
            // Better beside the title than only somewhere inside a word of it.
            (Some(a), Some(b)) if b < a && a >= Found::Inside => b,
            (Some(a), _) => {
                in_title += 1;
                a
            }
            (None, Some(b)) => b,
            // "A Film 2001": only together with other words, or a number finds everything of a year.
            (None, None) if word.year == Some(thing.year()) && query.words.len() > 1 => {
                years += 1;
                Found::Whole
            }
            (None, None) => return None,
        };
        if let Found::Off(letters) = found {
            off += u32::from(letters);
        }
        worst = worst.max(found);
    }
    if years == query.words.len() {
        return None;
    }
    let place = match in_title {
        n if n == query.words.len() => 0,
        0 => 2,
        _ => 1,
    };
    Some(match worst {
        Found::Whole => 10 + 2 * place,
        Found::Begins => 11 + 2 * place,
        Found::Inside => 20 + place,
        Found::Off(_) => 30 + 10 * off + place,
    })
}

/// The ones that fit and how well, best first; as they came within a rank.
pub(crate) fn ranks<T: Named>(query: &Query, all: &[T], typos: Typos) -> Vec<(u32, usize)> {
    let mut texts = Texts::default();
    let fits = |(i, thing): (usize, &T)| Some((rank_with(query, thing, typos, &mut texts)?, i));
    let mut found: Vec<(u32, usize)> = all.iter().enumerate().filter_map(fits).collect();
    found.sort_by_key(|(rank, _)| *rank);
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The places of the ones that fit, best first; those with typos when there are no others.
    fn find<T: Named>(query: &Query, all: &[T]) -> Vec<usize> {
        let mut found = ranks(query, all, Typos::None);
        if found.is_empty() {
            found = ranks(query, all, Typos::Allowed);
        }
        found.into_iter().map(|(_, i)| i).collect()
    }

    struct Thing(&'static str, [&'static str; 2], i32);

    impl Named for Thing {
        fn title(&self) -> &str {
            self.0
        }
        fn beside(&self) -> [&str; 2] {
            self.1
        }
        fn year(&self) -> i32 {
            self.2
        }
    }

    fn titles(words: &str, titles: &[&'static str]) -> Vec<&'static str> {
        let all: Vec<_> = titles.iter().map(|t| Thing(t, [""; 2], 0)).collect();
        let found = find(&Query::new(words), &all);
        found.into_iter().map(|i| all[i].0).collect()
    }

    #[test]
    fn a_text_is_compared_without_what_nobody_types() {
        let is = |text: &str, wanted: &str| assert_eq!(folded(text), wanted, "{text}");
        is("Déjà Vu – Señor Åäö", "deja vu senor aao");
        is("Don't Won’t", "dont wont");
        is("Salt & Pepper", "salt and pepper");
        is("R&B", "r and b");
        is("  AC/DC: Live!  ", "ac dc live");
        is("P!nk, A$AP", "pink asap");
        is("Smørrebrød Straße Łódź Æon", "smorrebrod strasse lodz aeon");
        is("ЁЛКА", "елка");
        is("!!!", "");
    }

    #[test]
    fn the_best_comes_first() {
        let all = [
            "Another Lamp",
            "Lamplight",
            "The Lamp",
            "Blue Clamp",
            "Lamp of Winter",
            "Old Lamplight",
        ];
        assert_eq!(
            titles("lamp", &all),
            [
                "The Lamp",
                "Lamp of Winter",
                "Lamplight",
                "Another Lamp",
                "Old Lamplight",
                "Blue Clamp"
            ]
        );
        assert_eq!(titles("the lamp", &all)[0], "The Lamp");
        assert_eq!(titles("winter lamp", &all), ["Lamp of Winter"]);
        assert!(titles("winter door", &all).is_empty());
    }

    #[test]
    fn words_can_be_written_together_or_apart() {
        assert_eq!(titles("acdc", &["AC/DC Live"]), ["AC/DC Live"]);
        assert_eq!(titles("rem", &["R.E.M."]), ["R.E.M."]);
        assert_eq!(titles("silverroad", &["The Silver-Road"]).len(), 1);
        assert_eq!(titles("silver road", &["Silverroad"]).len(), 1);
        // Not any letters that happen to follow each other.
        assert!(titles("theme", &["The Memory"]).is_empty());
    }

    #[test]
    fn a_song_is_found_by_everything_about_it() {
        let all = [
            Thing("Paper Boat", ["The Harbors", "Quiet Water"], 2001),
            Thing("Harbor", ["Someone Else", "Harbor"], 2001),
            Thing("Lantern", ["The Harbors", "Quiet Water"], 1999),
        ];
        let found = |words: &str| find(&Query::new(words), &all);
        assert_eq!(found("boat harbors"), [0], "title and artist");
        assert_eq!(found("harbors quiet lantern"), [2]);
        // The title first, then everything by them.
        assert_eq!(found("harbor"), [1, 0, 2]);
        assert_eq!(found("quiet water"), [0, 2]);
        // A year helps to tell two apart, but doesn't find everything of it.
        assert_eq!(found("harbors 1999"), [2]);
        assert!(found("2001").is_empty());
    }

    #[test]
    fn a_slip_of_the_finger_is_forgiven() {
        let all = ["Hanging Garden", "Changing", "Winter Morning"];
        assert_eq!(titles("haning gar", &all), ["Hanging Garden"]);
        assert_eq!(titles("hnaging", &all)[0], "Hanging Garden");
        assert_eq!(titles("wintre", &all), ["Winter Morning"]);
        assert_eq!(titles("winter mornnig", &all), ["Winter Morning"]);
        // While it's typed: the word isn't finished yet.
        assert_eq!(titles("hangnig ga", &all), ["Hanging Garden"]);
        // Short words have to be right, and three letters off is another word.
        assert!(titles("wni", &all).is_empty());
        assert!(titles("wanderer", &all).is_empty());
        // Nothing like it is offered as long as something fits.
        assert_eq!(titles("changing", &all), ["Changing"]);
    }

    #[test]
    fn signs_alone_are_looked_for_as_they_are() {
        assert_eq!(titles("+", &["A + B", "A B", "+"]).len(), 2);
        assert!(Query::new("  ").is_empty());
        assert!(!Query::new("÷").is_empty());
    }

    #[test]
    fn letters_off() {
        let off = |a: &str, b: &str, last| super::off(&a.chars().collect::<Vec<_>>(), b, last);
        assert_eq!(off("garden", "garden", false), Some(0));
        assert_eq!(off("gardn", "garden", false), Some(1));
        assert_eq!(off("gadren", "garden", false), Some(1));
        assert_eq!(off("gard", "gardening", false), None);
        assert_eq!(off("gatd", "gardening", true), Some(1));
        assert_eq!(off("mountaim", "mountain", true), Some(1));
        assert_eq!(off("muontaim", "mountain", true), Some(2));
        assert_eq!(off("muotnaim", "mountain", true), None);
        assert_eq!(off("cat", "cut", true), None);
        let long = "a".repeat(40);
        assert_eq!(off(&long, &long, true), None);
        assert_eq!(off("aaaaaaaa", &long, true), Some(0));
    }
}
