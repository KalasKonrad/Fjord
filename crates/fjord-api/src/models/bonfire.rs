// ── fjord-api · models/bonfire.rs ────────────────────────────────────────────
//   BonfireProfile         GET /plugins/profiles/list entry
//   SwitchResult            POST /plugins/profiles/switch response
//   CreateProfileRequest    POST /plugins/profiles/create body
//   CreateProfileResult     POST /plugins/profiles/create response
//   UpdateProfileRequest    POST /plugins/profiles/update body
//   BonfireFormOptions / BonfireLibrary / BonfireRatings  GET /plugins/profiles/form-options: its
//                           libraries and ratings; before Bonfire 1.9.0.5 only the libraries, a bare list
//                           from GET /plugins/profiles/libraries
//   BonfireDevice           GET /plugins/profiles/devices entry
//   BonfireGroupMember      shared shape for ownedMembers (status) / members (generate)
//   BonfireGroupStatus      GET /plugins/profiles/bonfire/status response
//   BonfireGroupInfo        POST /plugins/profiles/bonfire/generate response
//   BonfireJoinResult       POST /plugins/profiles/bonfire/join response
//   BonfirePreferences      GET/POST /plugins/profiles/preferences body+response (switcherMode:
//                           "gate"|"native")
//   AdminMasterUser/AdminSubProfile/AdminMappings  GET /plugins/profiles/admin/mappings response
//   AuditLogEntry           GET /plugins/profiles/admin/audit-logs entry
//
// Field names follow the plugin's developer-api.md
// (github.com/AHouseOfBards/Bonfire-JellyProfiles), but the wire format is **PascalCase** like the
// rest of Jellyfin (the plugin runs in Jellyfin's ASP.NET pipeline) — the docs' camelCase examples
// are wrong; camelCase made every list call fail to deserialize. Jellyfin's serializer also leaves
// nulls out, so a value the plugin can have as null is a missing key here. Verified live against a real
// server; fields the docs mark required are not always present — those seen missing are
// #[serde(default)]. Not every endpoint has been exercised live.
// ─────────────────────────────────────────────────────────────────────────────
use serde::{Deserialize, Serialize};

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireProfile {
    pub profile_user_id: String,
    pub profile_name: String,
    pub avatar_initial: String,
    pub avatar_color: String,
    pub requires_pin: bool,
    pub has_pin: bool,
    pub is_master: bool,
    pub lockout_minutes: i64,
    // Master-only — confirmed absent entirely on every sub-profile entry in
    // a real /list response (a required-but-sometimes-missing field is
    // exactly what surfaced this whole struct's casing bug in the first
    // place, see this file's own header comment). Currently unread anywhere
    // in fjord-app, so 0 for a sub-profile is harmless.
    #[serde(default)]
    pub max_sub_profiles: i64,
    #[serde(default)]
    pub enabled_folders: Vec<String>,
    // Every library the main account has, also ones added later; `enabled_folders` is then only
    // the list as it was at that save. Bonfire 1.6.6.1 and later.
    #[serde(default)]
    pub all_libraries: bool,
    #[serde(default)]
    pub blocked_tags: Vec<String>,
    #[serde(default)]
    pub allowed_tags: Vec<String>,
    pub bypass_pin_on_local_network: bool,
    #[serde(default)]
    pub allowed_device_ids: Vec<String>,
    pub is_bonfire: bool,
    #[serde(default)]
    pub profile_image: String,
    pub master_user_id: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct SwitchResult {
    pub active_profile_token: String,
    pub jellyfin_user_id: String,
}

/// Every field but `profile_name` is genuinely optional per the plugin's own
/// docs ("conditional" / unmarked-required) — `skip_serializing_if` so an
/// unset field is omitted from the request body entirely rather than sent
/// as JSON `null`. This project has already been burned once by the
/// opposite choice: Seerr's `NOT NULL` columns 500ing on an explicit `null`
/// for a field the client had no real value for (see CLAUDE.md's Streaming
/// Region write-path note) — applying that same lesson here pre-emptively
/// rather than waiting to rediscover it against a second API.
#[derive(Serialize, Debug, Clone, Default)]
#[serde(rename_all = "PascalCase")]
pub struct CreateProfileRequest {
    pub profile_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_parental_rating: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_folders: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockout_minutes: Option<i64>,
    // Required only when the caller (a master profile) itself has a PIN set.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypass_pin_on_local_network: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_device_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_image: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct CreateProfileResult {
    pub profile_user_id: String,
    pub profile_name: String,
}

/// `CreateProfileRequest`'s fields plus the target `profile_id` and `all_libraries`.
///
/// Libraries: a list is that list (`[]` = none), `all_libraries: true` without a list is every
/// library, both together are refused. `max_parental_rating`: a score such as "13", or "" for no limit
/// of its own; left out it stays (Bonfire 1.x: it's removed). Neither keeps what the profile has — but in Bonfire 1.x it means
/// every library, so always send one for a sub-profile.
#[derive(Serialize, Debug, Clone, Default)]
#[serde(rename_all = "PascalCase")]
pub struct UpdateProfileRequest {
    pub profile_id: String,
    pub profile_name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub avatar_color: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_parental_rating: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_folders: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub all_libraries: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked_tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_tags: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lockout_minutes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub master_pin: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bypass_pin_on_local_network: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub allowed_device_ids: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_image: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireLibrary {
    pub id: String,
    pub name: String,
    // Missing for a mixed library.
    #[serde(default)]
    pub collection_type: String,
}

/// The part of the profile form's options Fjord reads. `libraries` is required: an answer without
/// it must not pass for "no libraries".
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireFormOptions {
    pub libraries: Vec<BonfireLibrary>,
    // None before Bonfire 1.9.0.5.
    #[serde(default)]
    pub ratings: Option<BonfireRatings>,
}

/// The ratings of the server's metadata country; empty when Jellyfin has no table for it.
#[derive(Deserialize, Debug, Clone, Default)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireRatings {
    #[serde(default)]
    pub ratings: Vec<BonfireRating>,
}

/// One age: `score` is what `max_parental_rating` takes, `labels` the country's names for it.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireRating {
    pub score: i64,
    #[serde(default)]
    pub labels: Vec<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireDevice {
    pub device_id: String,
    pub device_name: String,
    pub client: String,
    pub last_seen: String,
    pub master_user_id: String,
}

/// Shared shape for both `bonfire/status`'s `ownedMembers` and
/// `bonfire/generate`'s `members` arrays.
#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireGroupMember {
    pub user_id: String,
    pub username: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireGroupStatus {
    pub is_owner: bool,
    #[serde(default)]
    pub owned_code: Option<String>,
    #[serde(default)]
    pub owned_members: Vec<BonfireGroupMember>,
    pub is_member: bool,
    #[serde(default)]
    pub joined_owner_name: Option<String>,
    #[serde(default)]
    pub joined_owner_id: Option<String>,
    pub hide_my_sub_profiles_from_others: bool,
    pub hide_others_sub_profiles_from_me: bool,
    // Live-verified: the real /bonfire/status body can omit these three fields entirely
    // (seen on an is_owner:true, is_member:false response) — default false.
    #[serde(default)]
    pub allow_household_lan_bypass: bool,
    #[serde(default)]
    pub is_administrator: bool,
    #[serde(default)]
    pub has_pin: bool,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireGroupInfo {
    pub group_id: String,
    pub bonfire_code: String,
    #[serde(default)]
    pub members: Vec<BonfireGroupMember>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct BonfireJoinResult {
    pub message: String,
    // Missing when the account already was a member.
    #[serde(default)]
    pub owner_name: String,
}

/// switcherMode: "gate" (always show the profile picker) | "native" (defer
/// to Fjord's own launch-policy setting instead) — exact semantics per
/// mode not fully spelled out in the plugin's own docs; modeled as a plain
/// String rather than an enum so an unrecognized future value round-trips
/// instead of failing to deserialize.
#[derive(Deserialize, Serialize, Debug, Clone, Default)]
#[serde(rename_all = "PascalCase")]
pub struct BonfirePreferences {
    pub switcher_mode: String,
    #[serde(default)]
    pub master_user_id: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct AdminMasterUser {
    pub profile_user_id: String,
    pub profile_name: String,
    pub requires_pin: bool,
    pub max_profiles: i64,
    #[serde(default)]
    pub limit_override: Option<i64>,
    // Real field, confirmed present on the wire (Controllers/ProfilesController.cs's
    // GetAdminMappings) but previously discarded — Bonfire Phase 6 (2026-09-04).
    #[serde(default)]
    pub profile_image: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct AdminSubProfile {
    pub profile_user_id: String,
    pub profile_name: String,
    pub master_name: String,
    pub master_user_id: String,
    pub requires_pin: bool,
    #[serde(default)]
    pub profile_image: Option<String>,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct AdminMappings {
    #[serde(default)]
    pub master_users: Vec<AdminMasterUser>,
    #[serde(default)]
    pub sub_profiles: Vec<AdminSubProfile>,
    pub injection_succeeded: bool,
    pub is_version_stale: bool,
    #[serde(default)]
    pub index_path: String,
    #[serde(default)]
    pub failure_reason: Option<String>,
    #[serde(default)]
    pub service_account: Option<String>,
    pub is_windows: bool,
    #[serde(default)]
    pub plugin_version: String,
}

#[derive(Deserialize, Debug, Clone)]
#[serde(rename_all = "PascalCase")]
pub struct AuditLogEntry {
    pub timestamp: String,
    pub master_username: String,
    pub target_username: String,
    pub device_name: String,
    pub client: String,
    pub ip_address: String,
}
