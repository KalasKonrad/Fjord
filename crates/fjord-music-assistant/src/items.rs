// ── fjord-music-assistant · items.rs ─────────────────────────────────────────
//   What the server's API answers with, read leniently: a field may be missing, null or of another
//   kind in another version, and one odd entry never costs the whole list.
//   Kind           track / album / artist / playlist / radio station (Other: podcasts … — left out here)
//   Item / items   one thing of the library or a service; `short` ones (an artist in a song, what was
//                  played last) have just the name, address and picture. in_library, `services` (whose
//                  library it's in), domain() = the service of a thing outside the library;
//                  has_songs: a station that is a list of songs (AI Radio's shows)
//   Quality        `quality`: the format of the item's best file, as its service says
//   Source         one of the server's music services
//   service_name   "ytmusic" → "YouTube Music"
//   known_as       a thing's names at the services: what a search found is in the library already
//   SearchResults  songs, artists, albums, playlists and stations; without_own_files
//   Player         one player, with the addresses that tell which one is Fjord (has_mac, has_ip)
//   Queue / QueueItem  what a player plays and what comes next
// ─────────────────────────────────────────────────────────────────────────────
use serde_json::Value;

use crate::Quality;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Kind {
    Track,
    Album,
    Artist,
    Playlist,
    /// A station: one from the internet, or one the server makes itself (AI Radio's shows).
    Radio,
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
            "radio" => Kind::Radio,
            _ => Kind::Other,
        }
    }

    pub fn wire(self) -> &'static str {
        match self {
            Kind::Track => "track",
            Kind::Album => "album",
            Kind::Artist => "artist",
            Kind::Playlist => "playlist",
            Kind::Radio => "radio",
            Kind::Other => "unknown",
        }
    }

    pub(crate) fn plural(self) -> &'static str {
        match self {
            Kind::Track => "tracks",
            Kind::Album => "albums",
            Kind::Artist => "artists",
            Kind::Playlist => "playlists",
            Kind::Radio => "radios",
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
    /// A station with an end, which is a list of songs (AI Radio's shows), not a stream.
    pub has_songs: bool,
    pub description: String,
    /// False when no service can play it right now.
    pub available: bool,
    /// The services ("spotify", "jellyfin") that have it in the person's library there.
    pub services: Vec<String>,
    /// A song's, of the best of its files in the library.
    pub quality: Option<Quality>,
    /// What it's called at each service that has it ("spotify/track/x1"): the same name twice is the
    /// same thing twice.
    pub known_as: Vec<String>,
}

/// One of the server's music services, as the person sees them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Source {
    /// "spotify", "jellyfin" …
    pub domain: String,
    pub available: bool,
    /// A service with everything there is, not somebody's own files.
    pub streaming: bool,
    /// Songs in the library can be from it (not just stations or podcasts).
    pub songs: bool,
}

impl Source {
    /// None for what isn't a music service (a player, metadata …).
    pub(crate) fn parse(v: &Value) -> Option<Source> {
        let domain = text(v, "domain");
        let features = v.get("supported_features").and_then(Value::as_array);
        let songs = features.is_none_or(|f| f.iter().any(|f| f == "library_tracks"));
        (text(v, "type") == "music" && !domain.is_empty()).then(|| Source {
            // The server's own: playlists of others' songs.
            songs: songs && domain != "builtin",
            available: flag(v, "available").unwrap_or(false),
            streaming: flag(v, "is_streaming_provider").unwrap_or(false),
            domain,
        })
    }
}

/// "spotify--a1b2" is one of the person's accounts at "spotify".
fn domain(provider: &str) -> &str {
    provider.split("--").next().unwrap_or("")
}

/// A service's name for people, from its `domain`.
pub fn service_name(domain: &str) -> String {
    match domain {
        "ytmusic" => "YouTube Music".into(),
        "soundcloud" => "SoundCloud".into(),
        "radiobrowser" => "Radio Browser".into(),
        "tunein" => "TuneIn".into(),
        "builtin" => "Music Assistant".into(),
        _ => domain
            .split(['_', '-'])
            .filter(|w| !w.is_empty())
            .map(|w| {
                let (first, rest) = w.split_at(w.chars().next().map_or(0, char::len_utf8));
                first.to_uppercase() + rest
            })
            .collect::<Vec<_>>()
            .join(" "),
    }
}

fn known_as(v: &Value, provider: &str, kind: Kind, id: &str) -> Vec<String> {
    let name = |service: &str, id: &str| format!("{service}/{}/{id}", kind.wire());
    let mut names: Vec<String> = Vec::new();
    if provider != "library" {
        names.push(name(domain(provider), id));
    }
    let mappings = v.get("provider_mappings").and_then(Value::as_array);
    for mapping in mappings.into_iter().flatten() {
        let (service, id) = (text(mapping, "provider_domain"), text(mapping, "item_id"));
        let name = name(&service, &id);
        if !service.is_empty() && !id.is_empty() && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The services whose library has the item, by its provider mappings.
fn services(v: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for mapping in v
        .get("provider_mappings")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let domain = text(mapping, "provider_domain");
        if flag(mapping, "in_library") == Some(true)
            && !domain.is_empty()
            && !found.contains(&domain)
        {
            found.push(domain);
        }
    }
    found
}

fn quality(v: &Value) -> Option<Quality> {
    let of = |mapping: &Value| {
        let f = mapping.get("audio_format")?;
        // "wav" with a codec of "s16le": the sound as it is.
        let (kind, codec) = (text(f, "content_type"), text(f, "codec_type"));
        let raw = codec.starts_with(['s', 'f']) && codec.ends_with("le");
        let codec = if raw || matches!(codec.as_str(), "" | "?") {
            kind
        } else {
            codec
        };
        let codec = match codec.as_str() {
            "" | "?" => return None,
            "vorbis" => "ogg".into(),
            _ => codec,
        };
        let whole = |key: &str| count(f, key).map(|n| n as u32);
        Some(Quality {
            codec,
            sample_rate: whole("sample_rate"),
            bits: whole("bit_depth"),
            // Some services say bit/s.
            kbps: whole("bit_rate").map(|r| if r >= 10_000 { r / 1000 } else { r }),
        })
    };
    let mappings = v.get("provider_mappings")?.as_array()?;
    mappings
        .iter()
        .filter(|m| flag(m, "in_library") == Some(true))
        .filter_map(of)
        .max_by_key(|q| (q.is_lossless(), q.bits, q.sample_rate, q.kbps))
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
        let id = Some(text(v, "item_id"))
            .filter(|s| !s.is_empty())
            .unwrap_or(id.into());
        Some(Item {
            known_as: known_as(v, provider, kind, &id),
            id,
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
            // A server that doesn't say has only streams.
            has_songs: kind == Kind::Radio
                && flag(v, "is_endless") == Some(false)
                && flag(v, "is_dynamic") != Some(true),
            description: v
                .get("metadata")
                .map(|m| text(m, "description"))
                .unwrap_or_default(),
            available: flag(v, "available").unwrap_or(true),
            services: services(v),
            quality: (kind == Kind::Track).then_some(v).and_then(quality),
            uri,
        })
    }

    /// It's in the person's own library.
    pub fn in_library(&self) -> bool {
        self.provider == "library"
    }

    /// The service it's from ("spotify"), "library" for what's in the library.
    pub fn domain(&self) -> &str {
        domain(&self.provider)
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
    pub radios: Vec<Item>,
}

impl SearchResults {
    pub(crate) fn parse(v: &Value) -> SearchResults {
        let list = |key: &str| v.get(key).map(items).unwrap_or_default();
        SearchResults {
            tracks: list("tracks"),
            artists: list("artists"),
            albums: list("albums"),
            playlists: list("playlists"),
            radios: list("radio"),
        }
    }

    /// One kind's.
    pub fn take(&mut self, kind: Kind) -> Vec<Item> {
        std::mem::take(match kind {
            Kind::Track => &mut self.tracks,
            Kind::Artist => &mut self.artists,
            Kind::Album => &mut self.albums,
            Kind::Playlist => &mut self.playlists,
            Kind::Radio | Kind::Other => &mut self.radios,
        })
    }

    /// Without what a source of the person's own files found: all of that is in the library, so the
    /// library's search has it. (The server takes out only what's among the library's results of the
    /// same search, and those have a limit.)
    pub fn without_own_files(mut self, sources: &[Source]) -> SearchResults {
        let own = |i: &Item| {
            let its = |s: &Source| s.domain == i.domain();
            sources.iter().any(|s| its(s) && !s.streaming)
        };
        for list in [
            &mut self.tracks,
            &mut self.artists,
            &mut self.albums,
            &mut self.playlists,
            &mut self.radios,
        ] {
            list.retain(|i| !own(i));
        }
        self
    }

    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.artists.is_empty()
            && self.albums.is_empty()
            && self.playlists.is_empty()
            && self.radios.is_empty()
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
    /// The service it's played from ("spotify"), once it plays; "" before.
    pub played_from: String,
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
            played_from: v
                .get("streamdetails")
                .map(|s| domain(&text(s, "provider")).to_string())
                .unwrap_or_default(),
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
    fn a_show_is_a_station_with_songs() {
        let has_songs = |v: Value| Item::parse(&v).unwrap().has_songs;
        let uri = "library://radio/1";
        assert!(has_songs(json!({ "uri": uri, "is_endless": false })));
        assert!(has_songs(
            json!({ "uri": uri, "is_endless": false, "is_dynamic": false })
        ));
        for stream in [
            json!({ "uri": uri }),
            json!({ "uri": uri, "is_endless": null }),
            json!({ "uri": uri, "is_endless": true }),
            // The server mixes it as it goes, and lets nobody else do it.
            json!({ "uri": uri, "is_endless": false, "is_dynamic": true }),
            json!({ "uri": "library://playlist/1", "is_endless": false }),
        ] {
            assert!(!has_songs(stream.clone()), "{stream}");
        }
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

    /// What's in the library, whose, and where the rest is from.
    #[test]
    fn an_item_knows_whose_it_is() {
        let own = Item::parse(&json!({ "uri": "library://album/1", "provider_mappings": [
            { "provider_domain": "spotify", "in_library": false },
            { "provider_domain": "jellyfin", "in_library": true },
            { "provider_domain": "jellyfin", "in_library": true }, 5 ] }))
        .unwrap();
        assert!(own.in_library());
        assert_eq!(own.services, ["jellyfin"]);
        assert!(own.known_as.is_empty());
        let own = Item::parse(&json!({ "uri": "library://track/1", "provider_mappings": [
            { "provider_domain": "jellyfin", "item_id": "a" },
            { "provider_domain": "spotify", "provider_instance": "spotify--b2", "item_id": "x1" } ] }))
        .unwrap();
        let found = Item::parse(
            &json!({ "uri": "spotify--a1://track/x1", "provider_mappings": [
            { "provider_domain": "spotify", "item_id": "x1" } ] }),
        )
        .unwrap();
        assert_eq!(own.known_as, ["jellyfin/track/a", "spotify/track/x1"]);
        assert_eq!(found.known_as, ["spotify/track/x1"], "the same song");
        let theirs = |uri: &str| {
            let item = Item::parse(&json!({ "uri": uri })).unwrap();
            assert!(!item.in_library());
            service_name(item.domain())
        };
        assert_eq!(theirs("spotify--a1b2://album/x"), "Spotify");
        assert_eq!(theirs("ytmusic://album/x"), "YouTube Music");
        assert_eq!(theirs("apple_music://album/x"), "Apple Music");
        let source = |v| Source::parse(&v);
        let spotify = json!({ "type": "music", "domain": "spotify", "available": true,
                              "is_streaming_provider": true });
        assert!(source(spotify).unwrap().streaming);
        let can = |domain: &str, what: &str| {
            let v = json!({ "type": "music", "domain": domain, "supported_features": ["search", what] });
            source(v).unwrap().songs
        };
        assert!(can("jellyfin", "library_tracks"));
        assert!(!can("radiobrowser", "library_radios") && !can("builtin", "library_tracks"));
        assert!(
            !source(json!({ "type": "music", "domain": "jellyfin" }))
                .unwrap()
                .available
        );
        assert_eq!(source(json!({ "type": "player", "domain": "mpd" })), None);
    }

    #[test]
    fn a_song_has_its_best_files_format() {
        let song = |mappings: Value| {
            Item::parse(&json!({ "uri": "library://track/1", "provider_mappings": mappings }))
                .unwrap()
                .quality
        };
        let file = |own: bool, kind: &str, codec: &str, bits: u32, rate: u32| {
            json!({ "in_library": own, "audio_format": { "content_type": kind, "codec_type": codec,
                    "sample_rate": 44100, "bit_depth": bits, "bit_rate": rate } })
        };
        let q = song(json!([
            file(true, "mp3", "mp3", 16, 320),
            file(true, "flac", "flac", 16, 1047),
            file(false, "flac", "flac", 24, 0),
            {},
            5
        ]));
        let q = q.unwrap();
        assert_eq!(
            (q.codec.as_str(), q.bits, q.kbps),
            ("flac", Some(16), Some(1047))
        );
        let codec = |kind, codec| song(json!([file(true, kind, codec, 16, 192_000)]));
        assert_eq!(codec("wav", "s16le").unwrap().codec, "wav");
        assert_eq!(codec("wav", "mp3").unwrap().codec, "mp3");
        assert_eq!(codec("ogg", "vorbis").unwrap().codec, "ogg");
        assert_eq!(codec("ogg", "vorbis").unwrap().kbps, Some(192));
        assert_eq!(codec("?", "?"), None);
        assert_eq!(song(json!(null)), None);
    }

    #[test]
    fn a_search_finds_own_files_once() {
        let song = |uri: &str| json!({ "uri": uri, "name": "A song" });
        let found = SearchResults::parse(&json!({ "tracks": [song("library://track/1"),
            song("jellyfin--a1://track/x"), song("spotify--b2://track/y"), song("tidal://track/z")] }));
        let source = |domain: &str, streaming| Source {
            domain: domain.into(),
            available: true,
            streaming,
            songs: true,
        };
        let sources = [source("jellyfin", false), source("spotify", true)];
        let left: Vec<_> = found.without_own_files(&sources).tracks;
        let left: Vec<_> = left.iter().map(|i| i.uri.as_str()).collect();
        // What nothing is known of stays.
        assert_eq!(
            left,
            [
                "library://track/1",
                "spotify--b2://track/y",
                "tidal://track/z"
            ]
        );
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
