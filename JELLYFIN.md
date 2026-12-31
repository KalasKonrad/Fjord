# Jellyfin API Reference

A curated reference for building a Jellyfin frontend. Covers what is available,
not just what Fjord currently uses. Endpoints marked **[used]** are already
wired up in `fjord-api/src/client.rs`.

---

## Auth & headers

### Login
```
POST /Users/AuthenticateByName
Content-Type: application/json
Authorization: MediaBrowser Client="Fjord", Device="Desktop", DeviceId="<uuid>", Version="1.0.0"

{ "Username": "...", "Pw": "..." }
```
Returns `{ "AccessToken": "...", "User": { "Id": "..." } }`.

### Quick Connect **[used]** (verified 2026-11-22 in jellyfin/jellyfin 10.9 → 12.x and live on 12.4)
Sign in by approving a 6-digit code in another Jellyfin app (web: user menu → Quick Connect). All
four calls carry the token-less `Authorization: MediaBrowser Client=…, Device=…, DeviceId=…, Version=…`
header — `Initiate` answers 400 without it, and the approved session is created for exactly that
DeviceId/Device/Client/Version (`QuickConnectManager.AuthorizeRequest` → `AuthenticateDirect`).
```
GET  /QuickConnect/Enabled                → true | false (anonymous; Dashboard → General)
POST /QuickConnect/Initiate               → QuickConnectResult (401 "Quick connect is disabled")
GET  /QuickConnect/Connect?secret=<s>     → QuickConnectResult; 404 unknown/expired secret, 401 off
POST /Users/AuthenticateWithQuickConnect  { "Secret": "<s>" } → same body as AuthenticateByName;
                                            404 before approval
```
`QuickConnectResult`: `Authenticated`, `Secret` (64 hex), `Code` (6 digits), `DeviceId`,
`DeviceName`, `AppName`, `AppVersion`, `DateAdded`. A request lives 10 minutes; once approved it is
kept one more minute so the client sees it. `GET /QuickConnect/Initiate` is a 10.x leftover
(obsolete, gone on 12.x) — use POST. `POST /QuickConnect/Authorize?code=` (`[Authorize]`) is the
approving side; Fjord doesn't offer it.

### Subsequent requests **[used]**
Every request carries:
```
Authorization: MediaBrowser Client="Fjord", Device="Desktop", DeviceId="<uuid>", Version="1.0.0", Token="<token>"
```
`DeviceId` must be unique per install — two installs sharing a DeviceId will
invalidate each other's session when either authenticates.

### Where the token may go (verified 2026-10-22 in jellyfin/jellyfin `AuthorizationContext`, 10.7 → 12.2)
| Token in | 10.8 – 10.11 | 12.x |
|---|---|---|
| `Authorization: MediaBrowser … Token="…"` header | ✓ | ✓ |
| `ApiKey=` query parameter | ✓ | ✓ |
| `api_key=` query, `X-Emby-Token` / `X-MediaBrowser-Token` headers, `X-Emby-Authorization`, the `Emby` scheme name | ✓ | only with `EnableLegacyAuthorization` (off by default since 12.0, [#15559](https://github.com/jellyfin/jellyfin/pull/15559)) |

12.0 also removed the `/emby/…` and `/mediabrowser/…` route prefixes (#15669). Fjord sends only the
`Authorization` header — the WebSocket included (see below). `GET /Videos/{id}/stream` has no
`[Authorize]` at all (10.11 and 12.2), so the token in the direct-play URL is ignored there.

**Minimum server: 10.9.** Fjord uses the user-scoped routes `/Items?userId=`, `/Items/{id}?userId=`,
`/Items/Latest?userId=`, `/UserViews?userId=`, `/UserPlayedItems/{id}?userId=`,
`/UserFavoriteItems/{id}?userId=` (all added in 10.9, not in 10.8; `client.rs` `user_api_url`). The
older `/Users/{userId}/…` forms still answer on 12.2 but only as `[Obsolete("Kept for backwards
compatibility")]` aliases that forward to the same methods (moved 2026-10-22; a live comparison on
12.2 gave identical counts). `userId` may be omitted (the token's user); another user's id needs an
administrator token — the same rule the old routes had (`RequestHelpers.GetUserId`).

### Token lifetime
Tokens do not expire under normal use. They are invalidated if:
- Another device authenticates with the same `DeviceId`
- The user changes their password
- An admin revokes the session

On 401, show the login screen. On other errors, proceed (transient network issue).

### Log out **[used]** (verified 2026-10-09 in jellyfin/jellyfin `SessionController`)
```
POST /Sessions/Logout
Authorization: MediaBrowser … Token="<the token to revoke>"
```
`[Authorize]`, returns 204; calls `SessionManager.Logout(token)`, which ends that session — the token
stops working. Fjord calls it for every login Sign Out removes (`main.rs` `on_sign_out`, background,
best-effort). Without it a token stays valid on the server indefinitely.

---

## Time: ticks

Jellyfin measures all durations and positions in **ticks**.
`1 tick = 100 nanoseconds`, so `10,000,000 ticks = 1 second`.

```rust
fn ticks_to_secs(ticks: i64) -> f64 { ticks as f64 / 10_000_000.0 }
fn secs_to_ticks(secs: f64) -> i64  { (secs * 10_000_000.0) as i64 }
```

---

## Common query parameters

Most fields are **omitted by default**. You must explicitly request them.

| Parameter | Values | Notes |
|---|---|---|
| `Fields` | `Overview,People,Chapters,MediaStreams,MediaSources,Genres,Studios,CommunityRating,CriticRating,OfficialRating,ExternalUrls,ProviderIds` | Comma-separated. None included unless requested. |
| `EnableUserData` | `true` / `false` | Include `UserData` (played, position, favorite). Default false on some endpoints. |
| `ImageTypeLimit` | integer | Max images of each type to return in metadata |
| `EnableImages` | `true` / `false` | Include image tag info in response |
| `Recursive` | `true` / `false` | Search recursively through all sub-folders |
| `SortBy` | `DateCreated,SortName,Random,PremiereDate,CommunityRating,Runtime,PlayCount` | Comma-separated, multiple sort keys supported |
| `SortOrder` | `Ascending` / `Descending` | |
| `Filters` | `IsResumable,IsUnplayed,IsPlayed,IsFavorite` | Comma-separated |
| `IncludeItemTypes` | `Movie,Series,Episode,Season,MusicAlbum,Audio,Person` | Comma-separated |
| `ExcludeItemTypes` | same as above | |
| `Limit` | integer | Page size |
| `StartIndex` | integer | Pagination offset |
| `ParentId` | item id | Restrict to a library or folder |
| `MediaTypes` | `Video,Audio,Photo,Book` | |
| `searchTerm` | string | Server-side search (case-insensitive, matches title) |
| `PersonIds` | comma-separated ids | Filter items featuring specific people |
| `GenreIds` | comma-separated ids | Filter by genre |
| `StudioIds` | comma-separated ids | Filter by studio |
| `Years` | comma-separated years | Filter by production year |
| `HasTmdbId` | `true` | Only items with a TMDB match |

---

## Library browsing

### Get items **[used]**
```
GET /Items?userId={userId}
    &Recursive=true
    &IncludeItemTypes=Movie,Series
    &Fields=Overview,Genres,People
    &EnableUserData=true
    &SortBy=SortName
    &SortOrder=Ascending
    &Limit=50&StartIndex=0
```

### The user's libraries **[used]** (verified live 2026-12-15)
```
GET /UserViews?userId={userId}
```
`{ "Items": [...] }`: the libraries the user can see, **in the order the server shows them**
(the user's own order from their display settings). Each has `Id`, `Name` and `CollectionType`:
`tvshows`, `movies`, `music`, `boxsets`, `playlists`, … (`books`, `photos`, `homevideos`,
`musicvideos`; a mixed library has none). Libraries are `CollectionFolder`s; the Playlists view
is `Type: "UserView"`. `get_user_views`; the sidebar's Library with Settings → Library shows =
the server's libraries (libraries.rs).

One library's items: the usual queries with `ParentId={libraryId}&Recursive=true`:
```
GET /Items?userId={userId}&ParentId={libraryId}&Recursive=true&IncludeItemTypes=Movie
GET /Artists/AlbumArtists?userId={userId}&ParentId={libraryId}
```
- Two film libraries split the server's whole `IncludeItemTypes=Movie` list between them (the
  sum matched exactly); `/Artists/AlbumArtists` honours `ParentId` too. `get_library_item_ids`.
- **Inside the Playlists view `IncludeItemTypes` is ignored** — every type returned the same
  playlists — so that view isn't narrowed; its items are the user's playlists anyway.
- A collection can belong to a film library: `ParentId={films}&IncludeItemTypes=BoxSet` returned
  all but one of the Collections library's sets. Fjord never narrows Collections (the Collections
  library is every set).

### Single item detail **[used]** (via `on_open_detail`)
```
GET /Items/{itemId}?userId={userId}
    &Fields=Overview,People,Chapters,MediaStreams,Genres,Studios,ExternalUrls
    &EnableUserData=true
```
Returns full item including `UserData`, `People[]`, `Chapters[]`, `MediaStreams[]`.

**Its `UserData` can be old (12.4, seen live 2026-12-24).** The server answers this route from the copy
of the item it keeps in memory (`UserDataManager.GetUserData` reads `item.UserData`), while lists read
the database; saving a position updates only the copy it was saved through. An episode was in
`Filters=IsResumable` and had no position here. Read a resume position from a list: `/Items?Ids={itemId}`
with the same `Fields` (`get_item_with_position`). With `Fields=…` both have the same fields, except
`Trickplay` (its own request) and an artist's `ChildCount`. The list leaves out alternate versions.

### Trailers **[used]** (verified live 2026-10-13, server 10.11.11)
- `RemoteTrailers`: `[{ "Url", "Name" }]` — list queries return it only with
  `Fields=RemoteTrailers`; the single-item detail sends it anyway. On the verified server 586 of
  617 movies and 19 of 188 series had entries, all `https://www.youtube.com/watch?v=…`; movies
  average ~6 entries (names: "…Trailer…" 1,168, "Teaser" 194, the rest mostly "TV Spot",
  "In Cinemas", promos); **series entries have no `Name`**. The first entry is a "Trailer" for
  505 of the 586 movies.
- `LocalTrailerCount`: trailer files stored with the item — with `Fields=LocalTrailerCount` on
  list queries, sent by default on the single-item detail. 0 for every item on the verified server.
- `GET /Items/{itemId}/LocalTrailers?userId={userId}` → bare JSON array of playable items (the
  10.9+ route); the old `GET /Users/{userId}/Items/{itemId}/LocalTrailers` answers too. Both
  return `200 []` for an item without trailer files — the non-empty case is not verified live.

### Trickplay thumbnails **[used]** (verified live 2026-10-14, server 10.11.11)
- `Trickplay` on an item: `{ "<mediaSourceId>": { "<width>": { "Width", "Height", "TileWidth",
  "TileHeight", "ThumbnailCount", "Interval", "Bandwidth" } } }` — list queries return it with
  `Fields=Trickplay` (an item without generated images gets an empty object `{}`); the single-item detail
  (`/Users/{uid}/Items/{id}` or `/Items/{id}?userId=`) sends it anyway. Verified example:
  key = the item's own id (its only media source), width "320": 320×180 thumbnails, one every
  `Interval` = 10000 ms, `TileWidth` × `TileHeight` = 10 × 10 per tile, `ThumbnailCount` 2.
- Tiles: `GET /Videos/{itemId}/Trickplay/{width}/{index}.jpg?mediaSourceId=` → `image/jpeg`;
  answers without `mediaSourceId` too; 404 past the last tile. **A tile image is the full grid
  size** (3200×1800 for 10 × 10 × 320×180) even when only its first cells are used. Thumbnail
  n (time n × Interval) is in tile n / (TileWidth × TileHeight), cell row-major.
- Generation is a server option (per library) plus the "Generate Trickplay Images" task; until it
  has run for an item the object is empty.

### Continue watching **[used]**
```
GET /Items?userId={userId}
    &Filters=IsResumable
    &MediaTypes=Video
    &Recursive=true
    &Limit=15
```

### Next up (cross-series) **[used]**
```
GET /Shows/NextUp
    ?UserId={userId}
    &Fields=Overview
    &Limit=15
```

### Next up for a specific series **[used]**
```
GET /Shows/NextUp?SeriesId={seriesId}&UserId={userId}
```
Returns the single next unwatched episode. Used for auto-advance and Enter on
series cards.

### Recently added **[used]**
```
GET /Items?userId={userId}
    &Filters=IsUnplayed
    &SortBy=DateCreated
    &SortOrder=Descending
    &IncludeItemTypes=Movie   (or Series, Episode)
    &Recursive=true
    &Limit=15
```

### Not watched (random selection)
```
GET /Items?userId={userId}
    &Filters=IsUnplayed
    &SortBy=Random
    &IncludeItemTypes=Movie
    &Recursive=true
    &Limit=15
```
**[used]** for Movies only. For `IncludeItemTypes=Series`, `IsUnplayed` means "not fully
watched" (it matches `UserData.Played == false`, so half-watched series are included) and is
slow — 2–7 s on a 188-series library, the recursive played check runs per series. Fjord's
"Not watched" TV row is picked client-side instead (next section).

### Series played share: `UserData.PlayedPercentage` **[used]** (verified live 2026-10-13)
Sent for series **only when `Fields` includes `RecursiveItemCount`** — with `Fields=UserData`
alone it is absent (0 of 188 series); with `UserData,RecursiveItemCount` all 188 had it
(95 × 0, 16 partial, 77 × 100). No measurable cost on the series list (~0.6 s either way).
Server side (`Folder.FillUserDataDtoValues`): `PlayedPercentage = played / total × 100`,
`UnplayedItemCount = total − played`, `Played = played ≥ total`. A half-watched episode is not
played, so a series whose only activity is an in-progress episode still reports 0 — Fjord
also excludes series that have an episode in Continue Watching or Next Up.

### A song's format and quality **[used]** (verified live 2026-10-17)
With `Fields=MediaStreams` an `Audio` item carries a top-level `Container` (`"flac"`, `"mp3"`,
`"ogg"`) and `MediaStreams`: one `Type:"Audio"` entry with `Codec` (`"flac"`, `"mp3"`,
`"vorbis"`), `BitRate` (bit/s — 824095 for a 16/44.1 FLAC, 256000 MP3, 96000 Vorbis),
`SampleRate` (Hz) and `BitDepth` (lossless only; null for MP3/Vorbis), plus an
`EmbeddedImage` (the cover, `mjpeg`) and a `Lyric` entry. Requested on the album, playlist and
folder track lists; `get_item_detail` already includes MediaStreams.
`MediaItem::audio_quality()` → "FLAC 16/44.1" / "MP3 256 kbps" (rows, music bar),
"FLAC · 16-bit / 44.1 kHz" (Now Playing).

### An artist folder's loose tracks **[used]** (verified live 2026-10-17)
```
GET /Items?userId={userId}
    &ParentId={artistId}&IncludeItemTypes=Audio&Recursive=false
    &Fields=RunTimeTicks,UserData,IndexNumber,ParentIndexNumber,AlbumArtist,Album
    &SortBy=SortName&SortOrder=Ascending
```
Audio files lying directly in an artist's folder (`<library>/Various Artists/<file>.flac`, no
album folder) are children of the MusicArtist item: `ParentId` = the artist. If their tags carry
no Album/Artist/AlbumArtist (the server's case: `Album`/`AlbumId` null, `ArtistItems` and
`AlbumArtists` empty), they're in no album, and `ArtistIds=` / `AlbumArtistIds=` queries for that
artist leave them out — only `ParentId` finds them. Non-recursive: the artist folder's album
folders come back as `MusicAlbum` children and are skipped by `IncludeItemTypes=Audio`. An artist
known only from tags (no folder) has no children here. `get_folder_tracks`; the artist page's
Tracks list.

### Similar / related items
```
GET /Items/{itemId}/Similar?userId={userId}
    &Limit=12
    &Fields=Overview
```

### Server-side search **[used]**
```
GET /Items?userId={userId}
    &SearchTerm=<words>
    &Recursive=true
    &IncludeItemTypes=Episode
    &EnableUserData=true
    &EnableTotalRecordCount=false
    &Limit=24
```
`search_items`, one type per request: with several types the limit is for all of them together, and
one kind can take it all. Verified live on 12.4 (2026-12-31) for `Episode`, `Audio`, `MusicAlbum`,
`MusicArtist`, `Playlist`, `BoxSet` and `Movie`; people need `/Persons` (below). What it finds: names,
sort names and original titles that have the words **as one piece**. Capital letters and signs don't
matter and the last word can be unfinished, but words in another order find nothing, and only the name
is looked at (an album's name finds no songs). 90–250 ms each; six at the same time took 170 ms.
Debounce typing (Fjord: 250 ms).

---

## TV shows

### Season list **[used]**
```
GET /Shows/{seriesId}/Seasons
    ?UserId={userId}
    &Fields=Overview
    &EnableUserData=true
```

### Episode list **[used]**
```
GET /Shows/{seriesId}/Episodes
    ?UserId={userId}
    &SeasonId={seasonId}
    &Fields=Overview
    &EnableUserData=true
```

### Episode list for a whole series (all seasons)
```
GET /Shows/{seriesId}/Episodes
    ?UserId={userId}
    &Fields=Overview
    &EnableUserData=true
```
Omit `SeasonId` to get all episodes across all seasons in one call.

---

## Images

Base URL: `{server}/Items/{itemId}/Images/{type}`

| Type | Notes |
|---|---|
| `Primary` | Poster (portrait). Series, movies, episodes. **[used]** |
| `Backdrop/0` | Wide backdrop. Index 0 = first backdrop. **[used]** |
| `Backdrop/{n}` | Additional backdrops (carousel) |
| `Thumb` | Thumbnail / wide card image. Episodes use this. |
| `Logo` | Transparent logo overlay. Good for hero banners. |
| `Banner` | Wide banner strip. Older Kodi-style art. |
| `Art` | Fan art (square). |
| `Disc` | Disc art. |

Useful query parameters:
```
?maxWidth=400&quality=90          — resize + compress server-side
?fillWidth=400&fillHeight=600     — fit within box, no crop
?tag=<imageTag>                   — cache-busting; use tag from item response
```

The `tag` from the item's `ImageTags.Primary` ensures the browser/client cache
is invalidated when the image changes on the server.

---

## Playback

### Direct play URL **[used]**
```
GET /Videos/{itemId}/stream
    ?static=true
    &ApiKey={token}
    &MediaSourceId={itemId}
```
Streams the original file with no transcoding. Use for local network where
bandwidth is not a constraint. The endpoint has no `[Authorize]` (10.11, 12.2), so the key isn't
checked today — Fjord sends it as `ApiKey=` (read on 10.8+ and 12.x; `api_key=` only with the legacy
switch) in case a later version checks it. `redact_api_key` hides both forms in the log.

### HLS adaptive stream (transcoding)
```
GET /Videos/{itemId}/master.m3u8
    ?api_key={token}
    &VideoCodec=h264
    &AudioCodec=aac
    &MaxStreamingBitrate=20000000
```
Server transcodes to HLS. Useful for remote access or unsupported codecs.

### Playback info (codec / container details)
```
POST /Items/{itemId}/PlaybackInfo
    ?UserId={userId}

{ "DeviceProfile": { ... } }
```
Returns available `MediaSources` with codec, container, bitrate, stream info.
Use to decide direct-play vs transcode before starting.

### Report playback started **[used]**
```
POST /Sessions/Playing
{ "ItemId": "...", "MediaSourceId": "...", "PlayMethod": "DirectPlay",
  "PositionTicks": 0, "IsPaused": false, "IsMuted": false,
  "PlaySessionId": "..." }
```

### Report progress **[used]**
```
POST /Sessions/Playing/Progress
{ "ItemId": "...", "PositionTicks": 12340000, "IsPaused": false, ... }
```
Call every 10–30 seconds during playback. Jellyfin uses this to update
`UserData.PlaybackPositionTicks`.

### Report stopped **[used]**
```
POST /Sessions/Playing/Stopped
{ "ItemId": "...", "PositionTicks": 12340000, "PositionTicks": ..., ... }
```
Jellyfin marks the item as fully played if position is within ~90% of runtime.

---

## User data mutations

### Mark as played
```
POST /UserPlayedItems/{itemId}?userId={userId}
```
Sets `UserData.Played = true` and records `UserData.LastPlayedDate`. Returns
updated `UserData`.

### Mark as unplayed
```
DELETE /UserPlayedItems/{itemId}?userId={userId}
```

### Favorite
```
POST /UserFavoriteItems/{itemId}?userId={userId}
```

### Unfavorite
```
DELETE /UserFavoriteItems/{itemId}?userId={userId}
```

### Update user data directly
```
POST /UserItems/{itemId}/UserData?userId={userId}
{ "PlaybackPositionTicks": 12340000, "Played": false, "IsFavorite": false }
```

---

## People / cast

### Items featuring a person
```
GET /Items?userId={userId}
    &PersonIds={personId}
    &IncludeItemTypes=Movie,Series
    &Recursive=true
    &SortBy=SortName
```

### Person detail
```
GET /Persons/{personId}
```
Returns name, overview, birth date, image tags.

### Person image
```
GET /Items/{personId}/Images/Primary
```

### Search the person catalog by name **[used]**
```
GET /Persons
    ?SearchTerm={name}
    &UserId={userId}
    &Fields=ProviderIds
    &Limit=8
```
Finds like `/Items?SearchTerm=` (Search asks for 24). The items are `Type: "Person"`, most with a
`Primary` image; `/Items?Ids={personId}` returns them too.

**Real bug, live-diagnosed 2026-08-19** — `Person` items are NOT part of the
recursive library-folder tree `GET /Items` walks. The
obvious-looking `GET /Items?IncludeItemTypes=Person&
Recursive=true&SearchTerm=...` (what this project originally shipped, having
never live-verified it) unconditionally returns zero results regardless of
`SearchTerm`/`NameStartsWith`/anything else — there's nothing for
`Recursive=true` to recurse into. `/Persons` is a genuinely separate,
dedicated endpoint for this, confirmed live to work correctly — both
`SearchTerm` (PascalCase, matching every other param in this reference) and
lowercase `searchTerm` returned real substring matches in the same live
test, consistent with ASP.NET Core's case-insensitive query-string binding;
`SearchTerm` PascalCase is what this project actually uses, for consistency
with every other param name. Response envelope is the same `{Items,
TotalRecordCount, StartIndex}` shape as `/Items`.

---

## Chapters

Chapters are embedded in the item detail response when `Fields=Chapters` is
requested. They are **not** a separate endpoint.

```json
"Chapters": [
  { "StartPositionTicks": 0, "Name": "Opening", "ImageTag": "..." },
  { "StartPositionTicks": 1800000000, "Name": "Chapter 2", "ImageTag": "..." }
]
```

### Chapter thumbnail image
```
GET /Videos/{itemId}/Chapters/{index}/Images
```
Or using the item images endpoint with type `Chapter`:
```
GET /Items/{itemId}/Images/Chapter/{index}?tag={imageTag}
```

---

## SyncPlay

SyncPlay lets multiple clients watch the same content in sync. Requires a
WebSocket connection alongside the REST calls.

### Playlists

- `GET /Items?userId=…&IncludeItemTypes=Playlist&Recursive=true&Fields=ChildCount` — all playlists. `MediaType` ("Audio"/"Video") distinguishes music playlists; filter client-side.
- `GET /Playlists/{playlistId}/Items?UserId=…` — entries in playlist order. Each item carries `PlaylistItemId` — the *entry* id, required for removal (one track can appear twice).
- `POST /Playlists` — JSON body `{ "Name", "Ids": [itemIds], "UserId", "MediaType": "Audio" }` → `{ "Id" }`.
- `POST /Playlists/{playlistId}/Items?Ids=a,b,c&UserId=…` — append items.
- `DELETE /Playlists/{playlistId}/Items?EntryIds=x,y` — remove entries (PlaylistItemIds, NOT item ids).

## WebSocket connection **[used]** (verified live 2026-10-22, server 12.2.0)
```
GET wss://{server}/socket?deviceId={deviceId}
Authorization: MediaBrowser … Token="<token>"
```
On 12.x `?api_key=` gets **403** (legacy authorization off); the `Authorization` header on the
upgrade request gets 101. Since 10.8 the socket is authorized by `AuthService.Authenticate`
(`WebSocketManager`), so the header works on every 10.8+ server; 10.7 read only `api_key` there.
Messages (`LibraryChanged` with `ItemsAdded/Updated/Removed`, `UserDataChanged` with `UserDataList`,
`ForceKeepAlive`/`KeepAlive`) have the same shape in 10.11 and 12.2 — 12.x only batches them
(a batch closes after its window or 2000 items).
All SyncPlay real-time events (play/pause/seek/buffer from other clients) arrive
as WebSocket messages with `MessageType: "SyncPlayGroupUpdate"`.

### Create a group
```
POST /SyncPlay/New
{ "GroupName": "Movie Night" }
```

### List available groups
```
GET /SyncPlay/List
```

### Join a group
```
POST /SyncPlay/Join
{ "GroupId": "..." }
```

### Leave a group
```
POST /SyncPlay/Leave
```

### Set what's playing (group admin)
```
POST /SyncPlay/SetPlaylistItem
{ "PlaylistItemId": "..." }
```

### Report buffer state
```
POST /SyncPlay/Buffering
{ "When": "<ISO8601>", "PositionTicks": 12340000, "IsPlaying": false }
```
Call when playback stalls waiting for data. Other clients will pause to wait.

### Report ready to play
```
POST /SyncPlay/ReadyToPlay
{ "When": "<ISO8601>", "PositionTicks": 12340000, "IsPlaying": true }
```

### Keep-alive ping
```
POST /SyncPlay/Ping
{ "Ping": 42 }   // round-trip latency in ms
```

---

## Plugins

Plugins extend the Jellyfin server API. Check `GET /Plugins` to see what's
installed on the server before calling plugin-specific endpoints.

### Media segments **[used]** (verified 2026-10-23: source 10.10 / 10.11 / 12.2, live on 12.2.0)
Jellyfin's own skippable segments, filled by providers such as Intro Skipper. Fjord asks this first.
```
GET /MediaSegments/{itemId}            [Authorize]; optional ?includeSegmentTypes=
```
Returns a QueryResult: `{"Items":[{"Id","ItemId","Type":"Intro","StartTicks":682357067,"EndTicks":1289618292}, …]}`.
`Type`: Unknown, Commercial, Preview, Recap, Outro, Intro (strings); ticks are 100 ns. 404 when the
item doesn't exist — and on 10.9, which has no such route. Fjord maps Intro → intro, Outro → credits
(`EpisodeTimestamps::from_media_segments`) and falls back to the plugin's own endpoint below when this
has nothing usable.

### Intro Skipper **[used — fallback]**
Detects intro and credits segments in TV episodes. Plugin v2+ uses a single combined endpoint.
**Intro Skipper 12.0.5 (for Jellyfin 12) no longer has it** — 404 for every episode, while
`/MediaSegments/{id}` returns the same times (the user's Skip Intro disappeared with the 12.2 update).
```
GET /Episode/{itemId}/Timestamps
```
Returns:
```json
{
  "Introduction": { "Start": 15.0, "End": 90.0 },
  "Credits":      { "Start": 1200.0, "End": 1260.0 },
  "Recap": ..., "Preview": ..., "Commercial": ...
}
```
`End > 0` means the segment was detected. Returns 404 if the plugin is absent or the episode has not been analyzed — handle gracefully.

### Bonfire / JellyProfiles **[used]** (verified 2026-12-23: source 1.0.0–2.1.4, live on 2.1.4)
`/plugins/profiles/*`, client in `fjord-api/src/bonfire.rs`. The plugin's `docs/developer-api.md` is mostly right, except that keys are PascalCase.
- `GET /form-options` → `Libraries`, `Ratings`, `Avatars`, `TimeZones`. New in 1.9.0.5; it replaces `/libraries`, `/ratings`, `/avatars` and `/timezones`, which are gone (404 or 405).
- `POST /update`, libraries: `enabledFolders` is that list (`[]` = none), `allLibraries: true` is every library, both together are a 400. Neither: 2.0 (from 1.9.0.1) keeps what the profile has, 1.x gives every library.
- `POST /update` and `/create`, age limit: `maxParentalRating` is a score as text (from `form-options`' `Ratings.Ratings[].Score`), `""` = none of its own; a name is a 400 (1.x: silently no limit). Left out of an update: kept from 1.9.0.1 on, removed before that (up to 1.7.5, except 1.7.3.1) — so Fjord saves no existing profile without `form-options`' `Ratings`. The current one is only in the Jellyfin user's policy (`GET /Users/{id}`), not in Bonfire's answers.
- `POST /update`, devices: `allowedDeviceIds: []` = any device; left out = keep.
- `GET /list`: `AllLibraries: true` means `EnabledFolders` is out of date and not what applies.
- `GET /info` needs no sign-in and has the version.

### Playback Reporting
Records detailed watch history and generates statistics.
```
GET /UserActivity?userId={userId}&days=30
GET /PlaybackReport?userId={userId}
```

### Trakt
Syncs watched status and ratings with Trakt.tv. No client-side API calls
needed — sync is server-initiated. Check sync status via:
```
GET /Trakt/Users/{userId}/SyncStatus
```

### Open Subtitles / Subtitle providers
```
GET /Items/{itemId}/RemoteSearch/Subtitle?language=en
POST /Items/{itemId}/RemoteSubtitles/{subtitleId}   — download and attach
```

### Fanart.tv / Artwork providers
Extra artwork (logos, clearart, disc art) is fetched by the server and stored
as additional image types. Access via the standard Images endpoint with the
relevant type (`Logo`, `Art`, `Disc`).

---

## WebSocket events

Beyond SyncPlay, the Jellyfin WebSocket pushes real-time events useful for a
live UI:

| `MessageType` | Trigger |
|---|---|
| `LibraryChanged` | Item added, removed, or metadata updated |
| `UserDataChanged` | Played state, position, or favorite changed (e.g. from another client) |
| `Sessions` | Another session started, stopped, or changed state |
| `ActivityLogEntry` | Server activity log |
| `ScheduledTaskEnded` | Background scan/task completed |
| `ServerShuttingDown` | Server is about to stop |
| `ServerRestarting` | Server is about to restart |

`UserDataChanged` **[used]** (12.4 source, `UserDataChangeNotifier`): sent to all of the user's
sessions, Fjord's own changes included, when playback starts and stops and when played/favorite is
set — **not** for the progress saves in between, so another device's position arrives when it stops.
Batched for 500 ms; each changed item comes with its parent. An entry has `PlayedPercentage` beside
`PlaybackPositionTicks`: position / length × 100 for a film or episode (missing at position 0), the
share of items played for a series or folder.

### WebSocket reliability caveats

Jellyfin's WebSocket has well-documented reliability problems that affect how
much you should rely on it:

- **Connections silently drop** and don't always reconnect
  ([jellyfin-androidtv #3461](https://github.com/jellyfin/jellyfin-androidtv/issues/3461)).
  Even first-party clients work around this by reconnecting on a timer.
- **Only the last connected client receives messages** when multiple clients
  share a session ([jellyfin #11755](https://github.com/jellyfin/jellyfin/issues/11755)).

**Recommendation:** Don't build the data model around WebSocket push. Use it
as a lightweight enhancement on top of polling/manual refresh. The reliable
baseline for Fjord is:
1. Fresh `GET /Items?Ids={itemId}` (`get_item_with_position`, not `/Items/{itemId}`) immediately
   before `start_playback` for accurate `PlaybackPositionTicks`.
2. Manual `fetch_home_data` after `on_stop_playback` to refresh Continue Watching.
3. Polling timer for Not Watched rows.
4. Home and the open film/episode page fetched again after a reconnect (`ws.rs`'s `catch_up`).

---

## Non-obvious behaviors

- **Fields are opt-in.** `Overview`, `People`, `Chapters`, `MediaStreams` are
  all omitted from list responses unless you add them to `&Fields=`. The full
  item detail endpoint (`/Items/{id}`) returns more by default but still not
  everything.

- **`UserData` requires `EnableUserData=true`** on list endpoints. The single
  item endpoint (`/Items/{id}`) includes it by default.

- **Image tags are cache keys.** The `ImageTags.Primary` value changes when the
  poster is updated on the server. Always append `?tag={imageTag}` so clients
  invalidate their cache when art changes.

- **`PlaybackPositionTicks` updates asynchronously.** After
  `POST /Sessions/Playing/Stopped`, the position may not immediately reflect in
  a subsequent `GET /Items/{itemId}?userId=`. Add a short delay (~250 ms)
  before re-fetching user data after stopping.

- **`Played` is set automatically** when the reported stop position is within
  ~90% of `RunTimeTicks`. You don't need to call `POST /PlayedItems` manually
  for normal watching — only for explicit mark-as-played actions.

- **`SortBy=Random` is re-randomised on every request.** There is no seed
  parameter. Two calls with identical parameters return different orderings.

- **Pagination is 0-indexed.** `StartIndex=0` is the first page. Total count
  is in `TotalRecordCount` of the response envelope.

- **`SeriesId` on episodes.** Episode items carry a `SeriesId` field pointing
  to their parent series. Use this to fetch the series poster for episode cards
  rather than the episode thumbnail.

- **Special values in `IncludeItemTypes`.** `"Season"` and `"Episode"` only
  appear in results when `ParentId` or `SeriesId` is set, or when
  `Recursive=true` is combined with a specific type. Querying all episodes
  across the whole library without a series filter can be very slow on large
  servers.

- **No server-side "find item by external provider id" query.** Confirmed
  against Jellyfin's own `ItemsController` source — `hasTmdbId`/`hasImdbId`/
  `hasTvdbId` exist but are presence-only booleans, not value-matching
  filters (nothing like an `AnyProviderIdEquals=Tmdb.12345` parameter).
  Matching a TMDB id (e.g. a Seerr/Discover search result) back to a local
  library item has to be done client-side, scanning `ProviderIds` on
  already-fetched items — see `discover.rs::find_local_item` in Fjord for
  the concrete implementation (movies/series only; `get_all_movies`/
  `get_all_series` and the WS delta-sync upsert path all request
  `ProviderIds` in their `Fields=` for exactly this reason).
