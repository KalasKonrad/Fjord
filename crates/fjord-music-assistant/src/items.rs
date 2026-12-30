// ── fjord-music-assistant · items.rs ─────────────────────────────────────────
//   What the server's API answers with, read leniently: a field may be missing, null or of another
//   kind in another version, and one odd entry never costs the whole list.
//   Kind           track / album / artist / playlist (Other: radio, podcasts … — left out here)
//   Item / items   one thing of the library or a service; `short` ones (an artist in a song, what was
//                  played last) have just the name, address and picture
//   SearchResults  songs, artists, albums and playlists
//   Player         one player, with the addresses that tell which one is Fjord (has_mac, has_ip)
//   Queue / QueueItem  what a player plays and what comes next
// ─────────────────────────────────────────────────────────────────────────────
use serde_json::Value;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    Track,
    Album,
    Artist,
    Playlist,
    #[default]
    Other,
}

impl Kind {
    pub fn parse(s: &str) -> Kind {
        match s {
            "track" => Kind::Track,
            "album" => Kind::Album,
            "artist" => Kind::Artist,
            "playlist" => Kind::Playlist,
            _ => Kind::Other,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Kind::Track => "track",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Playlist => "playlist",
            Kind::Other => "unknown",
        }
    }

    pub(crate) fn plural(self) -> &'static str {
        match self {
            Kind::Track => "tracks",
            Kind::Album => "albums",
            Kind::Artist => "artists",
            Kind::Playlist => "playlists",
            Kind::Other => "unknown",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub id: String,
    /// "library", or the service it comes from.
    pub provider: String,
    pub uri: String,
    pub kind: Kind,
    pub name: String,
    /// "Remastered", "Live" …
    pub version: String,
    pub favorite: bool,
    /// The picture's id for `Client::cover`.
    pub cover: Option<String>,
    pub artists: Vec<Item>,
    pub album: Option<Box<Item>>,
    pub year: Option<i32>,
    /// Seconds.
    pub duration: f64,
    pub disc: Option<i32>,
    pub track: Option<i32>,
    /// In a playlist's list: its place there, from 1.
    pub position: Option<i32>,
    pub owner: String,
    /// A playlist songs can be added to and taken out of.
    pub editable: bool,
    pub description: String,
    /// False when no service can play it right now.
    pub available: bool,
}

/// A text field; "" when it's missing or something else.
fn text(v: &Value, key: &str) -> String {
    match v.get(key) {
        Some(Value::String(s)) => s.trim().to_string(),
        Some(Value::Number(n)) => n.to_string(),
        _ => String::new(),
    }
}

fn number(v: &Value, key: &str) -> Option<f64> {
    v.get(key)?.as_f64().filter(|n| n.is_finite())
}

/// A whole number above zero ("disc 0" and "year 0" mean it isn't known).
fn count(v: &Value, key: &str) -> Option<i32> {
    number(v, key).filter(|n| *n >= 1.0).map(|n| n as i32)
}

fn flag(v: &Value, key: &str) -> Option<bool> {
    v.get(key)?.as_bool()
}

/// The proxy id of an image entry.
fn proxy_id(image: &Value) -> Option<String> {
    let id = text(image, "proxy_id");
    crate::api::is_cover_id(&id).then_some(id)
}

impl Item {
    /// None for something without an address: nothing can be done with it.
    pub fn parse(v: &Value) -> Option<Item> {
        let uri = text(v, "uri");
        let (provider, kind, id) = crate::api::split_uri(&uri)?;
        let images = v.pointer("/metadata/images").and_then(Value::as_array);
        let own = v.get("image").and_then(proxy_id).or_else(|| {
            let images = images?;
            images
                .iter()
                .find(|i| text(i, "type") == "thumb")
                .and_then(proxy_id)
                .or_else(|| images.iter().find_map(proxy_id))
        });
        let album = v.get("album").and_then(Item::parse).map(Box::new);
        Some(Item {
            id: Some(text(v, "item_id"))
                .filter(|s| !s.is_empty())
                .unwrap_or(id.into()),
            provider: provider.into(),
            kind,
            name: text(v, "name"),
            version: text(v, "version"),
            favorite: flag(v, "favorite").unwrap_or(false),
            cover: own.or_else(|| album.as_ref()?.cover.clone()),
            artists: v.get("artists").map(items).unwrap_or_default(),
            album,
            year: count(v, "year"),
            duration: number(v, "duration").unwrap_or(0.0).max(0.0),
            disc: count(v, "disc_number"),
            track: count(v, "track_number"),
            position: count(v, "position"),
            owner: text(v, "owner"),
            editable: flag(v, "is_editable").unwrap_or(false),
            description: v
                .get("metadata")
                .map(|m| text(m, "description"))
                .unwrap_or_default(),
            available: flag(v, "available").unwrap_or(true),
            uri,
        })
    }

    /// "A Song (Live)"
    pub fn title(&self) -> String {
        if self.version.is_empty() || self.name.contains(&self.version) {
            self.name.clone()
        } else {
            format!("{} ({})", self.name, self.version)
        }
    }

    /// "An Artist, Another"
    pub fn artist_names(&self) -> String {
        let names: Vec<&str> = self.artists.iter().map(|a| a.name.as_str()).collect();
        names.join(", ")
    }
}

/// The readable entries of a list the server sent.
pub(crate) fn items(v: &Value) -> Vec<Item> {
    v.as_array()
        .map(|l| l.iter().filter_map(Item::parse).collect())
        .unwrap_or_default()
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SearchResults {
    pub tracks: Vec<Item>,
    pub artists: Vec<Item>,
    pub albums: Vec<Item>,
    pub playlists: Vec<Item>,
}

impl SearchResults {
    pub(crate) fn parse(v: &Value) -> SearchResults {
        let list = |key: &str| v.get(key).map(items).unwrap_or_default();
        SearchResults {
            tracks: list("tracks"),
            artists: list("artists"),
            albums: list("albums"),
            playlists: list("playlists"),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.artists.is_empty()
            && self.albums.is_empty()
            && self.playlists.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Player {
    /// Its queue has the same id.
    pub id: String,
    pub name: String,
    pub available: bool,
    macs: Vec<String>,
    ips: Vec<String>,
}

impl Player {
    pub(crate) fn parse(v: &Value) -> Option<Player> {
        let id = text(v, "player_id");
        let known = v.pointer("/device_info/identifiers");
        // {"mac_address": "…"}, or a list under it.
        let all = |key: &str| -> Vec<String> {
            match known.and_then(|k| k.get(key)) {
                Some(Value::String(s)) => vec![s.to_ascii_lowercase()],
                Some(Value::Array(l)) => l
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_ascii_lowercase)
                    .collect(),
                _ => Vec::new(),
            }
        };
        (!id.is_empty()).then(|| Player {
            name: text(v, "display_name"),
            available: flag(v, "available").unwrap_or(false),
            macs: all("mac_address"),
            ips: all("ip_address"),
            id,
        })
    }

    /// Whether this is the player a Fjord with `mac` (Squeezelite) shows up as: by its id, or — when
    /// the server put a player of its own around it — by the address that one lists.
    pub fn has_mac(&self, mac: &[u8; 6]) -> bool {
        let mac = crate::slimproto::mac_text(mac);
        self.id.eq_ignore_ascii_case(&mac) || self.macs.contains(&mac)
    }

    /// The same for MPD, whose players the server knows by address only.
    pub fn has_ip(&self, ip: &str) -> bool {
        self.ips.iter().any(|i| i == ip)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Queue {
    pub id: String,
    /// How many songs there are, played ones too.
    pub len: u32,
    /// The playing (or last played) one's place.
    pub current: Option<u32>,
    /// Up to this place the songs can't be moved or removed: played, playing or handed over.
    pub locked: Option<u32>,
    /// The player plays this queue (or has paused it), not somebody else's.
    pub live: bool,
    pub current_item: Option<QueueItem>,
}

fn place(v: &Value, key: &str) -> Option<u32> {
    number(v, key).filter(|n| *n >= 0.0).map(|n| n as u32)
}

impl Queue {
    pub(crate) fn parse(v: &Value) -> Option<Queue> {
        let id = text(v, "queue_id");
        (!id.is_empty()).then(|| Queue {
            len: number(v, "items").unwrap_or(0.0) as u32,
            current: place(v, "current_index"),
            locked: place(v, "last_locked_index"),
            live: matches!(text(v, "state").as_str(), "playing" | "paused")
                && v.get("active").and_then(Value::as_bool).unwrap_or(true),
            current_item: v.get("current_item").and_then(QueueItem::parse),
            id,
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueItem {
    pub id: String,
    /// "An Artist - A Song"
    pub name: String,
    pub duration: f64,
    pub cover: Option<String>,
    pub media: Option<Item>,
}

impl QueueItem {
    pub(crate) fn parse(v: &Value) -> Option<QueueItem> {
        let id = text(v, "queue_item_id");
        let media = v.get("media_item").and_then(Item::parse);
        (!id.is_empty()).then(|| QueueItem {
            name: text(v, "name"),
            duration: number(v, "duration").unwrap_or(0.0).max(0.0),
            cover: v
                .get("image")
                .and_then(proxy_id)
                .or_else(|| media.as_ref()?.cover.clone()),
            media,
            id,
        })
    }

    /// The song and who it's by.
    pub fn title_and_artist(&self) -> (String, String) {
        match &self.media {
            Some(m) => (m.title(), m.artist_names()),
            None => match self.name.split_once(" - ") {
                Some((artist, title)) => (title.into(), artist.into()),
                None => (self.name.clone(), String::new()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn an_item_reads_what_is_there() {
        let cover = "0a".repeat(32);
        let song = Item::parse(&json!({
            "item_id": "10", "provider": "library", "uri": "library://track/10",
            "media_type": "track", "name": "A Song", "version": "Live", "favorite": null,
            "duration": 21, "disc_number": 0, "track_number": 3,
            "metadata": { "images": null, "description": null },
            "artists": [
                { "item_id": "3", "uri": "library://artist/3", "name": "An Artist" },
                { "item_id": "4", "uri": "library://artist/4", "name": "Another" }
            ],
            "album": { "item_id": "5", "uri": "library://album/5", "name": "An Album", "year": 2001,
                       "image": { "type": "thumb", "path": "x", "proxy_id": cover } }
        }))
        .unwrap();
        assert_eq!(song.title(), "A Song (Live)");
        assert_eq!(song.artist_names(), "An Artist, Another");
        assert_eq!(song.kind, Kind::Track);
        assert_eq!((song.disc, song.track), (None, Some(3)));
        assert_eq!(song.duration, 21.0);
        assert!(!song.favorite && song.available);
        assert_eq!(song.cover.as_ref(), Some(&cover), "the album's picture");
        assert_eq!(song.album.unwrap().year, Some(2001));
    }

    #[test]
    fn one_odd_entry_never_costs_the_list() {
        let list = json!([
            null, 5, {}, { "uri": 3 }, { "uri": "nothing" },
            { "uri": "library://album/1", "name": null, "artists": "x", "year": "2001",
              "metadata": { "images": [ { "type": "thumb", "proxy_id": "../../etc" } ] } },
        ]);
        let got = items(&list);
        assert_eq!(got.len(), 1);
        assert_eq!((got[0].id.as_str(), got[0].cover.as_ref()), ("1", None));
        assert!(items(&json!({ "a": 1 })).is_empty());
        assert!(SearchResults::parse(&Value::Null).is_empty());
    }

    #[test]
    fn a_thumb_is_the_cover_before_other_pictures() {
        let (a, b) = ("0a".repeat(32), "0b".repeat(32));
        let v = json!({ "uri": "library://artist/1", "metadata": { "images": [
            { "type": "fanart", "proxy_id": a }, { "type": "thumb", "proxy_id": b } ] } });
        assert_eq!(Item::parse(&v).unwrap().cover, Some(b));
    }

    #[test]
    fn fjord_finds_itself_among_the_players() {
        let mac = [2, 0, 0, 0, 0, 0xab];
        let direct = Player::parse(&json!({ "player_id": "02:00:00:00:00:AB" })).unwrap();
        let wrapped = Player::parse(&json!({
            "player_id": "up0200", "display_name": "Fjord", "available": true,
            "device_info": { "identifiers": { "mac_address": "02:00:00:00:00:ab",
                                              "ip_address": "192.0.2.7" } }
        }))
        .unwrap();
        let other = Player::parse(&json!({ "player_id": "x", "device_info": null })).unwrap();
        assert!(direct.has_mac(&mac) && wrapped.has_mac(&mac) && !other.has_mac(&mac));
        assert!(wrapped.has_ip("192.0.2.7") && !other.has_ip("192.0.2.7"));
        assert!(wrapped.available && !other.available);
    }

    #[test]
    fn a_queue_and_its_songs() {
        let q = Queue::parse(&json!({
            "queue_id": "q", "items": 14, "current_index": 2, "last_locked_index": 3,
            "state": "playing", "active": true,
            "current_item": { "queue_item_id": "i", "name": "An Artist - A Song", "duration": null }
        }))
        .unwrap();
        assert_eq!(
            (q.len, q.current, q.locked, q.live),
            (14, Some(2), Some(3), true)
        );
        assert_eq!(
            q.current_item.unwrap().title_and_artist(),
            ("A Song".into(), "An Artist".into())
        );
        let idle =
            Queue::parse(&json!({ "queue_id": "q", "items": 0, "current_index": null })).unwrap();
        assert_eq!((idle.current, idle.locked, idle.live), (None, None, false));
        // In a group the player plays another one's.
        let v = json!({ "queue_id": "q", "current_index": 2, "state": "playing", "active": false });
        assert!(!Queue::parse(&v).unwrap().live);
    }
}
