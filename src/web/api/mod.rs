pub mod config;
pub mod devices;
pub mod dhcp;
pub mod dns;
pub mod filtering;
pub mod leases;
pub mod node;
pub mod notifications;
pub mod reservations;
pub mod settings;

use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::{Meta, Role, SharedConfig};
use crate::ha::{self, PeerView, ServiceAddrs};
use crate::ntp::clock::SyncInfo;
use crate::ntp::source::SourceView;
use crate::problems::Problem;
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::error::ApiResult;

#[derive(Deserialize, JsonSchema)]
pub struct MacPath {
    #[schemars(with = "crate::mac::MacAddr")]
    mac: String,
}

#[derive(Serialize, JsonSchema)]
pub struct Status {
    node: String,
    role: Role,
    serving: bool,
    config: Meta,
    peers: Vec<PeerView>,
    leases_active: usize,
    leases_total: usize,
    ntp: Option<SyncInfo>,
    ntp_sources: Vec<SourceView>,
    problems: Vec<Problem>,
    restart_pending: Vec<&'static str>,
    services: ServiceAddrs,
}

#[derive(Serialize, JsonSchema)]
pub struct Revision {
    revision: u64,
}

async fn commit<F>(state: &Arc<AppState>, edit: F) -> ApiResult<Json<Revision>>
where
    F: FnOnce(&mut SharedConfig) -> anyhow::Result<()> + Send + 'static,
{
    let config = state.blocking(move |s| s.update_shared(edit)).await?;
    Ok(Json(Revision {
        revision: config.shared.meta.revision,
    }))
}

/// Forms send the revision they were loaded at, so edits made elsewhere meanwhile aren't lost.
fn expect_revision(shared: &SharedConfig, loaded: u64) -> anyhow::Result<()> {
    anyhow::ensure!(
        shared.meta.revision == loaded,
        "the configuration changed in the meantime (now revision {}); reload and apply your changes again",
        shared.meta.revision
    );
    Ok(())
}

pub async fn status(State(state): State<Arc<AppState>>) -> Json<Status> {
    let config = state.config();
    let (leases_active, leases_total) = {
        let leases = state.leases.read();
        let now = now_secs();
        (
            leases.iter().filter(|l| l.is_active(now)).count(),
            leases.len(),
        )
    };
    let peers = state.ha.views();
    let mut problems = state.problems.list();
    problems.extend(peers.iter().filter_map(ha::clock::problem));
    Json(Status {
        node: config.node.name.clone(),
        role: config.node.role,
        serving: state.ha.serving(),
        config: config.shared.meta.clone(),
        peers,
        leases_active,
        leases_total,
        ntp: state.clock.current(),
        ntp_sources: state.ntp_sources.get(),
        problems,
        restart_pending: state.started_node.restart_pending(&config.node),
        services: ServiceAddrs::of_host(&config.node),
    })
}
