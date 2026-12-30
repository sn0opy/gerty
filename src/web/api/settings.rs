use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Revision, commit, expect_revision};
use crate::config::{DnsConfig, NtpConfig, SharedConfig, Subnet};
use crate::state::AppState;
use crate::web::error::ApiResult;

/// Shared configuration without reservations, filtering and notifications, which have their own
/// endpoints.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    revision: u64,
    #[schemars(range(min = crate::config::MIN_LEASE_SECS))]
    lease_secs: u32,
    subnets: Vec<Subnet>,
    dns: DnsConfig,
    ntp: NtpConfig,
    metrics: MetricsSettings,
}

/// Only the hash of the token is kept, so it is sent when replaced and otherwise reported as set.
#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct MetricsSettings {
    enabled: bool,
    /// Use at least 16 printable ASCII characters without spaces. Empty keeps the current token.
    #[serde(default, skip_serializing)]
    token: String,
    #[serde(default)]
    token_set: bool,
}

impl Settings {
    fn of(shared: &SharedConfig) -> Self {
        Self {
            revision: shared.meta.revision,
            lease_secs: shared.dhcp.lease_secs,
            subnets: shared.dhcp.subnets.clone(),
            dns: shared.dns.clone(),
            ntp: shared.ntp.clone(),
            metrics: MetricsSettings {
                enabled: shared.metrics.enabled,
                token: String::new(),
                token_set: shared.metrics.has_token(),
            },
        }
    }
}

pub async fn show(State(state): State<Arc<AppState>>) -> Json<Settings> {
    Json(Settings::of(&state.config().shared))
}

pub async fn replace(
    State(state): State<Arc<AppState>>,
    Json(edited): Json<Settings>,
) -> ApiResult<Json<Revision>> {
    commit(&state, move |shared| {
        expect_revision(shared, edited.revision)?;
        shared.dhcp.lease_secs = edited.lease_secs;
        shared.dhcp.subnets = edited.subnets;
        shared.dns = edited.dns;
        shared.ntp = edited.ntp;
        shared.metrics.enabled = edited.metrics.enabled;
        if !edited.metrics.token.is_empty() {
            shared.metrics.token = edited.metrics.token;
        }
        Ok(())
    })
    .await
}
