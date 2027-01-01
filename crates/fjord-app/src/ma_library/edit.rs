// ── fjord-app · ma_library/edit.rs ───────────────────────────────────────────
//   Changes to a person's Music Assistant library.
//   favorite          ♥ on and off (the cards and the open page follow; put back when it fails)
//   open_picker / add_to / create_with   "Add to Playlist" with their own playlists: the ones songs can be
//                     added to, or a new one, which takes songs from every service
//   menu_rows / library   the options menu's rows only the server knows about: "Add to Library" / "Remove
//                     from Library" (`library`: what it does), and a station's Shuffle
//   can_remove        only what's in the library through a streaming service alone, never own files
//   remove_entry      a song out of the open playlist: off the list at once, back when the server refuses
// ─────────────────────────────────────────────────────────────────────────────
use fjord_music_assistant::api::{Listing, split_uri};
use fjord_music_assistant::items::{Item, Kind, Source};
use slint::{Global, Model, ModelRc, VecModel};
use tracing::warn;

use super::rows::Card;
use super::{Ctx, ask, item_id, pages, uri};
use crate::{AppState, CardItem, MainWindow, TrackItem, short_error, show_toast};

// ── favorite ──────────────────────────────────────────────────────────────────
pub(crate) fn favorite(ctx: &Ctx, address: &str, on: bool) {
    let (ctx2, address) = (ctx.clone(), address.to_string());
    let asked = address.clone();
    let in_lists = |ctx: &Ctx, id: &str, on| {
        if let Some(account) = ctx.account() {
            account.shelves.lock().unwrap().favorite(id, on);
        }
    };
    in_lists(ctx, &item_id(&address), on);
    ask(
        ctx,
        |account| async move {
            // As the server has it now: what a service lists may be in the library since.
            let item = account.client.item(&asked).await?;
            account.client.set_favorite(&item, on).await
        },
        move |w, done| {
            let on = match done {
                Ok(()) => on,
                Err(e) => {
                    warn!("music assistant favorite: {e:#}");
                    let text = format!("Couldn't update favorite — {}", short_error(&e));
                    show_toast(ctx2.window.clone(), text);
                    in_lists(&ctx2, &item_id(&address), !on);
                    !on
                }
            };
            show_favorite(w, &item_id(&address), on);
        },
    );
}

fn show_favorite(w: &MainWindow, id: &str, on: bool) {
    let g = AppState::get(w);
    crate::context_menu::update_card_in_all_models(w, id, None, Some(on));
    if g.get_album_id().as_str() == id {
        g.set_album_is_favorite(on);
    }
    if g.get_artist_id().as_str() == id {
        g.set_artist_is_favorite(on);
    }
    let songs = g.get_artist_tracks();
    for i in 0..songs.row_count() {
        if let Some(mut song) = songs.row_data(i).filter(|s| s.id.as_str() == id) {
            song.is_favorite = on;
            songs.set_row_data(i, song);
        }
    }
}

// ── the library ───────────────────────────────────────────────────────────────
/// Taking something out of the library takes it out at the services too. That's right for an album
/// or song saved at a streaming service; a playlist of the person's own would be deleted there, an
/// artist would take all their albums along, and own files are no business of this menu.
fn can_remove(item: &Item, sources: &[Source]) -> bool {
    let streaming = |domain: &String| {
        let known = sources.iter().find(|s| s.domain == *domain);
        known.is_some_and(|s| s.streaming)
    };
    let kind = match item.kind {
        Kind::Track | Kind::Album => true,
        Kind::Playlist => !item.editable,
        _ => false,
    };
    kind && item.in_library() && !item.services.is_empty() && item.services.iter().all(streaming)
}

/// What a service has can be added; what a source of own files has is in the library anyway, or will
/// be with the server's next look at it.
fn can_add(address: &str, sources: &[Source]) -> bool {
    let Some((provider, kind, _)) = split_uri(address) else {
        return false;
    };
    let domain = provider.split("--").next().unwrap_or(provider);
    let own_files = sources.iter().any(|s| s.domain == domain && !s.streaming);
    let kinds = [Kind::Track, Kind::Album, Kind::Artist, Kind::Playlist];
    provider != "library" && !own_files && kinds.contains(&kind)
}

/// The options menu opened on that thing: a row comes once it's known whether it's there (UI
/// thread).
pub(crate) fn menu_rows(ctx: &Ctx, g: &AppState, address: &str) {
    let Some(account) = ctx.account() else {
        return;
    };
    if can_add(address, &account.sources.lock().unwrap()) {
        g.set_context_menu_library(1);
        return;
    }
    let removable = [Kind::Track, Kind::Album, Kind::Playlist];
    let kind = match split_uri(address) {
        Some((_, Kind::Radio, _)) => Kind::Radio,
        Some(("library", kind, _)) if removable.contains(&kind) => kind,
        _ => return,
    };
    let (address, id) = (address.to_string(), item_id(address));
    ask(
        ctx,
        |account| async move {
            let item = account.client.item(&address).await?;
            Ok(match kind {
                Kind::Radio => item.has_songs,
                _ => can_remove(&item, &account.sources.lock().unwrap()),
            })
        },
        move |w, can| {
            let g = AppState::get(w);
            let open = g.get_show_context_menu() && g.get_context_menu_item_id().as_str() == id;
            if !open || !can.unwrap_or(false) {
                return;
            }
            if kind == Kind::Radio {
                tracing::debug!("music assistant: this station is a list of songs");
                g.set_context_menu_shuffle(true);
            } else {
                tracing::debug!("music assistant: this {kind:?} can leave the library");
                g.set_context_menu_library(2);
            }
        },
    );
}

pub(crate) fn library(ctx: &Ctx, address: &str, add: bool) {
    let address = address.to_string();
    let ctx2 = ctx.clone();
    ask(
        ctx,
        move |account| async move {
            if add {
                return account.client.add_to_library(&address).await;
            }
            // As the server has it now.
            let item = account.client.item(&address).await?;
            let can = can_remove(&item, &account.sources.lock().unwrap());
            anyhow::ensure!(can, "it isn't only from a streaming service");
            account.client.remove_from_library(&item).await
        },
        move |_, done| {
            let text = match (&done, add) {
                (Ok(()), true) => "Added to your library".into(),
                (Ok(()), false) => "Removed from your library".into(),
                (Err(e), _) => {
                    warn!("music assistant library: {e:#}");
                    let what = if add {
                        "add to your library"
                    } else {
                        "remove from your library"
                    };
                    format!("Couldn't {what} — {}", short_error(e))
                }
            };
            show_toast(ctx2.window.clone(), text);
            // The library's lists follow by themselves (Event), and what a search found with them.
        },
    );
}

// ── playlists ─────────────────────────────────────────────────────────────────
/// The picker is open already, without playlists: they come here.
pub(crate) fn open_picker(ctx: &Ctx) {
    let ctx2 = ctx.clone();
    ask(
        ctx,
        |account| async move {
            let all = Listing {
                favorites: false,
                sort: Some(("name", false)),
                limit: 500,
            };
            account.client.library(Kind::Playlist, all).await
        },
        move |w, playlists| {
            let g = AppState::get(w);
            let target = g.get_context_menu_item_id();
            if !g.get_show_playlist_picker() || uri(&target).is_none() {
                return;
            }
            match playlists {
                Ok(playlists) => {
                    let cards: Vec<CardItem> = playlists
                        .iter()
                        .filter(|p| p.editable)
                        .map(|p| {
                            let card = Card::new(p, &Default::default());
                            CardItem {
                                id: card.id.into(),
                                item_type: card.item_type.into(),
                                title: card.title.into(),
                                subtitle: card.subtitle.into(),
                                ..Default::default()
                            }
                        })
                        .collect();
                    if g.get_playlist_picker_cursor() == 0 && !g.get_playlist_picker_naming() {
                        g.set_playlist_picker_cursor(if cards.is_empty() { 0 } else { 1 });
                    }
                    g.set_playlist_picker_items(ModelRc::new(VecModel::from(cards)));
                }
                Err(e) => {
                    let text = format!("Couldn't load the playlists — {}", short_error(&e));
                    show_toast(ctx2.window, text);
                }
            }
        },
    );
}

/// `playlist`: its card's id.
pub(crate) fn add_to(ctx: &Ctx, playlist: &str, name: String, address: &str) {
    let Some(playlist) = uri(playlist).map(str::to_string) else {
        return;
    };
    let address = address.to_string();
    let done = format!("Added to {name}");
    change(
        ctx,
        |account| async move {
            let item = account.client.item(&playlist).await?;
            account.client.add_to_playlist(&item, &[address]).await
        },
        done,
        "add to playlist",
    );
}

pub(crate) fn create_with(ctx: &Ctx, name: String, address: &str) {
    let address = address.to_string();
    let done = format!("Created playlist {name}");
    change(
        ctx,
        |account| async move {
            let item = account.client.create_playlist(&name).await?;
            account.client.add_to_playlist(&item, &[address]).await
        },
        done,
        "create playlist",
    );
}

/// The rows and an open playlist follow by themselves: the server says when its library changed.
fn change<F>(
    ctx: &Ctx,
    request: impl FnOnce(std::sync::Arc<super::Account>) -> F,
    done: String,
    what: &'static str,
) where
    F: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let window = ctx.window.clone();
    ask(ctx, request, move |_, answer| {
        let text = match answer {
            Ok(()) => done,
            Err(e) => {
                warn!("music assistant: {what}: {e:#}");
                format!("Couldn't {what} — {}", short_error(&e))
            }
        };
        show_toast(window, text);
    });
}

/// Row `index` of the open playlist page.
pub(crate) fn remove_entry(ctx: &Ctx, g: &AppState, index: usize) {
    let page = g.get_album_id();
    let model = g.get_album_tracks();
    let (Some(playlist), Some(song)) = (uri(&page), model.row_data(index)) else {
        return;
    };
    let (Ok(position), Some(address)) = (song.entry_id.parse::<i32>(), uri(&song.id)) else {
        return;
    };
    let rows = without(model.iter().collect(), index);
    let last = rows.len().saturating_sub(1) as i32;
    g.set_album_tracks(ModelRc::new(VecModel::from(rows)));
    g.set_album_focused_track(g.get_album_focused_track().min(last));

    let (playlist, address) = (playlist.to_string(), address.to_string());
    let (ctx2, asked) = (ctx.clone(), playlist.clone());
    ask(
        ctx,
        |account| async move {
            let item: Item = account.client.item(&asked).await?;
            let client = &account.client;
            client.remove_from_playlist(&item, position, &address).await
        },
        move |_, removed| {
            if let Err(e) = removed {
                warn!("music assistant: remove from playlist: {e:#}");
                let text = format!("Couldn't remove from playlist — {}", short_error(&e));
                show_toast(ctx2.window.clone(), text);
                pages::reload(&ctx2, &playlist);
            }
        },
    );
}

/// The rows without that one; the ones after it move up, on the server too.
fn without(mut rows: Vec<TrackItem>, index: usize) -> Vec<TrackItem> {
    rows.remove(index);
    for (i, row) in rows.iter_mut().enumerate().skip(index) {
        row.track_number = i as i32 + 1;
        if let Ok(at) = row.entry_id.parse::<i32>() {
            row.entry_id = (at - 1).to_string().into();
        }
    }
    crate::album::place_tracks(&mut rows, &[]);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_streaming_services_things_leave_the_library() {
        let source = |domain: &str, streaming| Source {
            domain: domain.into(),
            available: true,
            streaming,
            songs: true,
        };
        let sources = [source("spotify", true), source("jellyfin", false)];
        let item = |kind, services: &[&str], editable| Item {
            kind,
            provider: "library".into(),
            services: services.iter().map(|s| s.to_string()).collect(),
            editable,
            ..Default::default()
        };
        let can = |item: &Item| can_remove(item, &sources);
        assert!(can(&item(Kind::Album, &["spotify"], false)));
        assert!(can(&item(Kind::Track, &["spotify"], false)));
        assert!(can(&item(Kind::Playlist, &["spotify"], false)));
        assert!(!can(&item(Kind::Playlist, &["spotify"], true)), "their own");
        assert!(!can(&item(Kind::Artist, &["spotify"], false)));
        assert!(!can(&item(Kind::Album, &["jellyfin"], false)));
        assert!(!can(&item(Kind::Album, &["spotify", "jellyfin"], false)));
        assert!(!can(&item(Kind::Album, &["builtin"], false)), "not known");
        assert!(!can(&item(Kind::Album, &[], false)));
        assert!(!can_remove(&item(Kind::Album, &["spotify"], false), &[]));

        let add = |address: &str| can_add(address, &sources);
        assert!(add("spotify--a1://album/x") && add("spotify--a1://artist/x"));
        assert!(!add("library://album/1") && !add("jellyfin--b2://album/x"));
        assert!(!add("spotify--a1://radio/x") && !add("nothing"));
    }

    #[test]
    fn songs_after_a_removed_one_move_up() {
        let rows = (1..=3)
            .map(|n| TrackItem {
                id: format!("ma:s://track/{n}").into(),
                track_number: n,
                entry_id: n.to_string().into(),
                ..Default::default()
            })
            .collect();
        let rows = without(rows, 1);
        let left: Vec<_> = rows
            .iter()
            .map(|r| (r.id.as_str(), r.track_number, r.entry_id.as_str()))
            .collect();
        assert_eq!(
            left,
            [("ma:s://track/1", 1, "1"), ("ma:s://track/3", 2, "2")]
        );
        assert_eq!(rows[1].row_y_px, 48.0);
    }
}
