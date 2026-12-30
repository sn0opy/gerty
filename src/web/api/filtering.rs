use std::sync::Arc;

use anyhow::ensure;
use axum::Json;
use axum::extract::State;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Revision, commit, expect_revision};
use crate::config::{BlockingMode, FilterList, FilteringConfig, Rewrite, SharedConfig};
use crate::dns::filter::ListStatus;
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::error::ApiResult;

/// Everything about filtering that is edited as a form; protection has its own endpoint.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct FilterSettings {
    revision: u64,
    blocking_mode: BlockingMode,
    #[schemars(range(max = crate::config::MAX_BLOCKED_TTL))]
    blocked_ttl: u32,
    #[schemars(range(min = 1, max = crate::config::MAX_UPDATE_HOURS))]
    update_hours: u32,
    lists: Vec<FilterList>,
    allowlist: Vec<String>,
    blocklist: Vec<String>,
    rewrites: Vec<Rewrite>,
}

impl FilterSettings {
    fn of(shared: &SharedConfig) -> Self {
        let f = &shared.filtering;
        Self {
            revision: shared.meta.revision,
            blocking_mode: f.blocking_mode,
            blocked_ttl: f.blocked_ttl,
            update_hours: f.update_hours,
            lists: f.lists.clone(),
            allowlist: f.allowlist.clone(),
            blocklist: f.blocklist.clone(),
            rewrites: f.rewrites.clone(),
        }
    }

    fn apply_to(self, filtering: &mut FilteringConfig) {
        filtering.blocking_mode = self.blocking_mode;
        filtering.blocked_ttl = self.blocked_ttl;
        filtering.update_hours = self.update_hours;
        filtering.lists = self.lists;
        filtering.allowlist = trimmed(self.allowlist);
        filtering.blocklist = trimmed(self.blocklist);
        filtering.rewrites = self.rewrites;
    }
}

fn trimmed(entries: Vec<String>) -> Vec<String> {
    entries
        .into_iter()
        .map(|e| e.trim().to_ascii_lowercase())
        .filter(|e| !e.is_empty())
        .collect()
}

pub async fn show(State(state): State<Arc<AppState>>) -> Json<FilterSettings> {
    Json(FilterSettings::of(&state.config().shared))
}

pub async fn replace(
    State(state): State<Arc<AppState>>,
    Json(edited): Json<FilterSettings>,
) -> ApiResult<Json<Revision>> {
    commit(&state, move |shared| {
        expect_revision(shared, edited.revision)?;
        edited.apply_to(&mut shared.filtering);
        Ok(())
    })
    .await
}

#[derive(Serialize, JsonSchema)]
pub struct FilterStatus {
    enabled: bool,
    paused_until: Option<u64>,
    blocking: bool,
    lists: Vec<ListStatus>,
}

pub async fn status(State(state): State<Arc<AppState>>) -> Json<FilterStatus> {
    let config = state.config();
    let filtering = &config.shared.filtering;
    let now = now_secs();
    Json(FilterStatus {
        enabled: filtering.enabled,
        paused_until: filtering.paused_until.filter(|until| *until > now),
        blocking: filtering.is_blocking(now),
        lists: state.filter.list_status(),
    })
}

const MAX_PAUSE_SECS: u32 = 86_400;

/// `enabled: true` resumes; `false` with `pause_secs` pauses; `false` alone switches blocking off.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
#[schemars(extend("if" = {"properties":{"enabled":{"const":false}}},
                  "then" = {"properties":{"pause_secs":{"minimum":1,"maximum":MAX_PAUSE_SECS}}}))]
pub struct Protection {
    enabled: bool,
    pause_secs: Option<u32>,
}

pub async fn protect(
    State(state): State<Arc<AppState>>,
    Json(protection): Json<Protection>,
) -> ApiResult<Json<Revision>> {
    commit(&state, move |shared| {
        let filtering = &mut shared.filtering;
        match (protection.enabled, protection.pause_secs) {
            (true, _) => {
                filtering.enabled = true;
                filtering.paused_until = None;
            }
            (false, Some(secs)) => {
                ensure!(
                    (1..=MAX_PAUSE_SECS).contains(&secs),
                    "pause_secs must be between 1 and {MAX_PAUSE_SECS}"
                );
                filtering.enabled = true;
                filtering.paused_until = Some(now_secs() + u64::from(secs));
            }
            (false, None) => {
                filtering.enabled = false;
                filtering.paused_until = None;
            }
        }
        Ok(())
    })
    .await
}

pub async fn refresh(State(state): State<Arc<AppState>>) -> Json<()> {
    state.filter.refresh.notify_one();
    Json(())
}
