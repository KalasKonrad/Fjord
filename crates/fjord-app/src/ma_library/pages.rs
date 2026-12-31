// ── fjord-app · ma_library/pages.rs ──────────────────────────────────────────
//   Music Assistant's albums, playlists and artists on the pages Jellyfin's have (album.slint, artist.slint).
//   open          by address (open_item.rs sends every "ma:" id here); a song opens its album, on that song
//   open_list     album / playlist: details and songs at once, the page shows when both are there
//   open_artist   albums (newest first) and songs
//   tracks        songs → rows, with where each is from (origin.rs) unless it's the same for a whole album
//   list_meta     the line under the title: year, number, length, where the list is from
//   changed / reload   the open playlist again (a song was added or taken out)
// ─────────────────────────────────────────────────────────────────────────────
use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result};
use fjord_music_assistant::api::split_uri;
use fjord_music_assistant::items::{Item, Kind};
use slint::{Global, Model, ModelRc, VecModel};
use tracing::debug;

use super::origin::Origins;
use super::rows::{Card, Place, card_items};
use super::{Account, Ctx, ask, covers, item_id, uri};
use crate::keys::StackScreen;
use crate::playback::fmt_secs;
use crate::{AppState, MainWindow, TrackItem, page_open, plural, short_error, show_toast};

/// A list keeps every row it has: one of thousands ("liked songs") would take seconds to build.
/// Playing it still plays all of it.
const MOST_SONGS: usize = 500;
const ARTIST_SONGS: usize = 50;
/// Of an artist without songs of their own: how many albums are asked for theirs.
const ARTIST_ALBUMS: usize = 10;

pub(crate) fn open(ctx: &Ctx, address: &str) {
    match split_uri(address).map(|(_, kind, _)| kind) {
        Some(Kind::Album) => open_list(ctx, address, false, None),
        Some(Kind::Playlist) => open_list(ctx, address, true, None),
        Some(Kind::Artist) => open_artist(ctx, address),
        Some(Kind::Track) => open_album_of(ctx, address),
        Some(Kind::Radio) => show_toast(ctx.window.clone(), "A station has no page".into()),
        _ => debug!("music assistant library: no page for that kind"),
    }
}

/// The album a song is on, with that song focused.
fn open_album_of(ctx: &Ctx, song: &str) {
    let (ctx2, song) = (ctx.clone(), song.to_string());
    let asked = song.clone();
    ask(
        ctx,
        |account| async move {
            let known = account.known(&asked).filter(|i| i.album.is_some());
            match known {
                Some(item) => Ok(item),
                None => account.client.item(&asked).await,
            }
        },
        move |_, item| match item {
            Ok(item) => match item.album {
                Some(album) => open_list(&ctx2, &album.uri, false, Some(item.uri)),
                None => show_toast(ctx2.window, "This song isn't on an album".into()),
            },
            Err(e) => failed(&ctx2, "the album", &e),
        },
    );
}

fn failed(ctx: &Ctx, what: &str, e: &anyhow::Error) {
    show_toast(
        ctx.window.clone(),
        format!("Couldn't load {what} — {}", short_error(e)),
    );
}

// ── tracks ────────────────────────────────────────────────────────────────────
/// `playlist`: numbered by place, songs of an editable one can be taken out (`entry_id`).
fn tracks(
    songs: &[Item],
    playlist: Option<&Item>,
    numbered: bool,
    origins: &Origins,
) -> Vec<TrackItem> {
    let removable = playlist.is_some_and(|p| p.editable);
    // An album from one place says so once, under its title.
    let mut labels = songs.iter().map(|s| origins.label(s));
    let first = labels.next();
    let named = !numbered || labels.any(|l| Some(l) != first);
    let mut rows: Vec<TrackItem> = songs
        .iter()
        .enumerate()
        .map(|(i, song)| TrackItem {
            id: item_id(&song.uri).into(),
            title: song.title().into(),
            artist: song.artist_names().into(),
            duration: match song.duration {
                d if d > 0.0 => fmt_secs(d),
                _ => "".into(),
            },
            track_number: match song.track {
                Some(n) if numbered => n,
                _ => i as i32 + 1,
            },
            is_favorite: song.favorite,
            quality: origins.song(song, named).into(),
            entry_id: match song.position {
                Some(at) if removable => at.to_string().into(),
                _ => "".into(),
            },
            album_id: song
                .album
                .as_ref()
                .map(|a| item_id(&a.uri).into())
                .unwrap_or_default(),
            ..Default::default()
        })
        .collect();
    let discs: Vec<u32> = if numbered {
        songs.iter().map(|s| s.disc.unwrap_or(1) as u32).collect()
    } else {
        Vec::new()
    };
    crate::album::place_tracks(&mut rows, &discs);
    rows
}

/// "2020 · 12 tracks · 45:23 · Spotify"
fn list_meta(year: Option<i32>, songs: &[Item], origin: String) -> String {
    let mut parts: Vec<String> = year.map(|y| y.to_string()).into_iter().collect();
    parts.push(plural(songs.len() as u64, "track", "tracks"));
    let secs: f64 = songs.iter().map(|s| s.duration).sum();
    if secs > 0.0 {
        parts.push(fmt_secs(secs).to_string());
    }
    parts.extend(Some(origin).filter(|o| !o.is_empty()));
    if songs.len() > MOST_SONGS {
        parts.push(format!("the first {MOST_SONGS} are listed"));
    }
    parts.join(" · ")
}

// ── album / playlist ──────────────────────────────────────────────────────────
struct List {
    item: Item,
    songs: Vec<Item>,
    cover: Option<covers::Pixels>,
}

async fn load_list(account: &Account, address: &str) -> Result<List> {
    let (item, songs) =
        tokio::try_join!(account.client.item(address), account.client.tracks(address))?;
    let cover = match &item.cover {
        Some(cover) => covers::get(account, cover).await,
        None => None,
    };
    Ok(List { item, songs, cover })
}

/// `song`: the one to put the focus on.
fn open_list(ctx: &Ctx, address: &str, is_playlist: bool, song: Option<String>) {
    let Some(w) = ctx.window.upgrade() else {
        return;
    };
    let Some(account) = ctx.account() else {
        return;
    };
    let g = AppState::get(&w);
    let ticket = page_open::begin(&g, StackScreen::Album, true);
    g.set_album_id(item_id(address).into());
    g.set_album_title("".into());
    g.set_album_is_playlist(is_playlist);
    g.set_album_artist("".into());
    g.set_album_meta("".into());
    g.set_album_overview("".into());
    g.set_album_has_poster(false);
    g.set_album_is_favorite(false);
    g.set_album_has_played(false);
    g.set_album_btn_focused(-1);
    g.set_album_overview_expanded(false);
    g.set_album_tracks(ModelRc::new(VecModel::default()));
    g.set_album_loaded(false);
    g.set_album_focused_track(0);
    g.set_album_back_focused(false);
    let generation = g.get_album_open_gen() + 1;
    g.set_album_open_gen(generation);

    let (ctx2, address) = (ctx.clone(), address.to_string());
    ask(
        ctx,
        |account| async move { load_list(&account, &address).await },
        move |w, list| {
            let g = AppState::get(w);
            if g.get_album_open_gen() != generation {
                return;
            }
            match list {
                Ok(list) => {
                    if !page_open::wanted(ticket) {
                        return;
                    }
                    show_list(&g, is_playlist, &list, &account.origins());
                    let at = song.and_then(|s| list.songs.iter().position(|i| i.uri == s));
                    let last = g.get_album_tracks().row_count().saturating_sub(1);
                    g.set_album_focused_track(at.unwrap_or(0).min(last) as i32);
                    g.set_album_back_focused(false);
                    g.set_app_content_loading(false);
                    crate::keys::open_screen(&g, StackScreen::Album);
                    w.invoke_grab_keyboard_focus();
                }
                Err(e) => {
                    if page_open::failed(&g, StackScreen::Album, ticket) {
                        let what = if is_playlist { "playlist" } else { "album" };
                        failed(&ctx2, what, &e);
                    }
                }
            }
        },
    );
}

fn show_list(g: &AppState, is_playlist: bool, list: &List, origins: &Origins) {
    let List { item, songs, cover } = list;
    g.set_album_title(item.title().into());
    g.set_album_artist(match (is_playlist, item.owner.as_str()) {
        (false, _) => item.artist_names().into(),
        (true, "") => "Playlist".into(),
        (true, owner) => format!("Playlist · {owner}").into(),
    });
    let year = item.year.filter(|_| !is_playlist);
    g.set_album_meta(list_meta(year, songs, origins.label(item)).into());
    g.set_album_overview(crate::strip_html_to_text(&item.description).into());
    g.set_album_is_favorite(item.favorite);
    if let Some(cover) = cover {
        g.set_album_poster(slint::Image::from_rgba8(cover.clone()));
        g.set_album_has_poster(true);
    }
    let shown = &songs[..songs.len().min(MOST_SONGS)];
    let rows = tracks(shown, is_playlist.then_some(item), !is_playlist, origins);
    g.set_album_tracks(ModelRc::new(VecModel::from(rows)));
    g.set_album_loaded(true);
}

/// The library changed: the open playlist may have other songs now (UI thread).
pub(super) fn changed(ctx: &Ctx, account: &Arc<Account>) {
    let open = |ctx: &Ctx| {
        let w = ctx.window.upgrade()?;
        let g = AppState::get(&w);
        let id = g.get_album_id();
        let playlist = g.get_show_album() && g.get_album_is_playlist();
        uri(&id).filter(|_| playlist).map(str::to_string)
    };
    if open(ctx).is_none() || account.page_old.swap(true, Ordering::SeqCst) {
        return;
    }
    let (ctx, account) = (ctx.clone(), Arc::clone(account));
    ctx.rt.clone().spawn(async move {
        tokio::time::sleep(super::rows::SETTLES).await;
        let _ = slint::invoke_from_event_loop(move || {
            account.page_old.store(false, Ordering::SeqCst);
            if super::is_current(&ctx.state, &account)
                && let Some(playlist) = open(&ctx)
            {
                reload(&ctx, &playlist);
            }
        });
    });
}

/// The open playlist's songs again: some were added or taken out.
pub(super) fn reload(ctx: &Ctx, playlist: &str) {
    let Some(account) = ctx.account() else {
        return;
    };
    let playlist = playlist.to_string();
    let asked = playlist.clone();
    ask(
        ctx,
        |account| async move { load_list(&account, &asked).await },
        move |w, list| {
            let g = AppState::get(w);
            if !g.get_show_album() || uri(&g.get_album_id()) != Some(playlist.as_str()) {
                return;
            }
            if let Ok(list) = list {
                show_list(&g, true, &list, &account.origins());
                let last = g.get_album_tracks().row_count().saturating_sub(1) as i32;
                g.set_album_focused_track(g.get_album_focused_track().min(last));
            }
        },
    );
}

// ── artist ────────────────────────────────────────────────────────────────────
struct Artist {
    item: Item,
    albums: Vec<Item>,
    songs: Vec<Item>,
    portrait: Option<covers::Pixels>,
}

async fn load_artist(account: &Account, address: &str) -> Result<Artist> {
    let client = &account.client;
    let (item, albums, songs) = tokio::join!(
        client.item(address),
        client.artist_albums(address),
        client.tracks(address)
    );
    let item = item.context("artist")?;
    let mut albums = albums.context("albums")?;
    albums.sort_by_key(|a| std::cmp::Reverse(a.year.unwrap_or(0)));
    let mut songs = songs.unwrap_or_default();
    // A service without them, or an artist who is only named on albums (shelves::with_album_artists).
    if songs.is_empty() {
        for album in albums.iter().take(ARTIST_ALBUMS) {
            songs.extend(client.tracks(&album.uri).await.unwrap_or_default());
            if songs.len() >= ARTIST_SONGS {
                break;
            }
        }
    }
    songs.truncate(ARTIST_SONGS);
    let portrait = match &item.cover {
        Some(cover) => covers::get(account, cover).await,
        None => None,
    };
    Ok(Artist {
        item,
        albums,
        songs,
        portrait,
    })
}

fn open_artist(ctx: &Ctx, address: &str) {
    let (Some(w), Some(account)) = (ctx.window.upgrade(), ctx.account()) else {
        return;
    };
    let g = AppState::get(&w);
    let ticket = page_open::begin(&g, StackScreen::Artist, true);
    g.set_artist_id(item_id(address).into());
    g.set_artist_title("".into());
    g.set_artist_overview("".into());
    g.set_artist_meta("".into());
    g.set_artist_has_portrait(false);
    g.set_artist_albums(ModelRc::new(VecModel::default()));
    g.set_artist_tracks(ModelRc::new(VecModel::default()));
    g.set_artist_in_tracks(false);
    g.set_artist_track_focused(0);
    g.set_artist_focused(0);
    g.set_artist_back_focused(false);
    g.set_artist_btn_focused(-1);
    g.set_artist_is_favorite(false);
    g.set_artist_overview_expanded(false);
    let generation = g.get_artist_open_gen() + 1;
    g.set_artist_open_gen(generation);

    let (ctx2, address) = (ctx.clone(), address.to_string());
    ask(
        ctx,
        |account| async move { load_artist(&account, &address).await },
        move |w, artist| {
            let g = AppState::get(w);
            if g.get_artist_open_gen() != generation {
                return;
            }
            let artist = match artist {
                Ok(artist) => artist,
                Err(e) => {
                    if page_open::failed(&g, StackScreen::Artist, ticket) {
                        failed(&ctx2, "artist", &e);
                    }
                    return;
                }
            };
            if page_open::wanted(ticket) {
                show_artist(&ctx2, &account, &g, artist);
                g.set_app_content_loading(false);
                crate::keys::open_screen(&g, StackScreen::Artist);
                w.invoke_grab_keyboard_focus();
            }
        },
    );
}

fn show_artist(ctx: &Ctx, account: &Arc<Account>, g: &AppState, artist: Artist) {
    account.remember(&artist.albums);
    g.set_artist_title(artist.item.title().into());
    g.set_artist_overview(crate::strip_html_to_text(&artist.item.description).into());
    g.set_artist_is_favorite(artist.item.favorite);
    g.set_artist_meta(crate::artist::artist_meta(artist.albums.len(), artist.songs.len()).into());
    if let Some(portrait) = artist.portrait {
        g.set_artist_portrait(slint::Image::from_rgba8(portrait));
        g.set_artist_has_portrait(true);
    }
    let origins = account.origins();
    // The page names the artist: an album's card says its year instead.
    let cards = artist
        .albums
        .iter()
        .map(|a| Card {
            subtitle: a.year.map(|y| y.to_string()).unwrap_or_default(),
            ..Card::new(a, &origins)
        })
        .collect();
    let model = card_items(ctx, account, &g.get_artist_albums(), cards, Place::Rows);
    g.set_artist_albums(model);
    g.set_artist_tracks(ModelRc::new(VecModel::from(tracks(
        &artist.songs,
        None,
        false,
        &origins,
    ))));
    g.set_artist_in_tracks(artist.albums.is_empty() && !artist.songs.is_empty());
}

/// What the open page shows, for `play`: the addresses of the artist page's songs.
pub(super) fn artist_songs(w: &MainWindow) -> Vec<String> {
    AppState::get(w)
        .get_artist_tracks()
        .iter()
        .filter_map(|t| uri(&t.id).map(str::to_string))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use fjord_music_assistant::items::Source;

    fn song(uri: &str, disc: i32, track: i32) -> Item {
        Item {
            uri: uri.into(),
            kind: Kind::Track,
            name: uri.into(),
            disc: Some(disc),
            track: Some(track),
            position: Some(7),
            duration: 60.0,
            ..Default::default()
        }
    }

    #[test]
    fn an_albums_songs_keep_their_numbers_a_playlists_their_place() {
        let songs = [song("s://track/a", 1, 4), song("s://track/b", 2, 1)];
        let o = Origins::default();
        let album = tracks(&songs, None, true, &o);
        assert_eq!((album[0].track_number, album[1].track_number), (4, 1));
        assert_eq!(album[0].disc_header.as_str(), "Disc 1");
        assert_eq!(album[1].disc_header.as_str(), "Disc 2");
        assert!(album[0].entry_id.is_empty());
        let mut playlist = Item::default();
        let rows = tracks(&songs, Some(&playlist), false, &o);
        assert_eq!((rows[0].track_number, rows[1].track_number), (1, 2));
        assert!(rows[1].disc_header.is_empty() && rows[1].entry_id.is_empty());
        // Songs can be taken out only where the server allows it, by their place there.
        playlist.editable = true;
        assert_eq!(tracks(&songs, Some(&playlist), false, &o)[1].entry_id, "7");
        assert_eq!(rows[0].id, "ma:s://track/a");
    }

    /// Each song of a playlist says where it's from, an album's only when they aren't all from one place.
    #[test]
    fn a_song_says_where_it_is_from() {
        let source = |domain: &str, streaming| Source {
            domain: domain.into(),
            streaming,
            songs: true,
            ..Default::default()
        };
        let o = Origins::new(&[source("jellyfin", false), source("spotify", true)]);
        let from = |domain: &str| Item {
            provider: "library".into(),
            services: vec![domain.into()],
            ..song("library://track/a", 1, 1)
        };
        let said = |songs: &[Item], album| -> Vec<String> {
            let rows = tracks(songs, None, album, &o);
            rows.iter().map(|r| r.quality.to_string()).collect()
        };
        let mixed = [from("jellyfin"), from("spotify")];
        assert_eq!(said(&mixed, false), ["Local", "Spotify"]);
        assert_eq!(said(&mixed, true), ["Local", "Spotify"]);
        assert_eq!(said(&vec![from("spotify"); 2], true), ["", ""]);
        assert_eq!(
            said(&vec![from("spotify"); 2], false),
            ["Spotify", "Spotify"]
        );
    }

    #[test]
    fn the_line_under_the_title() {
        let songs = vec![song("s://track/a", 1, 1); 2];
        let list_meta = |year, songs: &[Item]| super::list_meta(year, songs, String::new());
        assert_eq!(list_meta(Some(2020), &songs), "2020 · 2 tracks · 2:00");
        assert_eq!(
            super::list_meta(None, &songs, "Local".into()),
            "2 tracks · 2:00 · Local"
        );
        assert_eq!(list_meta(None, &[]), "0 tracks");
        let many = vec![Item::default(); MOST_SONGS + 1];
        assert_eq!(
            list_meta(None, &many),
            format!("501 tracks · the first {MOST_SONGS} are listed")
        );
    }
}
