// ── fjord-api · client.rs ────────────────────────────────────────────────────
//   JellyfinClient  HTTP client wrapper (server URL, user_id, token, device_id); 30 s request
//                   timeout; api_url keeps a reverse-proxy base path; user_api_url adds ?userId= for
//                   the user-scoped routes (/Items, /Items/{id}, /Items/Latest, /UserViews,
//                   /UserPlayedItems, /UserFavoriteItems — Jellyfin 10.9+; no /Users/{id}/… aliases)
//     library       get_all_items, get_all_movies, get_all_series (paginated), get_item_detail,
//                   get_item_with_position (the same from a list request: /Items/{id} can have an
//                   old resume position — for playing and Resume), search_items (one type's, by
//                   name), get_similar_items, get_all_boxsets, get_boxset_items,
//                   get_person_filmography, search_persons_by_name (GET /Persons),
//                   get_items_by_ids (chunked Ids= batches, light Fields — WS delta merge),
//                   get_items_by_ids_detailed (same, get_item_detail's Fields — detail cache)
//     images        fetch_poster_bytes, fetch_backdrop_bytes
//     seasons       get_seasons (with IndexNumber), get_season_episodes, get_series_episodes
//                   (all episodes, airing order)
//     home data     get_continue_watching, get_next_up, get_latest (grouped "Latest Media", incl.
//                   played), get_unwatched, get_recently_added_collections,
//                   get_unwatched_collections
//     music         get_latest_music (Views → music ParentId; Latest ignores
//                   IncludeItemTypes=Audio), get_recently_played_albums, get_album_tracks (disc,
//                   then track), get_album_artists, get_artist_albums, get_folder_tracks (an
//                   artist folder's loose tracks), get_all_albums, get_lyrics
//     libraries     get_user_views (/UserViews: the user's libraries + CollectionType, in order),
//                   get_library_item_ids (one library's ids of a type — narrows a type's full list)
//     playlists     get_all_playlists (audio only), get_playlist_items (with PlaylistItemId),
//                   create_playlist, add_to_playlist, remove_from_playlist (EntryIds)
//     favorites     get_favorites(item_types)
//     playback      direct_play_url (token as ApiKey= — 12.x ignores api_key=; the endpoint
//                   doesn't check it today), report_playback_start/progress/stopped
//     trailers      get_local_trailers (GET /Items/{id}/LocalTrailers?userId=); RemoteTrailers +
//                   LocalTrailerCount come with get_item_detail / get_items_by_ids_detailed
//     trickplay     get_trickplay_info (Items?Ids=&Fields=Trickplay), get_trickplay_tile
//                   (GET /Videos/{id}/Trickplay/{width}/{index}.jpg?mediaSourceId=)
//     user actions  mark_played, mark_unplayed, set_favorite, unset_favorite
//     plugins       get_episode_timestamps (GET /MediaSegments/{id}, 10.10+; else Intro Skipper's
//                   /Episode/{id}/Timestamps — intro, credits, recap, preview, commercial),
//                   get_next_up_for_series
//     auth          logout (POST /Sessions/Logout — revokes this client's token), check_auth,
//                   get_user_info (GET /Users/{id} — display name)
//     server        get_system_info (/System/Info/Public), get_plugins (best-effort: empty on any
//                   failure; a 403 for a non-admin logs at debug)
//     websocket     ws_url() → ws[s]://host/socket?deviceId=… — authorized by auth_header() as the
//                   request's Authorization header (12.2 refuses api_key= there)
//   auth_header     auth::anonymous_auth_header (Client/Device/DeviceId/real Version) + Token
//   Fields          ProviderIds on detail/boxset/filmography/by-ids fetches (TMDB resolution);
//                   MediaStreams on the track lists (album, playlist, folder) — the songs' format/quality;
//                   MediaStreams on get_item_detail, get_items_by_ids_detailed (keep in sync),
//                   get_next_up_for_series and get_series_episodes (video_stream_info() before
//                   playback); RecursiveItemCount on get_all_series and get_items_by_ids (makes
//                   Jellyfin send UserData.PlayedPercentage)
// ─────────────────────────────────────────────────────────────────────────────
use anyhow::Result;
use reqwest::StatusCode;
use serde_json::json;
use tracing::{debug, warn};
use url::Url;

use crate::models::{
    EpisodeTimestamps, ItemsResponse, MediaItem, MediaSegmentsResponse, PluginInfo, SystemInfo,
    TrickplayInfo, UserDto,
};

#[derive(Clone)]
pub struct JellyfinClient {
    pub(crate) http: reqwest::Client,
    pub server_url: Url,
    pub user_id: String,
    pub token: String,
    pub device_id: String,
}

impl JellyfinClient {
    pub fn new(server_url: Url, user_id: String, token: String, device_id: String) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()?;
        Ok(Self {
            http,
            server_url,
            user_id,
            token,
            device_id,
        })
    }

    /// Ends this session on the server: `POST /Sessions/Logout` revokes the
    /// token this client uses (jellyfin/jellyfin SessionController →
    /// `SessionManager.Logout(token)`, verified 2026-10-09).
    pub async fn logout(&self) -> Result<()> {
        let url = self.api_url("/Sessions/Logout")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "HTTP {status}: {}",
                body.chars().take(200).collect::<String>()
            );
        }
        Ok(())
    }

    // pub: fjord-app's WebSocket connect sends it too (Jellyfin 12.2 refuses `api_key=` there);
    // bonfire.rs's own `impl JellyfinClient` block uses it as well.
    pub fn auth_header(&self) -> String {
        format!(
            r#"{}, Token="{}""#,
            crate::auth::anonymous_auth_header(&self.device_id),
            self.token
        )
    }

    /// Build an endpoint URL preserving any base path on the server URL: `Url::join("/Users/…")`
    /// with a leading slash drops the base path (breaking reverse-proxy subpaths like
    /// `https://host/jellyfin`). Ensures a trailing slash on the base, then joins relative.
    pub(crate) fn api_url(&self, path: &str) -> Result<Url> {
        let mut base = self.server_url.clone();
        if !base.path().ends_with('/') {
            let p = format!("{}/", base.path());
            base.set_path(&p);
        }
        Ok(base.join(path.trim_start_matches('/'))?)
    }

    /// `api_url` + `?userId=` — the user-scoped routes (`/Items`, `/Items/{id}`, `/Items/Latest`,
    /// `/UserViews`, `/UserPlayedItems/{id}`, `/UserFavoriteItems/{id}`; Jellyfin 10.9+). They replace
    /// the `/Users/{userId}/…` forms, which 12.x keeps only as obsolete aliases.
    fn user_api_url(&self, path: &str) -> Result<Url> {
        let mut url = self.api_url(path)?;
        url.query_pairs_mut().append_pair("userId", &self.user_id);
        Ok(url)
    }

    /// Returns all movies and episodes across all libraries, sorted by name.
    /// Fetches the first page to get total count, then remaining pages in parallel.
    pub async fn get_all_items(
        &self,
        on_progress: impl Fn(usize) + Send + Clone + 'static,
    ) -> Result<Vec<MediaItem>> {
        const PAGE: usize = 1000;

        let first = self.get_items_response(0, PAGE).await?;
        let total = first.total_record_count as usize;
        let mut all = first.items;
        on_progress(all.len());

        if all.len() >= total {
            return Ok(all);
        }

        let loaded = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(all.len()));
        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut set = tokio::task::JoinSet::new();
        let mut start = PAGE;
        while start < total {
            let this = self.clone();
            let on_p = on_progress.clone();
            let loaded = std::sync::Arc::clone(&loaded);
            let sem = std::sync::Arc::clone(&sem);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                let page = this.get_items_page(start, PAGE).await?;
                let n =
                    loaded.fetch_add(page.len(), std::sync::atomic::Ordering::Relaxed) + page.len();
                on_p(n);
                Ok::<Vec<MediaItem>, anyhow::Error>(page)
            });
            start += PAGE;
        }

        while let Some(res) = set.join_next().await {
            all.extend(res??);
        }

        all.sort_by_cached_key(|i| i.name.to_lowercase()); // case-insensitive (CR10-24)
        Ok(all)
    }

    async fn get_items_response(&self, start_index: usize, limit: usize) -> Result<ItemsResponse> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", "Movie,Episode")
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending")
            .append_pair(
                "Fields",
                "Overview,RunTimeTicks,SeriesId,SeriesName,IndexNumber,ParentIndexNumber,ProductionYear,UserData",
            )
            .append_pair("StartIndex", &start_index.to_string())
            .append_pair("Limit", &limit.to_string());

        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?)
    }

    async fn get_items_page(&self, start_index: usize, limit: usize) -> Result<Vec<MediaItem>> {
        Ok(self.get_items_response(start_index, limit).await?.items)
    }

    /// Paginated fetch for a single item type with custom fields. Fetches the first page to get the
    /// total count, then remaining pages in parallel (4 concurrent). Guarantees all items are
    /// returned regardless of the server's MaxPageSize.
    async fn get_all_paged(&self, include_types: &str, fields: &str) -> Result<Vec<MediaItem>> {
        const PAGE: usize = 1000;

        let first = self
            .get_typed_page_response(0, PAGE, include_types, fields)
            .await?;
        let total = first.total_record_count as usize;
        let mut all = first.items;

        if all.len() >= total {
            all.sort_by_cached_key(|i| i.name.to_lowercase()); // case-insensitive (CR10-24)
            return Ok(all);
        }

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut set = tokio::task::JoinSet::new();
        let mut start = PAGE;
        while start < total {
            let this = self.clone();
            let it = include_types.to_string();
            let fi = fields.to_string();
            let sem = std::sync::Arc::clone(&sem);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                this.get_typed_page(start, PAGE, &it, &fi).await
            });
            start += PAGE;
        }
        while let Some(res) = set.join_next().await {
            all.extend(res??);
        }

        all.sort_by_cached_key(|i| i.name.to_lowercase()); // case-insensitive (CR10-24)
        Ok(all)
    }

    async fn get_typed_page_response(
        &self,
        start: usize,
        limit: usize,
        include_types: &str,
        fields: &str,
    ) -> Result<ItemsResponse> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", include_types)
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending")
            .append_pair("Fields", fields)
            .append_pair("StartIndex", &start.to_string())
            .append_pair("Limit", &limit.to_string());
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?)
    }

    async fn get_typed_page(
        &self,
        start: usize,
        limit: usize,
        include_types: &str,
        fields: &str,
    ) -> Result<Vec<MediaItem>> {
        Ok(self
            .get_typed_page_response(start, limit, include_types, fields)
            .await?
            .items)
    }

    /// Download raw poster image bytes for a single item.
    pub async fn fetch_poster_bytes(&self, item_id: &str) -> Result<Vec<u8>> {
        let mut url = self.api_url(&format!("/Items/{}/Images/Primary", item_id))?;
        url.query_pairs_mut()
            .append_pair("fillWidth", "280")
            .append_pair("quality", "80");

        let bytes = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;

        Ok(bytes.to_vec())
    }

    /// Full item details including genres, rating, cast, and backdrop tags.
    pub async fn get_item_detail(&self, item_id: &str) -> Result<MediaItem> {
        let mut url = self.user_api_url(&format!("/Items/{item_id}"))?;
        url.query_pairs_mut().append_pair(
            "Fields",
            "Overview,RunTimeTicks,SeriesName,SeasonName,IndexNumber,ParentIndexNumber,\
             ProductionYear,UserData,Genres,OfficialRating,CommunityRating,\
             BackdropImageTags,People,Taglines,Studios,RecursiveItemCount,ProviderIds,\
             MediaStreams,RemoteTrailers,LocalTrailerCount",
        );
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<MediaItem>()
            .await?)
    }

    /// `get_item_detail` for whatever plays the item or shows where to resume it, asked the way the
    /// lists are. Jellyfin answers `/Items/{id}` from the copy of the item it keeps in memory, and
    /// that copy's position can be old (seen on 12.4: saved, still in Continue Watching, missing
    /// here — so playback began at 0:00 and that was saved over it). A list comes from its database.
    /// An item no list has (deleted, or another version of a film) is asked for alone.
    pub async fn get_item_with_position(&self, item_id: &str) -> Result<MediaItem> {
        let listed = self
            .get_items_by_ids_detailed_page(&[item_id.to_string()])
            .await?;
        match listed.into_iter().next() {
            Some(item) => Ok(item),
            None => self.get_item_detail(item_id).await,
        }
    }

    /// Raw bytes of the first backdrop image (index 0), scaled to 1280 px wide.
    pub async fn fetch_backdrop_bytes(&self, item_id: &str) -> Result<Vec<u8>> {
        let mut url = self.api_url(&format!("/Items/{}/Images/Backdrop/0", item_id))?;
        url.query_pairs_mut()
            .append_pair("fillWidth", "1280")
            .append_pair("quality", "80");
        let bytes = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .bytes()
            .await?;
        Ok(bytes.to_vec())
    }

    /// All series in the library.
    pub async fn get_all_series(&self) -> Result<Vec<MediaItem>> {
        // RecursiveItemCount makes Jellyfin include UserData.PlayedPercentage (the "Not watched"
        // TV pick needs it); no measurable cost (~0.6 s for 188 series either way).
        self.get_all_paged(
            "Series",
            "Overview,ProductionYear,UserData,ProviderIds,RecursiveItemCount",
        )
        .await
    }

    /// All seasons for a series.
    pub async fn get_seasons(&self, series_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Shows/{}/Seasons", series_id))?;
        url.query_pairs_mut()
            .append_pair("userId", &self.user_id)
            .append_pair("Fields", "UserData,IndexNumber");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All episodes of a series in airing order (no season filter). Used to
    /// resolve "the episode after X" without server-side state changes.
    pub async fn get_series_episodes(&self, series_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Shows/{}/Episodes", series_id))?;
        url.query_pairs_mut()
            .append_pair("userId", &self.user_id)
            .append_pair("Fields", "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData,RunTimeTicks,MediaStreams");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All episodes for one season.
    pub async fn get_season_episodes(
        &self,
        series_id: &str,
        season_id: &str,
    ) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Shows/{}/Episodes", series_id))?;
        url.query_pairs_mut()
            .append_pair("seasonId", season_id)
            .append_pair("userId", &self.user_id)
            .append_pair("Fields", "Overview,RunTimeTicks,SeriesId,UserData");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Direct-play URL: mpv can open this as-is.
    /// Trailer files stored with an item — `GET /Items/{id}/LocalTrailers?userId=` (verified on
    /// 10.11; the older `/Users/{userId}/Items/{id}/LocalTrailers` answers too). A bare JSON
    /// array of playable items.
    pub async fn get_local_trailers(&self, item_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Items/{}/LocalTrailers", item_id))?;
        url.query_pairs_mut().append_pair("userId", &self.user_id);
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "HTTP {status}: {}",
                body.chars().take(200).collect::<String>()
            );
        }
        Ok(resp.json::<Vec<MediaItem>>().await?)
    }

    /// An item's trickplay renditions (`GET /Items?userId=&Ids=&Fields=Trickplay` — a slim
    /// item, verified on 10.11.11). Empty when the server has none for it.
    pub async fn get_trickplay_info(
        &self,
        item_id: &str,
    ) -> Result<std::collections::HashMap<String, std::collections::HashMap<String, TrickplayInfo>>>
    {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Ids", item_id)
            .append_pair("Fields", "Trickplay");
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "HTTP {status}: {}",
                body.chars().take(200).collect::<String>()
            );
        }
        let items = resp.json::<ItemsResponse>().await?.items;
        Ok(items
            .into_iter()
            .find(|i| i.id == item_id)
            .map(|i| i.trickplay)
            .unwrap_or_default())
    }

    /// One trickplay tile (JPEG): `GET /Videos/{id}/Trickplay/{width}/{index}.jpg?mediaSourceId=`
    /// (verified on 10.11.11; 404 past the last tile).
    pub async fn get_trickplay_tile(
        &self,
        item_id: &str,
        width: u32,
        index: u32,
        media_source_id: &str,
    ) -> Result<Vec<u8>> {
        let mut url = self.api_url(&format!("/Videos/{item_id}/Trickplay/{width}/{index}.jpg"))?;
        url.query_pairs_mut()
            .append_pair("mediaSourceId", media_source_id);
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            anyhow::bail!("HTTP {status}");
        }
        Ok(resp.bytes().await?.to_vec())
    }

    pub fn direct_play_url(&self, item_id: &str) -> String {
        format!(
            "{}/Videos/{}/stream?static=true&ApiKey={}",
            self.server_url.as_str().trim_end_matches('/'),
            item_id,
            self.token
        )
    }

    pub async fn report_playback_start(&self, item_id: &str) -> Result<()> {
        let url = self.api_url("/Sessions/Playing")?;
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "ItemId": item_id, "CanSeek": true, "IsPaused": false }))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn report_playback_progress(
        &self,
        item_id: &str,
        position_ticks: i64,
        is_paused: bool,
    ) -> Result<()> {
        let url = self.api_url("/Sessions/Playing/Progress")?;
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "ItemId": item_id, "PositionTicks": position_ticks, "IsPaused": is_paused }))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn report_playback_stopped(&self, item_id: &str, position_ticks: i64) -> Result<()> {
        let url = self.api_url("/Sessions/Playing/Stopped")?;
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "ItemId": item_id, "PositionTicks": position_ticks }))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Items currently in progress (IsResumable) — for "Continue Watching" rows.
    pub async fn get_continue_watching(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Filters", "IsResumable")
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", "Movie,Episode")
            .append_pair("SortBy", "DatePlayed")
            .append_pair("SortOrder", "Descending")
            .append_pair(
                "Fields",
                "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData",
            )
            .append_pair("Limit", "15");
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?;
        Ok(resp.items)
    }

    /// Next unwatched episode in each series — for "Next Up" rows.
    pub async fn get_next_up(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url("/Shows/NextUp")?;
        url.query_pairs_mut()
            .append_pair("UserId", &self.user_id)
            .append_pair(
                "Fields",
                "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData",
            )
            .append_pair("Limit", "15");
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?;
        Ok(resp.items)
    }

    /// An episode's skippable segments: Jellyfin's `GET /MediaSegments/{id}` first (10.10+ — where
    /// Intro Skipper and other providers put them; Intro Skipper for Jellyfin 12 offers nothing
    /// else), then Intro Skipper's own `GET /Episode/{id}/Timestamps` (Jellyfin 10.9, older plugin
    /// versions). Ok(None) when neither has any: 404 (plugin absent / episode not analyzed) or
    /// another non-success status (logged at warn) — only transport errors bubble up.
    pub async fn get_episode_timestamps(&self, item_id: &str) -> Result<Option<EpisodeTimestamps>> {
        if let Some(ts) = self.get_media_segments(item_id).await? {
            return Ok(Some(ts));
        }
        let url = self.api_url(&format!("/Episode/{}/Timestamps", item_id))?;
        debug!("episode timestamps GET {}", url);
        let resp = self
            .http
            .get(url.clone())
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            debug!("episode timestamps 404: {}", url);
            return Ok(None);
        }
        if !status.is_success() {
            let body = resp.text().await.unwrap_or_default();
            warn!(
                "episode timestamps HTTP {}: {}",
                status,
                body.chars().take(120).collect::<String>()
            );
            return Ok(None);
        }
        Ok(Some(resp.json::<EpisodeTimestamps>().await?))
    }

    /// `GET /MediaSegments/{id}` as timestamps; None when the server has none usable, doesn't
    /// know the route (before 10.10) or answers something else (logged) — the caller falls back.
    async fn get_media_segments(&self, item_id: &str) -> Result<Option<EpisodeTimestamps>> {
        let url = self.api_url(&format!("/MediaSegments/{item_id}"))?;
        let resp = self
            .http
            .get(url.clone())
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            debug!("media segments HTTP {status}: {url}");
            return Ok(None);
        }
        let segments = match resp.json::<MediaSegmentsResponse>().await {
            Ok(r) => r.items,
            Err(e) => {
                warn!("media segments: unreadable answer for {item_id} — {e}");
                return Ok(None);
            }
        };
        let ts = EpisodeTimestamps::from_media_segments(&segments);
        debug!(
            "media segments: {} for {item_id}{}",
            segments.len(),
            if ts.is_none() { " — none usable" } else { "" }
        );
        Ok(ts)
    }

    pub async fn get_next_up_for_series(&self, series_id: &str) -> Result<Option<MediaItem>> {
        let mut url = self.api_url("/Shows/NextUp")?;
        url.query_pairs_mut()
            .append_pair("UserId", &self.user_id)
            .append_pair("SeriesId", series_id)
            .append_pair("Fields", "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData,RunTimeTicks,MediaStreams")
            .append_pair("Limit", "1");
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?;
        Ok(resp.items.into_iter().next())
    }

    /// Jellyfin's "Latest Media" — the same source as the web home rows.
    /// `GroupItems=true` folds new EPISODES into their series (a show surfaces
    /// when a new episode arrives; a single new episode comes back as the
    /// Episode itself), newest first, played items included. Pass "Episode"
    /// for TV, "Movie" for movies, "Audio" for grouped album rows.
    /// NOTE: returns a bare JSON array, not the ItemsResponse envelope.
    pub async fn get_latest(&self, include_types: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items/Latest")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", include_types)
            .append_pair("GroupItems", "true")
            .append_pair("Fields", "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData,ProductionYear,AlbumArtist")
            .append_pair("Limit", "15");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<Vec<MediaItem>>()
            .await?)
    }

    /// Items never started (IsUnplayed, not resumable).  Pass `"Movie"` or `"Episode"` to filter.
    /// Lightweight authenticated probe — just checks if the token is still valid.
    /// Fetches server name and version from the public endpoint (no auth required).
    pub async fn get_system_info(&self) -> Result<SystemInfo> {
        let url = self.api_url("/System/Info/Public")?;
        Ok(self
            .http
            .get(url)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// Every installed server plugin → FjordState.available_plugins (a fast presence check, e.g.
    /// for Bonfire). Best-effort: a non-2xx or parse failure gives an empty list — never required
    /// for playback.
    pub async fn get_plugins(&self) -> Result<Vec<PluginInfo>> {
        let url = self.api_url("/Plugins")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        if !resp.status().is_success() {
            // /Plugins is admin-only: every non-admin profile (Bonfire
            // sub-profiles included) gets a 403 on each login — expected,
            // not worth a warning (2026-10-04).
            if resp.status() == reqwest::StatusCode::FORBIDDEN {
                debug!("get_plugins: 403 — /Plugins needs an admin account");
            } else {
                warn!("get_plugins HTTP {}", resp.status());
            }
            return Ok(Vec::new());
        }
        Ok(resp.json::<Vec<PluginInfo>>().await.unwrap_or_default())
    }

    /// Plain `GET /Users/{id}` — the user's display name, to backfill a blank
    /// ProfileSettings.display_name on auto-login (which never sees a login response). Only id +
    /// name are modeled (UserDto ignores the rest).
    pub async fn get_user_info(&self) -> Result<UserDto> {
        let url = self.api_url(&format!("/Users/{}", self.user_id))?;
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<UserDto>()
            .await?)
    }

    /// Startup connectivity probe. Uses a shorter timeout than the client
    /// default (8s vs 30s) — this is the one call the app blocks the entire
    /// UI on before showing anything (ConnectingScreen), so it needs to fail
    /// fast rather than hold that screen up for the full 30s on a dead server.
    pub async fn check_auth(&self) -> Result<()> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Limit", "0")
            .append_pair("Recursive", "true");
        self.http
            .get(url)
            .header("Authorization", self.auth_header())
            .timeout(std::time::Duration::from_secs(8))
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// All movies sorted by name. Used for lazy library grid load.
    pub async fn get_all_movies(&self) -> Result<Vec<MediaItem>> {
        self.get_all_paged("Movie", "UserData,ProviderIds").await
    }

    /// 15 most recently added BoxSets (no IsUnplayed filter — shows newly added regardless of
    /// status).
    pub async fn get_recently_added_collections(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "BoxSet")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "ProductionYear,UserData")
            .append_pair("SortBy", "DateCreated")
            .append_pair("SortOrder", "Descending")
            .append_pair("Limit", "15");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Up to 15 unwatched BoxSets in random order.
    pub async fn get_unwatched_collections(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "BoxSet")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "ProductionYear,UserData")
            .append_pair("Filters", "IsUnplayed")
            .append_pair("SortBy", "Random")
            .append_pair("Limit", "15");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All BoxSets in the library (Id + Name only — for building the collection membership map).
    pub async fn get_all_boxsets(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "BoxSet")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "Id,Name,ProductionYear,UserData")
            .append_pair("SortBy", "SortName");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All items in a BoxSet with metadata for the collection SectionRow.
    pub async fn get_boxset_items(&self, boxset_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("ParentId", boxset_id)
            .append_pair("Fields", "ProductionYear,UserData,ProviderIds")
            .append_pair("SortBy", "ProductionYear")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Items by explicit id list, for merging WS-reported LibraryChanged/UserDataChanged ids
    /// into cached lists without a full re-fetch. Response order is NOT preserved (same as the
    /// inline Ids= use in get_recently_played_albums) — callers upsert by id, not position.
    /// Chunked at 200 ids/request (fetched concurrently) as a defensive margin against an
    /// oversized query string during a bulk import/rescan burst — not a documented server limit.
    pub async fn get_items_by_ids(&self, ids: &[String]) -> Result<Vec<MediaItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        const CHUNK: usize = 200;
        if ids.len() <= CHUNK {
            return self.get_items_by_ids_page(ids).await;
        }

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut set = tokio::task::JoinSet::new();
        for chunk in ids.chunks(CHUNK) {
            let this = self.clone();
            let chunk = chunk.to_vec();
            let sem = std::sync::Arc::clone(&sem);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                this.get_items_by_ids_page(&chunk).await
            });
        }
        let mut all = Vec::new();
        while let Some(res) = set.join_next().await {
            all.extend(res??);
        }
        Ok(all)
    }

    // ProviderIds (and RecursiveItemCount → PlayedPercentage) as in get_all_movies/
    // get_all_series: this is the WS delta upsert path, and leaving them out would wipe them on
    // every refresh of a cached movie/series.
    async fn get_items_by_ids_page(&self, ids: &[String]) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Ids", &ids.join(","))
            .append_pair("Fields", "Overview,ProductionYear,UserData,AlbumArtist,ChildCount,DateCreated,SeasonId,SeriesId,IndexNumber,ParentIndexNumber,ProviderIds,RecursiveItemCount");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Same batch shape as get_items_by_ids, with get_item_detail's richer Fields
    /// (People/Genres/Studios/Taglines/BackdropImageTags/CommunityRating/OfficialRating/
    /// RunTimeTicks/RecursiveItemCount) — bulk-refreshes the screen-open detail cache without one
    /// /Items/{id} call per item.
    pub async fn get_items_by_ids_detailed(&self, ids: &[String]) -> Result<Vec<MediaItem>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        const CHUNK: usize = 200;
        if ids.len() <= CHUNK {
            return self.get_items_by_ids_detailed_page(ids).await;
        }

        let sem = std::sync::Arc::new(tokio::sync::Semaphore::new(4));
        let mut set = tokio::task::JoinSet::new();
        for chunk in ids.chunks(CHUNK) {
            let this = self.clone();
            let chunk = chunk.to_vec();
            let sem = std::sync::Arc::clone(&sem);
            set.spawn(async move {
                let _permit = sem.acquire_owned().await.ok();
                this.get_items_by_ids_detailed_page(&chunk).await
            });
        }
        let mut all = Vec::new();
        while let Some(res) = set.join_next().await {
            all.extend(res??);
        }
        Ok(all)
    }

    async fn get_items_by_ids_detailed_page(&self, ids: &[String]) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Ids", &ids.join(","))
            .append_pair(
                "Fields",
                "Overview,RunTimeTicks,SeriesName,SeriesId,SeasonName,SeasonId,\
                IndexNumber,ParentIndexNumber,ProductionYear,UserData,Genres,OfficialRating,\
                CommunityRating,BackdropImageTags,People,Taglines,Studios,RecursiveItemCount,\
                AlbumArtist,ChildCount,DateCreated,MediaStreams,ProviderIds,RemoteTrailers,\
                LocalTrailerCount",
            );
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Items similar to the given item (same type). Limit 12, includes production year + user data.
    pub async fn get_similar_items(&self, item_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Items/{}/Similar", item_id))?;
        url.query_pairs_mut()
            .append_pair("userId", &self.user_id)
            .append_pair("Limit", "12")
            .append_pair("Fields", "ProductionYear,UserData");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Name search over the local Person catalog — matches a Discover/TMDB cast member (name +
    /// TMDB id) to a local Person for the native person screen. Fields=ProviderIds lets the
    /// caller compare the candidate's Tmdb id.
    ///
    /// `GET /Persons`, not `/Items?IncludeItemTypes=Person&Recursive=true`: persons
    /// aren't in the library folder tree, so that always returns nothing (verified against a live
    /// server). Same ItemsResponse envelope. `UserId=` scopes to what the profile can see
    /// (accepted live; its filtering wasn't tested with a restricted profile).
    pub async fn search_persons_by_name(&self, name: &str, limit: u32) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url("/Persons")?;
        url.query_pairs_mut()
            .append_pair("SearchTerm", name)
            .append_pair("UserId", &self.user_id)
            .append_pair("Fields", "ProviderIds")
            .append_pair("Limit", &limit.to_string());
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Movies and series a person appears in, newest first.
    pub async fn get_person_filmography(&self, person_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("PersonIds", person_id)
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", "Movie,Series")
            .append_pair("Fields", "ProductionYear,UserData,ProviderIds")
            .append_pair("SortBy", "PremiereDate")
            .append_pair("SortOrder", "Descending")
            .append_pair("Limit", "24");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// The items of one type (`Episode`, `Audio`, `MusicAlbum` …) with `text` in their name, as one piece.
    /// People: `search_persons_by_name`.
    pub async fn search_items(
        &self,
        item_type: &str,
        text: &str,
        limit: u32,
    ) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("SearchTerm", text)
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", item_type)
            .append_pair("EnableUserData", "true")
            .append_pair("EnableTotalRecordCount", "false")
            .append_pair("Limit", &limit.to_string());
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Mark an item as played: POST /UserPlayedItems/{itemId}?userId=
    pub async fn mark_played(&self, item_id: &str) -> Result<()> {
        let url = self.user_api_url(&format!("/UserPlayedItems/{item_id}"))?;
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Mark an item as unplayed: DELETE /UserPlayedItems/{itemId}?userId=
    pub async fn mark_unplayed(&self, item_id: &str) -> Result<()> {
        let url = self.user_api_url(&format!("/UserPlayedItems/{item_id}"))?;
        self.http
            .delete(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Add an item to favourites: POST /UserFavoriteItems/{itemId}?userId=
    pub async fn set_favorite(&self, item_id: &str) -> Result<()> {
        let url = self.user_api_url(&format!("/UserFavoriteItems/{item_id}"))?;
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Remove an item from favourites: DELETE /UserFavoriteItems/{itemId}?userId=
    pub async fn unset_favorite(&self, item_id: &str) -> Result<()> {
        let url = self.user_api_url(&format!("/UserFavoriteItems/{item_id}"))?;
        self.http
            .delete(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    pub async fn get_unwatched(&self, item_type: Option<&str>) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        let types = item_type.unwrap_or("Movie,Episode");
        url.query_pairs_mut()
            .append_pair("Filters", "IsUnplayed")
            .append_pair("IsPlayed", "false")
            .append_pair("Recursive", "true")
            .append_pair("IncludeItemTypes", types)
            .append_pair(
                "Fields",
                "SeriesId,SeriesName,IndexNumber,ParentIndexNumber,UserData",
            )
            .append_pair("SortBy", "Random")
            .append_pair("Limit", "15");
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?;
        Ok(resp.items)
    }

    /// 15 most recently played MusicAlbum items (by DatePlayed descending).
    pub async fn get_recently_played_albums(&self) -> Result<Vec<MediaItem>> {
        // An album only counts as IsPlayed when EVERY track is played, so
        // filtering MusicAlbum directly returns nothing for most libraries.
        // Mirror jellyfin-web: recently played Audio tracks → their parent
        // albums, deduplicated with play-recency order preserved.
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "Audio")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "AlbumId")
            .append_pair("Filters", "IsPlayed")
            .append_pair("SortBy", "DatePlayed")
            .append_pair("SortOrder", "Descending")
            .append_pair("Limit", "60");
        let tracks = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items;

        let mut album_ids: Vec<String> = Vec::new();
        for t in &tracks {
            if let Some(aid) = &t.album_id
                && !album_ids.contains(aid)
            {
                album_ids.push(aid.clone());
                if album_ids.len() >= 15 {
                    break;
                }
            }
        }
        if album_ids.is_empty() {
            return Ok(vec![]);
        }

        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("Ids", &album_ids.join(","))
            .append_pair("Fields", "ProductionYear,UserData,AlbumArtist");
        let albums = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items;

        // The Ids fetch does not preserve order — restore play recency.
        Ok(album_ids
            .iter()
            .filter_map(|id| albums.iter().find(|a| &a.id == id).cloned())
            .collect())
    }

    /// Latest albums in the music library. /Items/Latest returns NOTHING for
    /// IncludeItemTypes=Audio without a ParentId (observed on Jellyfin 10.x) —
    /// jellyfin-web always scopes Latest to a library view. Resolve the music
    /// view from /UserViews and scope to it; grouped tracks come back
    /// as MusicAlbum items.
    pub async fn get_latest_music(&self) -> Result<Vec<MediaItem>> {
        let views_url = self.user_api_url("/UserViews")?;
        let views = self
            .http
            .get(views_url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items;
        let Some(music) = views
            .iter()
            .find(|v| v.collection_type.as_deref() == Some("music"))
        else {
            return Ok(vec![]); // no music library on this server
        };
        let mut url = self.user_api_url("/Items/Latest")?;
        url.query_pairs_mut()
            .append_pair("ParentId", &music.id)
            .append_pair("GroupItems", "true")
            .append_pair("Fields", "UserData,ProductionYear,AlbumArtist")
            .append_pair("Limit", "15");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<Vec<MediaItem>>()
            .await?)
    }

    /// Items marked as favourite for the given item type(s) (e.g. "Movie", "Series", "MusicAlbum").
    /// Returns up to 30, sorted by name.
    pub async fn get_favorites(&self, item_types: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", item_types)
            .append_pair("Recursive",        "true")
            .append_pair("Fields",           "ProductionYear,UserData,AlbumArtist,SeriesId,SeriesName,IndexNumber,ParentIndexNumber")
            .append_pair("Filters",          "IsFavorite")
            .append_pair("SortBy",           "SortName")
            .append_pair("SortOrder",        "Ascending")
            .append_pair("Limit",            "30");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// The user's libraries (`/UserViews`), in the user's order: Id, Name, CollectionType
    /// ("movies", "tvshows", "music", "boxsets", "playlists", …; none for a mixed library).
    pub async fn get_user_views(&self) -> Result<Vec<MediaItem>> {
        let url = self.user_api_url("/UserViews")?;
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// The ids of the `item_type` items in the library `view_id`, at any depth — enough to narrow
    /// a type's full list (get_all_movies…) to one library. "MusicArtist" means the library's
    /// album artists (`/Artists/AlbumArtists?ParentId=`, like get_album_artists). Ids only: no
    /// images, user data or fields.
    pub async fn get_library_item_ids(
        &self,
        view_id: &str,
        item_type: &str,
    ) -> Result<Vec<String>> {
        let mut url = if item_type == "MusicArtist" {
            let mut url = self.api_url("/Artists/AlbumArtists")?;
            url.query_pairs_mut().append_pair("userId", &self.user_id);
            url
        } else {
            let mut url = self.user_api_url("/Items")?;
            url.query_pairs_mut()
                .append_pair("IncludeItemTypes", item_type);
            url
        };
        url.query_pairs_mut()
            .append_pair("ParentId", view_id)
            .append_pair("Recursive", "true")
            .append_pair("EnableImages", "false")
            .append_pair("EnableUserData", "false")
            .append_pair("EnableTotalRecordCount", "false");
        let items = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items;
        Ok(items.into_iter().map(|i| i.id).collect())
    }

    /// All album artists in the library, sorted by name.
    pub async fn get_album_artists(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url("/Artists/AlbumArtists")?;
        url.query_pairs_mut()
            .append_pair("userId", &self.user_id)
            .append_pair("Recursive", "true")
            .append_pair("Fields", "Overview,UserData")
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All MusicAlbum items for a given artist, sorted by year ascending.
    pub async fn get_artist_albums(&self, artist_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("ArtistIds", artist_id)
            .append_pair("IncludeItemTypes", "MusicAlbum")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "ProductionYear,UserData,AlbumArtist")
            .append_pair("SortBy", "ProductionYear")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All MusicAlbum items in the library, sorted by SortName ascending.
    pub async fn get_all_albums(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "MusicAlbum")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "ProductionYear,UserData,AlbumArtist,Overview")
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All Audio tracks in an album, disc first, then track: `SortBy=ParentIndexNumber,
    /// IndexNumber` — IndexNumber restarts on each disc, and the disc number is
    /// ParentIndexNumber (the field episodes use for the season). IndexNumber alone interleaved
    /// the discs' track 1s, 2s, …
    pub async fn get_album_tracks(&self, album_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("ParentId", album_id)
            .append_pair("IncludeItemTypes", "Audio")
            .append_pair(
                "Fields",
                "RunTimeTicks,UserData,IndexNumber,ParentIndexNumber,AlbumArtist,Album,MediaStreams",
            )
            .append_pair("SortBy", "ParentIndexNumber,IndexNumber")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// The audio files lying directly in a library folder, not in an album folder below it — for an
    /// artist folder, its tracks without an album (untagged files): `ParentId` = the folder, not
    /// recursive, sorted by name. Verified live (2026-10-17): a "Various Artists" folder's loose
    /// files come back as `Audio` with `ParentId` = the artist and no Album/AlbumArtist/Artists, so
    /// no artist-based query (`ArtistIds`, `AlbumArtistIds`) returns them. An artist known only
    /// from tags has no such children: empty.
    pub async fn get_folder_tracks(&self, folder_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("ParentId", folder_id)
            .append_pair("IncludeItemTypes", "Audio")
            .append_pair("Recursive", "false")
            .append_pair(
                "Fields",
                "RunTimeTicks,UserData,IndexNumber,ParentIndexNumber,AlbumArtist,Album,MediaStreams",
            )
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending");
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// All audio playlists, sorted by SortName ascending. Video playlists are
    /// filtered out client-side (Fjord only handles music playlists); items
    /// with no MediaType (older servers) are kept.
    pub async fn get_all_playlists(&self) -> Result<Vec<MediaItem>> {
        let mut url = self.user_api_url("/Items")?;
        url.query_pairs_mut()
            .append_pair("IncludeItemTypes", "Playlist")
            .append_pair("Recursive", "true")
            .append_pair("Fields", "ProductionYear,UserData,ChildCount")
            .append_pair("SortBy", "SortName")
            .append_pair("SortOrder", "Ascending");
        let items = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items;
        Ok(items
            .into_iter()
            .filter(|i| {
                i.media_type
                    .as_deref()
                    .map(|m| m == "Audio")
                    .unwrap_or(true)
            })
            .collect())
    }

    /// Items of a playlist in playlist order. Each item carries PlaylistItemId
    /// (the entry id — required for removal, since one track can appear twice).
    pub async fn get_playlist_items(&self, playlist_id: &str) -> Result<Vec<MediaItem>> {
        let mut url = self.api_url(&format!("/Playlists/{}/Items", playlist_id))?;
        url.query_pairs_mut()
            .append_pair("UserId", &self.user_id)
            .append_pair(
                "Fields",
                "RunTimeTicks,UserData,AlbumArtist,Album,MediaStreams",
            );
        Ok(self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?
            .json::<ItemsResponse>()
            .await?
            .items)
    }

    /// Create an audio playlist with the given initial items. Returns the new
    /// playlist's id.
    pub async fn create_playlist(&self, name: &str, ids: &[String]) -> Result<String> {
        #[derive(serde::Deserialize)]
        struct CreateResponse {
            #[serde(rename = "Id")]
            id: String,
        }
        let url = self.api_url("/Playlists")?;
        Ok(self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({
                "Name":      name,
                "Ids":       ids,
                "UserId":    self.user_id,
                "MediaType": "Audio",
            }))
            .send()
            .await?
            .error_for_status()?
            .json::<CreateResponse>()
            .await?
            .id)
    }

    /// Append items to an existing playlist.
    pub async fn add_to_playlist(&self, playlist_id: &str, ids: &[String]) -> Result<()> {
        let mut url = self.api_url(&format!("/Playlists/{}/Items", playlist_id))?;
        url.query_pairs_mut()
            .append_pair("Ids", &ids.join(","))
            .append_pair("UserId", &self.user_id);
        self.http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Remove entries from a playlist. Takes PlaylistItemIds (entry ids), NOT
    /// item ids.
    pub async fn remove_from_playlist(
        &self,
        playlist_id: &str,
        entry_ids: &[String],
    ) -> Result<()> {
        let mut url = self.api_url(&format!("/Playlists/{}/Items", playlist_id))?;
        url.query_pairs_mut()
            .append_pair("EntryIds", &entry_ids.join(","));
        self.http
            .delete(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?
            .error_for_status()?;
        Ok(())
    }

    /// Lyrics for an Audio item (Jellyfin 10.9+).  Returns None when the server
    /// returns 404 (track has no lyrics or server version is older).
    /// Each entry is `(start_ms, text)` — converted from Jellyfin's tick-based
    /// `Start` field (100 ns units, same scale as RunTimeTicks elsewhere in
    /// this API). `start_ms == 0` for unsynced lines.
    pub async fn get_lyrics(&self, item_id: &str) -> Result<Option<Vec<(u64, String)>>> {
        #[derive(serde::Deserialize)]
        struct LyricLine {
            #[serde(rename = "Start")]
            start: Option<u64>,
            #[serde(rename = "Text")]
            text: String,
        }
        #[derive(serde::Deserialize)]
        struct LyricsResponse {
            #[serde(rename = "Lyrics")]
            lyrics: Vec<LyricLine>,
        }

        let url = self.api_url(&format!("/Audio/{}/Lyrics", item_id))?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        let data: LyricsResponse = resp.error_for_status()?.json().await?;
        // Jellyfin's Start is in TICKS (100 ns units, the same scale as
        // RunTimeTicks / PlaybackPositionTicks elsewhere in the API) — NOT
        // milliseconds. 1 ms = 10_000 ticks. The caller compares this against
        // a real millisecond position, so converting here is required — the
        // previous unconverted value (e.g. 34_000_000 for a line at 3.4 s) was
        // off by 10,000x, making it read as ~9.4 hours into the track. Real
        // playback position never gets remotely close, so the active-line
        // lookup never matched anything and the highlight/scroll never moved,
        // on every track, regardless of any Slint binding mechanism.
        let lines = data
            .lyrics
            .into_iter()
            .map(|l| (l.start.unwrap_or(0) / 10_000, l.text))
            .collect();
        Ok(Some(lines))
    }

    /// WebSocket URL for real-time events: http(s) → ws(s), path /socket. No token in it: send
    /// `auth_header()` as the request's `Authorization` header — Jellyfin 12.2 answers 403 to an
    /// `api_key=` query on /socket (verified live 2026-10-22; the header is accepted).
    pub fn ws_url(&self) -> String {
        let base = self.server_url.as_str().trim_end_matches('/');
        let scheme = if base.starts_with("https://") {
            "wss"
        } else {
            "ws"
        };
        let host_path = base
            .trim_start_matches("https://")
            .trim_start_matches("http://");
        format!(
            "{}://{}/socket?deviceId={}",
            scheme, host_path, self.device_id
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::test_server::server;

    fn item(position: i64) -> Value {
        json!({ "Id": "1", "Name": "An episode", "Type": "Episode",
                "UserData": { "PlaybackPositionTicks": position } })
    }

    /// The server's own copy of the item can be older than its lists.
    #[tokio::test]
    async fn the_position_comes_from_the_list() {
        let client = server(|line| {
            if line.starts_with("GET /Items/1?") {
                (200, item(0))
            } else if line.starts_with("GET /Items?") && line.contains("&Ids=1&") {
                (
                    200,
                    json!({ "Items": [item(9_010_000_000)], "TotalRecordCount": 1 }),
                )
            } else {
                (404, json!(null))
            }
        })
        .await;
        let position = |i: MediaItem| i.resume_position_secs();
        let alone = client.get_item_detail("1").await.unwrap();
        assert_eq!(position(alone), None);
        let listed = client.get_item_with_position("1").await.unwrap();
        assert_eq!(position(listed), Some(901.0));
    }

    /// A search asks for one type; people are only in a list of their own.
    #[tokio::test]
    async fn a_search_asks_for_one_type() {
        let client = server(|line| {
            let named = |name: &str| {
                let item = json!({ "Id": "1", "Name": name, "Type": "X" });
                (200, json!({ "Items": [item], "TotalRecordCount": 1 }))
            };
            let words = line.contains("SearchTerm=paper+boat&");
            let few = line.contains("&Limit=7");
            if words && few && line.contains("&IncludeItemTypes=Episode&") {
                named("an episode")
            } else if words && few && line.starts_with("GET /Persons?") {
                named("a person")
            } else {
                (404, json!(null))
            }
        })
        .await;
        let found = client.search_items("Episode", "paper boat", 7).await;
        assert_eq!(found.unwrap()[0].name, "an episode");
        let found = client.search_persons_by_name("paper boat", 7).await;
        assert_eq!(found.unwrap()[0].name, "a person");
    }

    /// Another version of a film is in no list; a deleted item stays a 404 (its card is removed).
    #[tokio::test]
    async fn an_item_no_list_has_is_asked_for_alone() {
        let client = server(|line| {
            if line.starts_with("GET /Items/1?") {
                (200, item(50_000_000))
            } else if line.starts_with("GET /Items?") {
                (200, json!({ "Items": [], "TotalRecordCount": 0 }))
            } else {
                (404, json!(null))
            }
        })
        .await;
        let found = client.get_item_with_position("1").await.unwrap();
        assert_eq!(found.resume_position_secs(), Some(5.0));
        let gone = client.get_item_with_position("2").await.unwrap_err();
        let status = gone.downcast_ref::<reqwest::Error>().unwrap().status();
        assert_eq!(status, Some(StatusCode::NOT_FOUND));
    }
}
