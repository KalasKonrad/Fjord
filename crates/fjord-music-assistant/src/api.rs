// ── fjord-music-assistant · api.rs ───────────────────────────────────────────
//   The server's own API (POST /api on its web port, 8095): its library, search and queues. Not needed
//   for playing — that's the player protocols; here a person signs in and picks music.
//   ServerInfo / find_server / candidates  GET /info at the addresses a typed one can mean; one that
//                  sends on to another (http → https) is known by that one from then on
//   sign_in        user name + password → a token of Fjord's own that keeps (needs sign_out to end it);
//                  own_token = its second half, also for the sign-in in the web browser (browser.rs)
//   Client         one signed-in person: library lists (add_to_/remove_from_library), its music services,
//                  one item, its songs/albums, lyrics, search, favorites, playlists, players (my_player =
//                  Fjord itself) and queues (play_similar), covers
//   is_cover_id / split_uri  what a cover's id and an item's address look like
//   ApiError       what the server refused: its text for people, `is_signed_out` for a dead token,
//                  `is_refused` for a user name and password that aren't right
//   Unit tests run it against a stand-in on 127.0.0.1 that records what it's asked
// ─────────────────────────────────────────────────────────────────────────────
use std::time::Duration;

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use tracing::debug;

use crate::items::{Item, Kind, Player, Queue, QueueItem, SearchResults, Source, items};
use crate::lyrics::Line;

/// The server's web port.
pub const WEB_PORT: u16 = 8095;

/// A search across streaming services, or a long playlist fetched for the first time, takes a while.
const TIMEOUT: Duration = Duration::from_secs(60);
const PROBE_TIMEOUT: Duration = Duration::from_secs(8);

/// The oldest API with the commands used here (sign-in came with 28).
const MIN_SCHEMA: i64 = 28;

/// What the server refused, as it says it.
#[derive(Debug)]
pub struct ApiError {
    pub status: u16,
    /// Its own error number (20 = not signed in, 22 = not allowed, 2 = not found …), 0 without one.
    pub code: i64,
    pub text: String,
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.text.is_empty() {
            write!(f, "the server answered {}", self.status)
        } else {
            f.write_str(&self.text)
        }
    }
}

impl std::error::Error for ApiError {}

/// The token isn't valid (any more): the person has to sign in again.
pub fn is_signed_out(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>()
        .is_some_and(|e| e.status == 401)
}

/// The server took the question but not the user name and password.
pub fn is_refused(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ApiError>()
        .is_some_and(|e| e.status == 200)
}

/// What the server tells anyone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    schema: i64,
}

/// A person the server knows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct User {
    pub id: String,
    pub name: String,
}

impl User {
    fn parse(v: &Value) -> Option<User> {
        let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").trim();
        let id = text("user_id");
        let name = Some(text("display_name"))
            .filter(|n| !n.is_empty())
            .unwrap_or(text("username"));
        (!id.is_empty() || !name.is_empty()).then(|| User {
            id: id.into(),
            name: name.into(),
        })
    }
}

fn http(timeout: Duration) -> Result<reqwest::Client> {
    Ok(builder(timeout).build()?)
}

fn builder(timeout: Duration) -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(8))
        .timeout(timeout)
}

/// Whether a host is one on the home network: an address of its own there, or a name without a public
/// ending. Everything else is asked over https first — a password goes there.
pub fn is_home_host(host: &str) -> bool {
    let host = host.trim_matches(['[', ']']);
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => {
            a.is_private() || a.is_loopback() || a.is_link_local() || a.is_documentation()
        }
        Ok(std::net::IpAddr::V6(a)) => {
            a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local()
        }
        Err(_) => {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            !host.contains('.')
                || [
                    ".local",
                    ".lan",
                    ".home",
                    ".internal",
                    ".home.arpa",
                    ".localdomain",
                ]
                .iter()
                .any(|end| host.ends_with(end))
        }
    }
}

/// The addresses a typed one can mean, best first, without a slash at the end: with a scheme it's
/// taken as it is (its port too — a reverse proxy), else at home the server's own port over http,
/// which is what it speaks unless somebody set it up otherwise, and https first anywhere else.
pub fn candidates(typed: &str) -> Vec<String> {
    let typed = typed.trim();
    let lower = typed.to_ascii_lowercase();
    let (scheme, rest) = match lower.find("://") {
        Some(i) => (Some(&lower[..i]), &typed[i + 3..]),
        None => (None, typed),
    };
    let rest = rest
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let Some(host) = crate::host_of(typed) else {
        return Vec::new();
    };
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let authority = rest.split('/').next().unwrap_or("");
    let port = authority
        .strip_prefix('[')
        .and_then(|v6| v6.split_once("]:").map(|(_, p)| p))
        .or_else(|| match authority.matches(':').count() {
            1 => authority.split_once(':').map(|(_, p)| p),
            _ => None,
        })
        .and_then(|p| p.parse::<u16>().ok());
    let path = rest.split_once('/').map_or("", |(_, p)| p);
    let mut list = Vec::new();
    let mut add = |scheme: &str, port: Option<u16>, path: &str| {
        let mut url = format!("{scheme}://{host}");
        if let Some(port) = port {
            url += &format!(":{port}");
        }
        if !path.is_empty() {
            url += &format!("/{path}");
        }
        if !list.contains(&url) {
            list.push(url);
        }
    };
    match (scheme, port) {
        (Some(s @ ("http" | "https")), port) => {
            add(s, port, path);
            if port.is_none() {
                add("http", Some(WEB_PORT), "");
            }
        }
        (Some(_), _) => {}
        (None, Some(port)) => {
            add("http", Some(port), path);
            add("https", Some(port), path);
        }
        (None, None) => {
            add("http", Some(WEB_PORT), path);
            add("https", None, path);
        }
    }
    if scheme.is_none() && !is_home_host(&host) {
        list.reverse();
    }
    list
}

/// The server at one of `addresses`, whichever answers as one first (in order).
pub async fn find_server(addresses: &[String]) -> Result<(String, ServerInfo)> {
    let mut failed = None;
    for base in addresses {
        match info(base).await {
            Ok((base, server)) => {
                if server.schema < MIN_SCHEMA {
                    bail!(
                        "Music Assistant {} is too old for this — it needs an update",
                        server.version
                    );
                }
                return Ok((base, server));
            }
            Err(e) => {
                debug!("music assistant: no server at one of the addresses: {e:#}");
                failed.get_or_insert(e);
            }
        }
    }
    Err(failed.unwrap_or_else(|| anyhow::anyhow!("that's not an address")))
}

/// The server's address with it: where a proxy sent the question on to, so that the password goes there
/// at once and never over http first.
async fn info(base: &str) -> Result<(String, ServerInfo)> {
    let res = http(PROBE_TIMEOUT)?
        .get(format!("{base}/info"))
        .send()
        .await?
        .error_for_status()?;
    let at = res.url().as_str().strip_suffix("/info").unwrap_or(base);
    let at = at.to_string();
    let v: Value = res
        .json()
        .await
        .context("something else than Music Assistant answers there")?;
    let text = |key: &str| v.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let schema = v.get("schema_version").and_then(Value::as_i64);
    match schema {
        Some(schema) => {
            let server = ServerInfo {
                id: text("server_id"),
                name: text("name"),
                version: text("server_version"),
                schema,
            };
            Ok((at, server))
        }
        None => bail!("something else than Music Assistant answers there"),
    }
}

/// Signs in and comes back with a token of Fjord's own (`name` is how it's listed in the person's
/// profile there): the one a sign-in gives ends after a month without use.
pub async fn sign_in(base: &str, user: &str, password: &str, name: &str) -> Result<(Client, User)> {
    let visitor = Client::new(base, "")?;
    let answer = visitor
        .call(
            "auth/login",
            json!({ "username": user, "password": password, "device_name": name }),
        )
        .await?;
    let short = answer.get("access_token").and_then(Value::as_str);
    let Some(short) = short.filter(|t| !t.is_empty()) else {
        let text = answer
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("wrong user name or password");
        return Err(ApiError {
            status: 200,
            code: 0,
            text: text.into(),
        }
        .into());
    };
    let person = answer.get("user").and_then(User::parse).unwrap_or_default();
    Ok((own_token(base, short, name).await?, person))
}

/// The `short` sign-in becomes a token of Fjord's own, and is over.
pub(crate) async fn own_token(base: &str, short: &str, name: &str) -> Result<Client> {
    let visit = Client::new(base, short)?;
    let token = visit
        .call("auth/token/create", json!({ "name": name }))
        .await;
    // Only the token stays; this sign-in itself is over either way.
    if let Err(e) = visit.sign_out().await {
        debug!("music assistant: the short sign-in wasn't closed: {e:#}");
    }
    let token = token?;
    let token = token.as_str().context("the server gave no token")?;
    Client::new(base, token)
}

/// What to do with the music `Client::play` names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Enqueue {
    /// Instead of the whole queue.
    Replace,
    /// Now; what was coming comes after it.
    Play,
    Next,
    Add,
}

impl Enqueue {
    fn wire(self) -> &'static str {
        match self {
            Enqueue::Replace => "replace",
            Enqueue::Play => "play",
            Enqueue::Next => "next",
            Enqueue::Add => "add",
        }
    }
}

/// Which part of a library list, in which order.
#[derive(Clone, Copy, Debug)]
pub struct Listing {
    pub favorites: bool,
    /// The server's `sort_field`, and whether it runs from the largest or latest.
    pub sort: Option<(&'static str, bool)>,
    pub limit: u32,
}

/// One signed-in person's way to the server.
#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    token: String,
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Client")
    }
}

impl Client {
    /// `base` as `find_server` gave it.
    pub fn new(base: &str, token: &str) -> Result<Client> {
        anyhow::ensure!(crate::is_http(base), "not an http(s) address");
        // A command, with the token or a password in it, goes to this server and nowhere else.
        let here = reqwest::redirect::Policy::none();
        Ok(Client {
            http: builder(TIMEOUT).redirect(here).build()?,
            base: base.trim_end_matches('/').into(),
            token: token.into(),
        })
    }

    pub fn base(&self) -> &str {
        &self.base
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// One command; the answer is its bare result.
    pub(crate) async fn call(&self, command: &str, args: Value) -> Result<Value> {
        let mut req = self
            .http
            .post(format!("{}/api", self.base))
            .json(&json!({ "message_id": "1", "command": command, "args": args }));
        if !self.token.is_empty() {
            req = req.bearer_auth(&self.token);
        }
        // The address is the person's; errors end up in logs and toasts.
        let res = req.send().await.map_err(reqwest::Error::without_url)?;
        let status = res.status();
        let body = res.text().await.map_err(reqwest::Error::without_url)?;
        if status.is_success() {
            return serde_json::from_str(&body)
                .with_context(|| format!("{command}: the server's answer isn't readable"));
        }
        let v: Value = serde_json::from_str(&body).unwrap_or_default();
        let text = v
            .get("details")
            .and_then(Value::as_str)
            .map_or_else(|| body.trim().chars().take(200).collect(), str::to_string);
        debug!("music assistant: {command} refused: {status} {text}");
        Err(ApiError {
            status: status.as_u16(),
            code: v.get("error_code").and_then(Value::as_i64).unwrap_or(0),
            text,
        }
        .into())
    }

    /// Whose token this is — also the way to find out that it isn't valid.
    pub async fn me(&self) -> Result<User> {
        let v = self.call("auth/me", json!({})).await?;
        User::parse(&v).context("the server didn't say who that is")
    }

    /// Ends this token on the server.
    pub async fn sign_out(&self) -> Result<()> {
        self.call("auth/logout", json!({})).await.map(drop)
    }

    // ── The library ──────────────────────────────────────────────────────────

    /// The person's own albums, playlists, artists or songs.
    pub async fn library(&self, kind: Kind, listing: Listing) -> Result<Vec<Item>> {
        let mut args = json!({ "limit": listing.limit, "offset": 0 });
        if listing.favorites {
            args["favorite"] = true.into();
        }
        if let Some((field, down)) = listing.sort {
            args["sort_field"] = field.into();
            args["sort_direction"] = if down { "desc" } else { "asc" }.into();
        }
        let command = format!("music/{}/library_items", kind.plural());
        Ok(items(&self.call(&command, args).await?))
    }

    /// What was played last, by this person.
    pub async fn recently_played(&self, limit: u32) -> Result<Vec<Item>> {
        let kinds = ["album", "playlist", "artist", "track", "radio"];
        let args = json!({ "limit": limit, "media_types": kinds });
        Ok(items(
            &self.call("music/recently_played_items", args).await?,
        ))
    }

    /// The music services the person can use.
    pub async fn sources(&self) -> Result<Vec<Source>> {
        let v = self.call("providers", json!({})).await?;
        Ok(v.as_array()
            .map(|l| l.iter().filter_map(Source::parse).collect())
            .unwrap_or_default())
    }

    /// Into the person's library, also the one at the service it's from.
    pub async fn add_to_library(&self, uri: &str) -> Result<()> {
        self.call("music/library/add_item", json!({ "item": uri }))
            .await
            .map(drop)
    }

    /// Out of the library again, an album with its songs.
    pub async fn remove_from_library(&self, item: &Item) -> Result<()> {
        anyhow::ensure!(item.in_library(), "it isn't in the library");
        let args = json!({ "media_type": item.kind.wire(), "library_item_id": item.id });
        self.call("music/library/remove_item", args).await.map(drop)
    }

    async fn raw_item(&self, uri: &str) -> Result<Value> {
        self.call("music/item_by_uri", json!({ "uri": uri })).await
    }

    pub async fn item(&self, uri: &str) -> Result<Item> {
        Item::parse(&self.raw_item(uri).await?).context("the server gave no item")
    }

    /// A song's lyrics, with times when there are any; empty when there are no lyrics.
    pub async fn lyrics(&self, uri: &str) -> Result<Vec<Line>> {
        // The server wants the song itself, not its address.
        let song = self.raw_item(uri).await?;
        let v = self
            .call("metadata/get_track_lyrics", json!({ "track": song }))
            .await?;
        Ok(crate::lyrics::read(&v))
    }

    async fn part_of(&self, uri: &str, command: &str) -> Result<Vec<Item>> {
        let (provider, _, id) = split_uri(uri).context("not a Music Assistant address")?;
        let args = json!({ "item_id": id, "provider_instance_id_or_domain": provider });
        Ok(items(&self.call(command, args).await?))
    }

    /// An album's, playlist's or artist's songs, in their own order.
    pub async fn tracks(&self, uri: &str) -> Result<Vec<Item>> {
        let command = match split_uri(uri).map(|(_, kind, _)| kind) {
            Some(Kind::Album) => "music/albums/album_tracks",
            Some(Kind::Playlist) => "music/playlists/playlist_tracks",
            Some(Kind::Artist) => "music/artists/artist_tracks",
            _ => bail!("that has no songs of its own"),
        };
        self.part_of(uri, command).await
    }

    pub async fn artist_albums(&self, uri: &str) -> Result<Vec<Item>> {
        self.part_of(uri, "music/artists/artist_albums").await
    }

    /// What these services (`Source::domain`) have for the words, `limit` of each kind. It knows
    /// nothing of the library then: what's in there comes too (`Item::known_as` tells).
    ///
    /// A service that takes more than 8 s is left out of the answer without a word.
    pub async fn search(
        &self,
        text: &str,
        kinds: &[Kind],
        limit: u32,
        services: &[String],
    ) -> Result<SearchResults> {
        let kinds: Vec<&str> = kinds.iter().map(|k| k.wire()).collect();
        let args = json!({ "search_query": text, "media_types": kinds, "limit": limit,
                           "providers": services });
        Ok(SearchResults::parse(
            &self.call("music/search", args).await?,
        ))
    }

    /// Marks an item as a favorite, or not any more (true = the server has it so now).
    pub async fn set_favorite(&self, item: &Item, on: bool) -> Result<()> {
        if on {
            self.call("music/favorites/add_item", json!({ "item": item.uri }))
                .await?;
            return Ok(());
        }
        // Only something in the library can be taken out of the favorites: a service's own address
        // is looked up first.
        let (mut provider, _, mut id) = split_uri(&item.uri).context("not an item")?;
        let found;
        if provider != "library" {
            found = self.item(&item.uri).await?.uri;
            (provider, _, id) = split_uri(&found).context("not an item")?;
        }
        if provider != "library" {
            return Ok(());
        }
        let args = json!({ "media_type": item.kind.wire(), "library_item_id": id });
        self.call("music/favorites/remove_item", args).await?;
        Ok(())
    }

    pub async fn add_to_playlist(&self, playlist: &Item, uris: &[String]) -> Result<()> {
        let args = json!({ "db_playlist_id": playlist.id, "uris": uris });
        self.call("music/playlists/add_playlist_tracks", args)
            .await?;
        Ok(())
    }

    /// A new one in Music Assistant itself: it takes songs from every service.
    pub async fn create_playlist(&self, name: &str) -> Result<Item> {
        let v = self
            .call("music/playlists/create_playlist", json!({ "name": name }))
            .await?;
        Item::parse(&v).context("the server gave no playlist")
    }

    /// The song `uri` at `position` (`Item::position`); refused when another one is there by now.
    pub async fn remove_from_playlist(
        &self,
        playlist: &Item,
        position: i32,
        uri: &str,
    ) -> Result<()> {
        let args = json!({
            "db_playlist_id": playlist.id,
            "positions_to_remove": [position],
            "uris": [uri],
        });
        self.call("music/playlists/remove_playlist_tracks", args)
            .await?;
        Ok(())
    }

    // ── Players and queues ───────────────────────────────────────────────────

    /// The players this person may use.
    pub async fn players(&self) -> Result<Vec<Player>> {
        let v = self.call("players/all", json!({})).await?;
        Ok(v.as_array()
            .map(|l| l.iter().filter_map(Player::parse).collect())
            .unwrap_or_default())
    }

    /// Fjord itself among them: by its Squeezelite address, or (None) as the MPD player at this
    /// computer's address.
    pub async fn my_player(&self, mac: Option<[u8; 6]>) -> Result<Option<Player>> {
        let ip = match mac {
            Some(_) => String::new(),
            None => self.own_address().await?.to_string(),
        };
        let players = self.players().await?;
        Ok(players.into_iter().find(|p| match mac {
            Some(mac) => p.has_mac(&mac),
            None => p.has_ip(&ip),
        }))
    }

    /// This computer's address in the server's network. Nothing is sent for it.
    async fn own_address(&self) -> Result<std::net::IpAddr> {
        let url = reqwest::Url::parse(&self.base)?;
        let host = url.host_str().context("no address")?;
        let port = url.port_or_known_default().unwrap_or(WEB_PORT);
        let to = tokio::net::lookup_host((host.trim_matches(['[', ']']), port))
            .await?
            .next()
            .context("no address")?;
        let any = if to.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" };
        let socket = tokio::net::UdpSocket::bind(any).await?;
        socket.connect(to).await?;
        Ok(socket.local_addr()?.ip())
    }

    pub async fn queue(&self, queue: &str) -> Result<Queue> {
        let v = self
            .call("player_queues/get", json!({ "queue_id": queue }))
            .await?;
        Queue::parse(&v).context("no such player")
    }

    pub async fn queue_items(
        &self,
        queue: &str,
        offset: u32,
        limit: u32,
    ) -> Result<Vec<QueueItem>> {
        let args = json!({ "queue_id": queue, "limit": limit, "offset": offset });
        let v = self.call("player_queues/items", args).await?;
        Ok(v.as_array()
            .map(|l| l.iter().filter_map(QueueItem::parse).collect())
            .unwrap_or_default())
    }

    /// Plays `uris` on a player, from `start` when that's one of an album's or playlist's songs.
    pub async fn play(
        &self,
        queue: &str,
        uris: &[String],
        how: Enqueue,
        start: Option<&str>,
        shuffle: Option<bool>,
    ) -> Result<()> {
        let mut args = json!({ "queue_id": queue, "media": uris, "option": how.wire() });
        if let Some(start) = start {
            args["start_item"] = start.into();
        }
        if let Some(shuffle) = shuffle {
            args["shuffle"] = shuffle.into();
        }
        self.call("player_queues/play_media", args).await.map(drop)
    }

    /// Plays songs like that one, album, artist or playlist, without an end.
    pub async fn play_similar(&self, queue: &str, uri: &str) -> Result<()> {
        let args = json!({ "queue_id": queue, "media": [uri], "option": "replace",
                           "radio_mode": true });
        self.call("player_queues/play_media", args).await.map(drop)
    }

    /// To one of the queue's songs, by its queue_item_id.
    pub async fn play_queue_item(&self, queue: &str, item: &str) -> Result<()> {
        self.queue_call("play_index", queue, json!({ "index": item }))
            .await
    }

    /// Up (negative) or down in what's coming.
    pub async fn move_queue_item(&self, queue: &str, item: &str, by: i32) -> Result<()> {
        let args = json!({ "queue_item_id": item, "pos_shift": by });
        self.queue_call("move_item", queue, args).await
    }

    pub async fn remove_queue_item(&self, queue: &str, item: &str) -> Result<()> {
        self.queue_call("delete_item", queue, json!({ "item_id_or_index": item }))
            .await
    }

    /// Everything, also what plays (it stops).
    pub async fn clear_queue(&self, queue: &str) -> Result<()> {
        self.queue_call("clear", queue, json!({})).await
    }

    async fn queue_call(&self, command: &str, queue: &str, mut args: Value) -> Result<()> {
        args["queue_id"] = queue.into();
        self.call(&format!("player_queues/{command}"), args)
            .await
            .map(drop)
    }

    // ── Covers ───────────────────────────────────────────────────────────────

    /// A cover's address by its `Item::cover`, at one of the sizes the server makes.
    pub fn cover_url(&self, cover: &str, size: u32) -> Option<String> {
        is_cover_id(cover).then(|| format!("{}/imageproxy/{cover}?size={size}&fmt=jpeg", self.base))
    }

    pub async fn cover(&self, cover: &str, size: u32) -> Result<Vec<u8>> {
        let url = self
            .cover_url(cover, size)
            .context("not a cover's address")?;
        crate::fetch_cover(&url).await
    }
}

/// An `Item::cover` as the server makes them: 64 hex digits — it becomes part of an address and of a
/// file's name.
pub fn is_cover_id(cover: &str) -> bool {
    cover.len() == 64 && cover.bytes().all(|b| b.is_ascii_hexdigit())
}

/// "library://album/12" → ("library", Album, "12"). The id may hold anything, slashes too.
pub fn split_uri(uri: &str) -> Option<(&str, Kind, &str)> {
    let (provider, rest) = uri.split_once("://")?;
    let (kind, id) = rest.split_once('/')?;
    (!provider.is_empty() && !id.is_empty()).then_some((provider, Kind::parse(kind), id))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn a_typed_address_is_tried_the_likely_ways() {
        let c = |s: &str| candidates(s);
        assert_eq!(
            c("192.0.2.7"),
            ["http://192.0.2.7:8095", "https://192.0.2.7"]
        );
        assert_eq!(
            c(" Music.example:1234/ "),
            ["https://music.example:1234", "http://music.example:1234"]
        );
        assert_eq!(
            c("https://music.example/ma/"),
            ["https://music.example/ma", "http://music.example:8095"]
        );
        assert_eq!(
            c("http://music.example:8095/#/home"),
            ["http://music.example:8095"]
        );
        assert_eq!(
            c("[fd00::7]:99"),
            ["http://[fd00::7]:99", "https://[fd00::7]:99"]
        );
        assert_eq!(c("fd00::7"), ["http://[fd00::7]:8095", "https://[fd00::7]"]);
        assert_eq!(c("server")[0], "http://server:8095");
        assert_eq!(c("music.lan")[0], "http://music.lan:8095");
        assert_eq!(c("203.0.113.7")[0], "http://203.0.113.7:8095");
        assert_eq!(c("music.example")[0], "https://music.example");
        for bad in ["", "http://", "two words", "ftp://music.example"] {
            assert!(c(bad).is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn uris_and_cover_ids() {
        assert_eq!(
            split_uri("library://album/12"),
            Some(("library", Kind::Album, "12"))
        );
        assert_eq!(
            split_uri("files--a1://track/An Artist/An Album/01 A Song.flac"),
            Some((
                "files--a1",
                Kind::Track,
                "An Artist/An Album/01 A Song.flac"
            ))
        );
        for bad in ["library", "library://album", "library://album/", "://a/1"] {
            assert_eq!(split_uri(bad), None, "{bad}");
        }
        assert!(is_cover_id(&"0a".repeat(32)));
        for bad in [
            "",
            "abc",
            &"zz".repeat(32),
            &format!("{}/..", "0".repeat(61)),
        ] {
            assert!(!is_cover_id(bad), "{bad}");
        }
    }

    /// A stand-in for the server: answers each command with what `answer` says, and keeps what it
    /// was asked (command, args, token).
    pub(crate) type Asked = Arc<Mutex<Vec<(String, Value, String)>>>;

    pub(crate) async fn server(answer: fn(&str, &str) -> (u16, Value)) -> (String, Asked) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let asked: Asked = Asked::default();
        let log = Arc::clone(&asked);
        tokio::spawn(async move {
            while let Ok((mut s, _)) = listener.accept().await {
                let log = Arc::clone(&log);
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut chunk = [0; 4096];
                    let (head, body) = loop {
                        let n = s.read(&mut chunk).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&chunk[..n]);
                        let text = String::from_utf8_lossy(&buf).to_string();
                        let Some((head, body)) = text.split_once("\r\n\r\n") else {
                            continue;
                        };
                        let len: usize = head
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|n| n.trim().parse().ok())
                            })
                            .unwrap_or(0);
                        if body.len() >= len {
                            break (head.to_string(), body.to_string());
                        }
                    };
                    let token = head
                        .lines()
                        .find_map(|l| {
                            l.to_ascii_lowercase()
                                .starts_with("authorization: bearer ")
                                .then(|| l["authorization: bearer ".len()..].to_string())
                        })
                        .unwrap_or_default();
                    let (status, v) = if head.starts_with("GET /info ") {
                        answer("info", "")
                    } else {
                        let v: Value = serde_json::from_str(&body).unwrap();
                        let command = v["command"].as_str().unwrap().to_string();
                        log.lock().unwrap().push((
                            command.clone(),
                            v["args"].clone(),
                            token.clone(),
                        ));
                        answer(&command, &token)
                    };
                    let body = v.to_string();
                    let _ = s
                        .write_all(
                            format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\n\
                                 Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            )
                            .as_bytes(),
                        )
                        .await;
                });
            }
        });
        (base, asked)
    }

    #[tokio::test]
    async fn a_password_becomes_a_token_that_keeps() {
        let (base, asked) = server(|command, token| match (command, token) {
            ("info", _) => (
                200,
                json!({ "server_id": "s", "server_version": "2.11.3", "schema_version": 133 }),
            ),
            ("auth/login", "") => (
                200,
                json!({ "success": true, "access_token": "short",
                        "user": { "user_id": "u", "username": "usera", "display_name": "UserA" } }),
            ),
            ("auth/token/create", "short") => (200, json!("long")),
            ("auth/logout", "short") => (200, Value::Null),
            other => panic!("{other:?}"),
        })
        .await;
        let (found, info) = find_server(&["http://127.0.0.1:1".into(), base.clone()])
            .await
            .unwrap();
        assert_eq!((found.as_str(), info.version.as_str()), (&*base, "2.11.3"));
        let (client, user) = sign_in(&found, "usera", "secret", "Fjord").await.unwrap();
        assert_eq!((client.token(), user.name.as_str()), ("long", "UserA"));
        let asked = asked.lock().unwrap();
        assert_eq!(asked[0].1["password"], "secret");
        assert_eq!(asked[1].1["name"], "Fjord");
        assert_eq!(asked[2].0, "auth/logout", "the short sign-in is closed");
    }

    #[tokio::test]
    async fn a_wrong_password_and_a_dead_token_say_so() {
        let (base, _) = server(|command, _| match command {
            "auth/login" => (
                200,
                json!({ "success": false, "error": "Login failed: Invalid username or password" }),
            ),
            _ => (
                401,
                json!({ "error_code": 20, "details": "Authentication required" }),
            ),
        })
        .await;
        let e = sign_in(&base, "usera", "wrong", "Fjord").await.unwrap_err();
        assert_eq!(e.to_string(), "Login failed: Invalid username or password");
        assert!(!is_signed_out(&e) && is_refused(&e));
        let e = Client::new(&base, "old").unwrap().me().await.unwrap_err();
        assert!(is_signed_out(&e) && !is_refused(&e));
        assert_eq!(e.to_string(), "Authentication required");
    }

    /// A proxy that sends http on to https: everything after the first question goes there at once.
    #[tokio::test]
    async fn an_address_that_moved_is_used_from_there_on() {
        let (real, asked) = server(|command, _| match command {
            "info" => (
                200,
                json!({ "server_version": "2.11.3", "schema_version": 133 }),
            ),
            _ => (200, json!({ "user_id": "u", "username": "usera" })),
        })
        .await;
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let typed = format!("http://{}", proxy.local_addr().unwrap());
        let to = real.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = proxy.accept().await {
                let _ = socket.read(&mut [0; 4096]).await;
                let answer = format!(
                    "HTTP/1.1 308 Permanent Redirect\r\nLocation: {to}/info\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                );
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        });
        let (found, _) = find_server(std::slice::from_ref(&typed)).await.unwrap();
        assert_eq!(found, real);
        let before = asked.lock().unwrap().len();
        // The old address gets no command through.
        let e = Client::new(&typed, "t").unwrap().me().await.unwrap_err();
        assert!(e.to_string().contains("308"), "{e}");
        assert_eq!(asked.lock().unwrap().len(), before);
        Client::new(&found, "t").unwrap().me().await.unwrap();
    }

    #[tokio::test]
    async fn something_else_at_the_address_is_no_server() {
        let (base, _) = server(|_, _| (200, json!({ "hello": "world" }))).await;
        let e = find_server(&[base]).await.unwrap_err();
        assert!(e.to_string().contains("something else"), "{e}");
        let (base, _) = server(|_, _| {
            (
                200,
                json!({ "server_version": "2.0.0", "schema_version": 25 }),
            )
        })
        .await;
        let e = find_server(&[base]).await.unwrap_err();
        assert!(e.to_string().contains("2.0.0 is too old"), "{e}");
    }

    /// The server lists the players of the whole home; whatever Fjord shows up as is found.
    #[tokio::test]
    async fn fjord_finds_itself_among_the_players() {
        let (base, _) = server(|command, _| match command {
            "players/all" => (
                200,
                json!([
                    { "player_id": "another", "display_name": "Kitchen", "available": true,
                      "device_info": { "identifiers": { "mac_address": "02:00:00:00:00:09" } } },
                    // Squeezelite: the server's own player around it.
                    { "player_id": "around", "display_name": "Fjord", "available": true,
                      "device_info": { "identifiers": { "mac_address": ["02:00:00:00:00:01"] } } },
                    // MPD: known by its address.
                    { "player_id": "mpd", "display_name": "Fjord", "available": false,
                      "device_info": { "identifiers": { "ip_address": "127.0.0.1" } } },
                ]),
            ),
            other => panic!("{other}"),
        })
        .await;
        let c = Client::new(&base, "t").unwrap();
        let mine = |mac| {
            let c = &c;
            async move { c.my_player(mac).await.unwrap().map(|p| p.id) }
        };
        assert_eq!(mine(Some([2, 0, 0, 0, 0, 1])).await.unwrap(), "around");
        assert_eq!(mine(Some([2, 0, 0, 0, 0, 2])).await, None);
        assert_eq!(mine(None).await.unwrap(), "mpd");
    }

    /// The commands' names and arguments, as the server's source has them.
    #[tokio::test]
    async fn what_each_call_asks_for() {
        let (base, asked) = server(|command, _| match command {
            "music/item_by_uri" => (
                200,
                json!({ "item_id": "7", "provider": "library", "name": "A Song",
                        "uri": "library://track/7", "media_type": "track" }),
            ),
            "music/playlists/create_playlist" => (
                200,
                json!({ "item_id": "9", "provider": "library", "name": "Evening",
                        "uri": "library://playlist/9", "media_type": "playlist" }),
            ),
            "metadata/get_track_lyrics" => (200, json!([null, "[00:01.50]A line"])),
            _ => (200, Value::Null),
        })
        .await;
        let c = Client::new(&base, "t").unwrap();
        let listing = Listing {
            favorites: true,
            sort: Some(("timestamp_added", true)),
            limit: 40,
        };
        assert!(c.library(Kind::Album, listing).await.unwrap().is_empty());
        c.tracks("library://playlist/3").await.unwrap();
        c.tracks("files--a://album/An Artist/An Album")
            .await
            .unwrap();
        c.artist_albums("library://artist/5").await.unwrap();
        assert!(c.tracks("library://track/1").await.is_err());
        c.play(
            "q",
            &["library://album/1".into()],
            Enqueue::Replace,
            Some("library://track/2"),
            None,
        )
        .await
        .unwrap();
        c.move_queue_item("q", "i", -1).await.unwrap();
        let song = Item {
            uri: "files--a://track/A Song.flac".into(),
            kind: Kind::Track,
            ..Default::default()
        };
        c.set_favorite(&song, true).await.unwrap();
        c.set_favorite(&song, false).await.unwrap();
        let list = c.create_playlist("Evening").await.unwrap();
        c.add_to_playlist(&list, std::slice::from_ref(&song.uri))
            .await
            .unwrap();
        c.remove_from_playlist(&list, 1, &song.uri).await.unwrap();
        let services = ["spotify".to_string()];
        c.search("a song", &[Kind::Track, Kind::Radio], 20, &services)
            .await
            .unwrap();
        c.queue_items("q", 3, 101).await.unwrap();
        c.play_queue_item("q", "i").await.unwrap();
        c.remove_queue_item("q", "i").await.unwrap();
        c.clear_queue("q").await.unwrap();
        c.play_similar("q", "library://track/7").await.unwrap();
        c.add_to_library(&song.uri).await.unwrap();
        assert!(c.remove_from_library(&song).await.is_err());
        c.remove_from_library(&c.item("library://track/7").await.unwrap())
            .await
            .unwrap();
        let lines = c.lyrics("library://track/7").await.unwrap();
        assert_eq!(lines[0].text, "A line");
        let asked = asked.lock().unwrap();
        let got: Vec<(&str, &Value)> = asked.iter().map(|(c, a, _)| (c.as_str(), a)).collect();
        let want = [
            (
                "music/albums/library_items",
                json!({ "limit": 40, "offset": 0, "favorite": true, "sort_field": "timestamp_added",
                        "sort_direction": "desc" }),
            ),
            (
                "music/playlists/playlist_tracks",
                json!({ "item_id": "3", "provider_instance_id_or_domain": "library" }),
            ),
            (
                "music/albums/album_tracks",
                json!({ "item_id": "An Artist/An Album", "provider_instance_id_or_domain": "files--a" }),
            ),
            (
                "music/artists/artist_albums",
                json!({ "item_id": "5", "provider_instance_id_or_domain": "library" }),
            ),
            (
                "player_queues/play_media",
                json!({ "queue_id": "q", "media": ["library://album/1"], "option": "replace",
                        "start_item": "library://track/2" }),
            ),
            (
                "player_queues/move_item",
                json!({ "queue_id": "q", "queue_item_id": "i", "pos_shift": -1 }),
            ),
            (
                "music/favorites/add_item",
                json!({ "item": "files--a://track/A Song.flac" }),
            ),
            (
                "music/item_by_uri",
                json!({ "uri": "files--a://track/A Song.flac" }),
            ),
            (
                "music/favorites/remove_item",
                json!({ "media_type": "track", "library_item_id": "7" }),
            ),
            (
                "music/playlists/create_playlist",
                json!({ "name": "Evening" }),
            ),
            (
                "music/playlists/add_playlist_tracks",
                json!({ "db_playlist_id": "9", "uris": ["files--a://track/A Song.flac"] }),
            ),
            (
                "music/playlists/remove_playlist_tracks",
                json!({ "db_playlist_id": "9", "positions_to_remove": [1],
                        "uris": ["files--a://track/A Song.flac"] }),
            ),
            (
                "music/search",
                json!({ "search_query": "a song", "limit": 20,
                        "media_types": ["track", "radio"], "providers": ["spotify"] }),
            ),
            (
                "player_queues/items",
                json!({ "queue_id": "q", "offset": 3, "limit": 101 }),
            ),
            (
                "player_queues/play_index",
                json!({ "queue_id": "q", "index": "i" }),
            ),
            (
                "player_queues/delete_item",
                json!({ "queue_id": "q", "item_id_or_index": "i" }),
            ),
            ("player_queues/clear", json!({ "queue_id": "q" })),
            (
                "player_queues/play_media",
                json!({ "queue_id": "q", "media": ["library://track/7"], "option": "replace",
                        "radio_mode": true }),
            ),
            (
                "music/library/add_item",
                json!({ "item": "files--a://track/A Song.flac" }),
            ),
            ("music/item_by_uri", json!({ "uri": "library://track/7" })),
            (
                "music/library/remove_item",
                json!({ "media_type": "track", "library_item_id": "7" }),
            ),
            ("music/item_by_uri", json!({ "uri": "library://track/7" })),
            (
                "metadata/get_track_lyrics",
                json!({ "track": { "item_id": "7", "provider": "library", "name": "A Song",
                                   "uri": "library://track/7", "media_type": "track" } }),
            ),
        ];
        assert_eq!(got.len(), want.len());
        for (got, want) in got.iter().zip(&want) {
            assert_eq!((got.0, got.1), (want.0, &want.1));
        }
        assert!(asked.iter().all(|(_, _, token)| token == "t"));
    }
}
