use std::sync::Arc;

use axum::Json;
use axum::extract::State;

use super::{Revision, commit};
use crate::config::SharedConfig;
use crate::state::AppState;
use crate::web::error::ApiResult;

/// Leaves out the admin password and metrics token hashes; `replace` keeps them unless the
/// text sets new ones.
pub async fn show(State(state): State<Arc<AppState>>) -> ApiResult<String> {
    let mut shared = state.config().shared.clone();
    shared.admin.password.clear();
    shared.metrics.token.clear();
    Ok(shared.to_editable_toml()?)
}

pub async fn replace(
    State(state): State<Arc<AppState>>,
    body: String,
) -> ApiResult<Json<Revision>> {
    let mut edited = SharedConfig::from_editable_toml(&body)?;
    commit(&state, move |shared| {
        if !edited.admin.is_set() {
            edited.admin.password = shared.admin.password.clone();
        }
        if !edited.metrics.has_token() {
            edited.metrics.token = shared.metrics.token.clone();
        }
        *shared = SharedConfig {
            meta: shared.meta.clone(),
            ..edited
        };
        Ok(())
    })
    .await
}
