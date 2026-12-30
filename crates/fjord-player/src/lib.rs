// ── fjord-player · lib.rs ────────────────────────────────────────────────────
//   re-exports  AudioFailure, AudioRetry, MpvRenderCtx, Observed, Player, PlayerConfig, PollResult, SourceHdrMetadata,
//               StatsData, TrackInfo, redact_api_key
// ─────────────────────────────────────────────────────────────────────────────
pub mod mpv;
pub use mpv::{
    AudioFailure, AudioRetry, MpvRenderCtx, Observed, Player, PlayerConfig, PollResult, RETIRE_CAP,
    SourceHdrMetadata, StatsData, TrackInfo, redact_api_key,
};
