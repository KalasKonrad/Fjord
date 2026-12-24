// ── fjord-api · bonfire.rs ───────────────────────────────────────────────────
//   impl JellyfinClient (Bonfire/JellyProfiles plugin, /plugins/profiles/*) —
//     profiles     list_profiles (404 → Ok(vec![]), the plugin-absent signal), switch_profile,
//                  verify_pin, create_profile, update_profile, delete_profile
//     form/devices form_options (libraries + ratings; before Bonfire 1.9.0.5 /libraries alone),
//                  list_devices, delete_device
//     bonfire group  bonfire_status, bonfire_settings, bonfire_generate, bonfire_join,
//                  bonfire_kick, bonfire_leave, bonfire_delete_group
//     preferences  get_preferences/set_preferences (switcherMode: "gate"|"native")
//     admin        admin_mappings, admin_reset_pin, admin_set_profile_limit, admin_audit_logs
//   All endpoints live on the SAME Jellyfin server as every other JellyfinClient call (a plugin
//   extends the core API), so this is an `impl JellyfinClient` block sharing
//   auth_header()/api_url(), not a separate client type — unlike fjord-seerr, which talks to a
//   genuinely different service.
//   Deliberately excluded (per the plan): GET /plugins/profiles/profiles.js (web-client injection
//   script, irrelevant to a native client) and POST /plugins/profiles/admin/retry-injection (fixes
//   that same injection mechanism). GET /plugins/profiles/image/{profileId} is an unauthenticated
//   image URL, consumed directly by callers, no client method needed.
// ─────────────────────────────────────────────────────────────────────────────
use anyhow::{Result, anyhow};
use reqwest::{Response, StatusCode};
use serde_json::json;

use crate::client::JellyfinClient;
use crate::models::{
    AdminMappings, AuditLogEntry, BonfireDevice, BonfireFormOptions, BonfireGroupInfo,
    BonfireGroupStatus, BonfireJoinResult, BonfireLibrary, BonfirePreferences, BonfireProfile,
    CreateProfileRequest, CreateProfileResult, SwitchResult, UpdateProfileRequest,
};

/// Puts the response body into the error on a non-success status (error_for_status()
/// discards it): Bonfire explains real failures in plain text, e.g. a 400 from switch_profile
/// "This account has no PIN set, so it cannot be opened from a shared Bonfire…". Used by
/// every endpoint in this file.
async fn ok_or_body_err(resp: Response) -> Result<Response> {
    if resp.status().is_success() {
        Ok(resp)
    } else {
        let status = resp.status();
        let body = resp.text().await.unwrap_or_default();
        Err(anyhow!("Bonfire request failed: {status} — {body}"))
    }
}

impl JellyfinClient {
    /// All profiles under this master account (`GET /plugins/profiles/list`).
    /// A 404 means the plugin isn't installed — the caller's signal to hide
    /// the whole Bonfire feature, same graceful-absence shape as
    /// `get_episode_timestamps` uses for Intro Skipper.
    pub async fn bonfire_list_profiles(&self) -> Result<Vec<BonfireProfile>> {
        let url = self.api_url("/plugins/profiles/list")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        if resp.status() == StatusCode::NOT_FOUND {
            return Ok(Vec::new());
        }
        Ok(ok_or_body_err(resp)
            .await?
            .json::<Vec<BonfireProfile>>()
            .await?)
    }

    /// `pin` only needs to be `Some` when the target profile's own
    /// `requires_pin` is true — sent as `null`-omitted (not `null`) either
    /// way via `skip_serializing_if`, matching the request-body discipline
    /// this module uses throughout.
    pub async fn bonfire_switch_profile(
        &self,
        profile_id: &str,
        pin: Option<&str>,
    ) -> Result<SwitchResult> {
        let url = self.api_url("/plugins/profiles/switch")?;
        let mut body = json!({ "profileId": profile_id });
        if let Some(p) = pin {
            body["pin"] = json!(p);
        }
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        Ok(ok_or_body_err(resp).await?.json::<SwitchResult>().await?)
    }

    /// `Ok(())` on a correct PIN (200); a wrong PIN or any other failure
    /// surfaces as an `Err` carrying the real body — the plugin's own docs
    /// don't document a distinct status code for "wrong PIN" specifically.
    pub async fn bonfire_verify_pin(&self, profile_id: &str, pin: &str) -> Result<()> {
        let url = self.api_url("/plugins/profiles/verify-pin")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "profileId": profile_id, "pin": pin }))
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_create_profile(
        &self,
        req: &CreateProfileRequest,
    ) -> Result<CreateProfileResult> {
        let url = self.api_url("/plugins/profiles/create")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(req)
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<CreateProfileResult>()
            .await?)
    }

    pub async fn bonfire_update_profile(&self, req: &UpdateProfileRequest) -> Result<()> {
        let url = self.api_url("/plugins/profiles/update")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(req)
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    /// `master_pin` is required only when the calling master profile itself
    /// has a PIN set (same conditional shape as `switch_profile`'s own `pin`).
    pub async fn bonfire_delete_profile(
        &self,
        profile_id: &str,
        master_pin: Option<&str>,
    ) -> Result<()> {
        let url = self.api_url("/plugins/profiles/delete")?;
        let mut body = json!({ "profileId": profile_id });
        if let Some(p) = master_pin {
            body["masterPin"] = json!(p);
        }
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    /// The libraries and age limits this account can give a profile: `GET
    /// /plugins/profiles/form-options`. Bonfire before 1.9.0.5 has `/libraries` instead (gone
    /// since; an address the plugin doesn't have answers 404 or 405), then without the ratings.
    pub async fn bonfire_form_options(&self) -> Result<BonfireFormOptions> {
        let get = async |path: &str| -> Result<Response> {
            let url = self.api_url(path)?;
            let req = self.http.get(url);
            Ok(req
                .header("Authorization", self.auth_header())
                .send()
                .await?)
        };
        let resp = get("/plugins/profiles/form-options").await?;
        if !matches!(
            resp.status(),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
        ) {
            return Ok(ok_or_body_err(resp).await?.json().await?);
        }
        let resp = get("/plugins/profiles/libraries").await?;
        let libraries: Vec<BonfireLibrary> = ok_or_body_err(resp).await?.json().await?;
        Ok(BonfireFormOptions {
            libraries,
            ratings: None,
        })
    }

    pub async fn bonfire_list_devices(&self) -> Result<Vec<BonfireDevice>> {
        let url = self.api_url("/plugins/profiles/devices")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<Vec<BonfireDevice>>()
            .await?)
    }

    pub async fn bonfire_delete_device(&self, device_id: &str) -> Result<()> {
        let url = self.api_url("/plugins/profiles/devices/delete")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "deviceId": device_id }))
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_status(&self) -> Result<BonfireGroupStatus> {
        let url = self.api_url("/plugins/profiles/bonfire/status")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<BonfireGroupStatus>()
            .await?)
    }

    pub async fn bonfire_settings(
        &self,
        hide_my_sub_profiles_from_others: bool,
        hide_others_sub_profiles_from_me: bool,
        allow_household_lan_bypass: Option<bool>,
    ) -> Result<()> {
        let url = self.api_url("/plugins/profiles/bonfire/settings")?;
        let mut body = json!({
            "hideMySubProfilesFromOthers": hide_my_sub_profiles_from_others,
            "hideOthersSubProfilesFromMe": hide_others_sub_profiles_from_me,
        });
        if let Some(b) = allow_household_lan_bypass {
            body["allowHouseholdLanBypass"] = json!(b);
        }
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_generate(&self) -> Result<BonfireGroupInfo> {
        let url = self.api_url("/plugins/profiles/bonfire/generate")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<BonfireGroupInfo>()
            .await?)
    }

    pub async fn bonfire_join(&self, code: &str) -> Result<BonfireJoinResult> {
        let url = self.api_url("/plugins/profiles/bonfire/join")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "code": code }))
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<BonfireJoinResult>()
            .await?)
    }

    pub async fn bonfire_kick(&self, member_id: &str) -> Result<()> {
        let url = self.api_url("/plugins/profiles/bonfire/kick")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "memberId": member_id }))
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_leave(&self) -> Result<()> {
        let url = self.api_url("/plugins/profiles/bonfire/leave")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_delete_group(&self) -> Result<()> {
        let url = self.api_url("/plugins/profiles/bonfire/delete-group")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_get_preferences(&self) -> Result<BonfirePreferences> {
        let url = self.api_url("/plugins/profiles/preferences")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<BonfirePreferences>()
            .await?)
    }

    /// `switcher_mode` must be `"gate"` or `"native"` per the plugin's own
    /// docs — not validated client-side, an unrecognized value is the
    /// server's own 400 to raise, not ours to pre-empt.
    pub async fn bonfire_set_preferences(&self, switcher_mode: &str) -> Result<BonfirePreferences> {
        let url = self.api_url("/plugins/profiles/preferences")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "switcherMode": switcher_mode }))
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<BonfirePreferences>()
            .await?)
    }

    pub async fn bonfire_admin_mappings(&self) -> Result<AdminMappings> {
        let url = self.api_url("/plugins/profiles/admin/mappings")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp).await?.json::<AdminMappings>().await?)
    }

    pub async fn bonfire_admin_reset_pin(&self, profile_id: &str) -> Result<()> {
        let url = self.api_url("/plugins/profiles/admin/reset-pin")?;
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&json!({ "profileId": profile_id }))
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    /// `max_profiles: None` presumably clears an override back to the
    /// plugin's own default — not explicitly documented, and there's no way
    /// to confirm without a live admin-permissioned server; flagged here
    /// rather than assumed silently correct.
    pub async fn bonfire_admin_set_profile_limit(
        &self,
        user_id: &str,
        max_profiles: Option<u32>,
    ) -> Result<()> {
        let url = self.api_url("/plugins/profiles/admin/set-profile-limit")?;
        let mut body = json!({ "userId": user_id });
        if let Some(m) = max_profiles {
            body["maxProfiles"] = json!(m);
        }
        let resp = self
            .http
            .post(url)
            .header("Authorization", self.auth_header())
            .json(&body)
            .send()
            .await?;
        ok_or_body_err(resp).await?;
        Ok(())
    }

    pub async fn bonfire_admin_audit_logs(&self) -> Result<Vec<AuditLogEntry>> {
        let url = self.api_url("/plugins/profiles/admin/audit-logs")?;
        let resp = self
            .http
            .get(url)
            .header("Authorization", self.auth_header())
            .send()
            .await?;
        Ok(ok_or_body_err(resp)
            .await?
            .json::<Vec<AuditLogEntry>>()
            .await?)
    }
}

/// Builds the (unauthenticated) profile-avatar image URL — `GET
/// /plugins/profiles/image/{profileId}`, consumed directly as an `<Image>`
/// source the same way poster/backdrop URLs already are elsewhere in this
/// app, no client method needed for a plain GET with no auth header.
pub fn bonfire_profile_image_url(client: &JellyfinClient, profile_id: &str) -> Result<url::Url> {
    client
        .api_url(&format!("/plugins/profiles/image/{}", profile_id))
        .map_err(|e| anyhow!("bonfire_profile_image_url: {e}"))
}

#[cfg(test)]
mod tests {
    use serde_json::Value;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::*;

    /// A stand-in for the server on this machine; `answer` gets the request line.
    async fn server(answer: fn(&str) -> (u16, Value)) -> JellyfinClient {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut conn, _)) = listener.accept().await {
                let mut raw = Vec::new();
                while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
                    let mut buf = [0u8; 1024];
                    let n = conn.read(&mut buf).await.unwrap();
                    assert!(n > 0, "the request ended early");
                    raw.extend_from_slice(&buf[..n]);
                }
                let (status, body) =
                    answer(String::from_utf8_lossy(&raw).lines().next().unwrap_or(""));
                let body = body.to_string();
                let head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\n\
                     content-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                conn.write_all((head + &body).as_bytes()).await.unwrap();
            }
        });
        let text = String::from;
        JellyfinClient::new(url.parse().unwrap(), text("u"), text("t"), text("d")).unwrap()
    }

    fn names(libraries: Vec<BonfireLibrary>) -> Vec<(String, String)> {
        let pair = |l: BonfireLibrary| (l.name, l.collection_type);
        libraries.into_iter().map(pair).collect()
    }

    /// Bonfire 2, with a mixed library without its type.
    #[tokio::test]
    async fn the_form_options_have_libraries_and_ratings() {
        let client = server(|line| match line {
            "GET /plugins/profiles/form-options HTTP/1.1" => (
                200,
                json!({ "Libraries": [
                    { "Id": "1", "Name": "Films", "CollectionType": "movies" },
                    { "Id": "2", "Name": "Mixed" }
                ], "Ratings": { "Country": "GB", "Ratings": [
                    { "Score": 12, "Labels": ["12A", "12PG"] }
                ] }, "Avatars": { "Avatars": [] } }),
            ),
            _ => (405, json!(null)),
        })
        .await;
        let options = client.bonfire_form_options().await.unwrap();
        let ratings = options.ratings.unwrap().ratings;
        assert_eq!((ratings[0].score, ratings[0].labels.len()), (12, 2));
        let libraries = names(options.libraries);
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(libraries, [pair("Films", "movies"), pair("Mixed", "")]);
    }

    #[tokio::test]
    async fn an_older_plugin_has_the_libraries_on_their_own() {
        let client = server(|line| match line {
            "GET /plugins/profiles/libraries HTTP/1.1" => (
                200,
                json!([{ "Id": "1", "Name": "Films", "CollectionType": "movies" }]),
            ),
            _ => (404, json!(null)),
        })
        .await;
        let options = client.bonfire_form_options().await.unwrap();
        assert_eq!(names(options.libraries).len(), 1);
        assert!(options.ratings.is_none());
    }

    /// Never "no libraries" when the answer is an error or has none in it.
    #[tokio::test]
    async fn a_failed_library_list_is_an_error() {
        let client = server(|_| (500, json!("oops"))).await;
        assert!(client.bonfire_form_options().await.is_err());
        let client = server(|_| (200, json!({ "TimeZones": {} }))).await;
        assert!(client.bonfire_form_options().await.is_err());
    }

    #[test]
    fn joining_a_group_twice() {
        let r: BonfireJoinResult =
            serde_json::from_value(json!({ "Message": "Already a member of this group." }))
                .unwrap();
        assert_eq!(r.owner_name, "");
    }
}
