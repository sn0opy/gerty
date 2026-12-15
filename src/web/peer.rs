use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use tracing::info;

use super::error::ApiResult;
use crate::config::SharedConfig;
use crate::ha::PeerInfo;
use crate::leases::Lease;
use crate::state::AppState;

pub async fn status(State(state): State<Arc<AppState>>) -> Json<PeerInfo> {
    Json(PeerInfo::of(&state))
}

pub async fn leases(State(state): State<Arc<AppState>>) -> Json<Vec<Lease>> {
    Json(state.leases.snapshot())
}

pub async fn receive_leases(
    State(state): State<Arc<AppState>>,
    Json(leases): Json<Vec<Lease>>,
) -> Json<()> {
    state.merge_leases(leases);
    Json(())
}

pub async fn config(State(state): State<Arc<AppState>>) -> Json<SharedConfig> {
    Json(state.config().shared.clone())
}

pub async fn receive_config(
    State(state): State<Arc<AppState>>,
    Json(shared): Json<SharedConfig>,
) -> ApiResult<Json<()>> {
    let revision = shared.meta.revision;
    if state.blocking(|s| s.accept_remote_shared(shared)).await? {
        info!("received config revision {revision} from peer");
    }
    Ok(Json(()))
}
