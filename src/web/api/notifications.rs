use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{Revision, commit, expect_revision};
use crate::config::{EventKind, NotificationsConfig, NtfyConfig, PushoverConfig, SharedConfig};
use crate::state::AppState;
use crate::web::error::{ApiError, ApiResult};

#[derive(Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NotificationSettings {
    revision: u64,
    events: Vec<EventKind>,
    ntfy: NtfyConfig,
    pushover: PushoverConfig,
}

impl NotificationSettings {
    fn of(shared: &SharedConfig) -> Self {
        let n = shared.notifications.clone();
        Self {
            revision: shared.meta.revision,
            events: n.events,
            ntfy: n.ntfy,
            pushover: n.pushover,
        }
    }

    fn into_config(self) -> NotificationsConfig {
        NotificationsConfig {
            events: self.events,
            ntfy: self.ntfy,
            pushover: self.pushover,
        }
    }
}

#[derive(Serialize, JsonSchema)]
pub struct TestResult {
    service: &'static str,
    error: Option<String>,
}

pub async fn show(State(state): State<Arc<AppState>>) -> Json<NotificationSettings> {
    Json(NotificationSettings::of(&state.config().shared))
}

pub async fn replace(
    State(state): State<Arc<AppState>>,
    Json(edited): Json<NotificationSettings>,
) -> ApiResult<Json<Revision>> {
    commit(&state, move |shared| {
        expect_revision(shared, edited.revision)?;
        shared.notifications = edited.into_config();
        Ok(())
    })
    .await
}

/// Sends a test message with the settings as edited, before they are saved.
pub async fn test(
    State(state): State<Arc<AppState>>,
    Json(edited): Json<NotificationSettings>,
) -> ApiResult<Json<Vec<TestResult>>> {
    let settings = edited.into_config();
    settings.validate()?;
    let title = format!("{}: Test", state.config().node.name);
    let results = state
        .notifier
        .deliver(&settings, &title, "Notifications from gerty work.")
        .await;
    if results.is_empty() {
        return Err(ApiError::bad_request("enable ntfy or Pushover first"));
    }
    Ok(Json(
        results
            .into_iter()
            .map(|(service, result)| TestResult {
                service,
                error: result.err().map(|e| format!("{e:#}")),
            })
            .collect(),
    ))
}
