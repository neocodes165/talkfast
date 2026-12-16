use std::path::PathBuf;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct SyncIntervals {
    // Room list deltas and full fetches; values used by the Wolkenfunk client
    // (PLAN.md, "Sync-Strategie"), to be checked against server load in the beta.
    pub room_delta: Duration,
    pub room_full: Duration,
    pub poll_timeout_secs: u32,
    // Retry back-off after errors; talk-android uses 1 s to 60 s.
    pub backoff_min: Duration,
    pub backoff_max: Duration,
    // Notification polling without notify_push. The 30 s are an assumption, to be
    // checked against server load in the beta.
    pub notifications: Duration,
    // With a notify_push connection, polling is only a safety net: the notify_push
    // README calls its events best effort. 5 min are an assumption.
    pub notifications_with_push: Duration,
    // Server without notify_push: how often its capabilities are checked again.
    pub push_recheck: Duration,
    // HTTP 204: no app creates notifications; the API docs ask to poll at most hourly.
    pub notifications_unavailable: Duration,
}

impl Default for SyncIntervals {
    fn default() -> Self {
        Self {
            room_delta: Duration::from_secs(10),
            room_full: Duration::from_secs(60),
            poll_timeout_secs: talk_api::MAX_POLL_TIMEOUT_SECS,
            backoff_min: Duration::from_secs(1),
            backoff_max: Duration::from_secs(60),
            notifications: Duration::from_secs(30),
            notifications_with_push: Duration::from_secs(300),
            push_recheck: Duration::from_secs(3600),
            notifications_unavailable: Duration::from_secs(3600),
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoreConfig {
    // Holds the encrypted cache (cache.db).
    pub data_dir: PathBuf,
    pub intervals: SyncIntervals,
}

impl CoreConfig {
    // $XDG_DATA_HOME/talkfast, falling back to ~/.local/share/talkfast.
    pub fn from_environment() -> Option<Self> {
        let base = std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|home| home.is_absolute())
                    .map(|home| home.join(".local/share"))
            })?;
        Some(Self {
            data_dir: base.join("talkfast"),
            intervals: SyncIntervals::default(),
        })
    }
}
