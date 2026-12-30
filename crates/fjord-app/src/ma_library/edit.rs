// ── fjord-app · ma_library/edit.rs ───────────────────────────────────────────
//   Changes to a person's Music Assistant library.
//   favorite          ♥ on and off (the cards and the open page follow; put back when it fails)
//   open_picker / add_to / create_with   "Add to Playlist" with their own playlists: the ones songs can be
//                     added to, or a new one, which takes songs from every service
//   remove_entry      a song out of the open playlist: off the list at once, back when the server refuses
// ─────────────────────────────────────────────────────────────────────────────
use fjord_music_assistant::api::Listing;
use fjord_music_assistant::items::{Item, Kind};
use slint::{Global, Model, ModelRc, VecModel};
use tracing::warn;

use super::rows::Card;
use super::{Ctx, ask, item_id, pages, uri};
use crate::{AppState, CardItem, MainWindow, TrackItem, short_error, show_toast};

// ── favorite ──────────────────────────────────────────────────────────────────
pub(crate) fn favorite(ctx: &Ctx, address: &str, on: bool) {
    let (ctx2, address) = (ctx.clone(), address.to_string());
    let asked = address.clone();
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
                    show_toast(ctx2.window, text);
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
                            let card = Card::new(p);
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
