// ── fjord-app · ma_library/search.rs ─────────────────────────────────────────
//   The music in the sidebar's Search (crate::search): the person's own there, and what their services have
//   besides (find.rs).
//   ask       the words changed: the lists they're looked for in, and the services
//   rows      what was found, for Search's rows; the covers they still miss go to `pictures`
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;

use fjord_music_assistant::items::Kind;

use super::rows::{Card, Place, made};
use super::{Account, Ctx, covers, find, shelves};
use crate::AppState;
use crate::matching::{self, Query, Typos};
use crate::search::{ALBUMS, ARTISTS, PLAYLISTS, RADIO, Row, SONGS, models};

/// Of the services' in each row; the Music grid shows more, and more of the person's own.
const MOST_THEIRS: usize = 20;
const MOST_OWN: usize = 20;

const ROWS: [(Kind, usize); 5] = [
    (Kind::Track, SONGS),
    (Kind::Artist, ARTISTS),
    (Kind::Album, ALBUMS),
    (Kind::Playlist, PLAYLISTS),
    (Kind::Radio, RADIO),
];

/// UI thread, like everything here.
pub(crate) fn ask(ctx: &Ctx, account: &Arc<Account>, words: &str) {
    shelves::load_all(ctx, account);
    find::want(ctx, account, words);
}

/// Card id → cover.
pub(crate) type Wanted = Vec<(String, String)>;

pub(crate) fn rows(
    account: &Account,
    g: &AppState,
    query: &Query,
    mut found: find::Found,
    wanted: &mut Wanted,
) -> Vec<(usize, Row)> {
    let shown = models(g);
    let mut cards = |row: usize, cards: Vec<Card>| {
        let (cards, pictures) = made(account, &shown[row], cards, Place::Rows);
        wanted.extend(pictures);
        cards
    };
    ROWS.into_iter()
        .map(|(kind, row)| {
            let shelf = shelves::at(kind);
            let best = found.own[shelf].best(MOST_OWN);
            let (ranks, own): (Vec<u32>, Vec<Card>) =
                best.map(|(rank, card)| (rank, card.clone())).unzip();
            let mut theirs = std::mem::take(&mut found.theirs[shelf]);
            theirs.truncate(MOST_THEIRS);
            let fit = matching::ranks(query, &theirs, Typos::None);
            let row_of = Row {
                own: ranks.into_iter().zip(cards(row, own)).collect(),
                theirs_fit: fit.first().map(|(rank, _)| *rank),
                theirs: cards(row, theirs),
            };
            (row, row_of)
        })
        .collect()
}

pub(crate) fn pictures(ctx: &Ctx, account: &Arc<Account>, wanted: Wanted) {
    covers::fill_soon(ctx, account, wanted, Place::Rows);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// An account with some music, and an answer for "paper boat".
    pub(crate) fn account() -> Account {
        use super::super::find::tests::{answered, theirs};
        use super::super::shelves::tests::{card, fill};
        let account = super::super::find::tests::account(&[("spotify", true)]);
        let song = |title, known| card(Kind::Track, title, "Someone", known);
        let lamp = card(Kind::Album, "Lamp", "", "");
        fill(&account, vec![song("Paper Boat", "spotify/track/p"), lamp]);
        let found = ["p", "q"].into_iter().zip(["Paper Boat", "Boats of Paper"]);
        let found = found.map(|(id, title)| (Kind::Track, theirs(Kind::Track, title, id)));
        answered(&account, "paper boat", found.collect());
        account
    }
}
