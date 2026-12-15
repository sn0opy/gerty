use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, ensure};
use tokio::signal::unix::{SignalKind, signal};
use tokio::task::JoinSet;
use tracing::{info, warn};

use crate::config::{Config, PEER_SECRET_ENV};
use crate::ha::client::PeerClient;
use crate::state::AppState;
use crate::tls::{ClusterCa, ServerTls};
use crate::util::now_secs;
use crate::{dhcp, dns, ha, inventory, notify, ntp, web};

/// Expired lease records are kept this long so returning clients get their old address.
const LEASE_RETENTION_SECS: u64 = 30 * 86_400;
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(60);

type Services = JoinSet<Result<()>>;

pub async fn run(config_path: PathBuf, config: Config) -> Result<()> {
    std::fs::create_dir_all(&config.node.state_dir)
        .with_context(|| format!("creating {}", config.node.state_dir.display()))?;
    let (state, lease_updates) = AppState::new(config_path, config)?;
    let config = state.config();
    info!("starting {} as {:?}", config.node.name, config.node.role);
    if !config.shared.admin.is_set() {
        ensure!(
            config.node.joins_peers(),
            "set admin.password, or a peer secret ({PEER_SECRET_ENV}) to take the config from other nodes"
        );
        warn!("no admin password yet; the web UI unlocks once the config arrives from a peer");
    }

    let cluster = state.peer_key.as_ref().map(ClusterCa::derive).transpose()?;
    let tls = ServerTls::new(&config.node, cluster.as_ref())?;

    let mut services = Services::new();
    if let Some(reload) = tls.reload_loop() {
        services.spawn(reload);
    }
    services.spawn(web::serve(state.clone(), tls.config));
    if let (Some(key), Some(cluster)) = (state.peer_key.clone(), cluster) {
        let peers = Arc::new(PeerClient::new(
            config.node.name.clone(),
            config.node.web_listen.port(),
            key.clone(),
            cluster.client_config()?,
        )?);
        services.spawn(ha::sync::heartbeat_loop(state.clone(), peers.clone()));
        services.spawn(ha::sync::lease_push_loop(
            state.clone(),
            peers,
            lease_updates,
        ));
        if config.node.discovery {
            services.spawn(ha::discovery_loop(state.clone(), key));
        }
    } else {
        // Nobody to push leases to; sending into the closed channel costs nothing.
        drop(lease_updates);
        services.spawn(ha::sync::standalone_loop(state.clone()));
    }
    services.spawn(persist_leases(state.clone()));
    services.spawn(persist_devices(state.clone()));
    services.spawn(inventory::update_loop(state.clone()));
    services.spawn(notify::send_loop(state.clone()));
    services.spawn(housekeeping(state.clone()));
    services.spawn(ntp::supervisor::supervise(state.clone()));
    services.spawn(dns::supervisor::supervise(state.clone()));
    services.spawn(dhcp::supervise(state.clone()));

    let result = run_until_shutdown(&mut services).await;
    info!("shutting down");
    // Waits for a lease or device save in progress, which would race the final ones below.
    services.shutdown().await;
    if let Err(e) = state.leases.flush() {
        warn!("final lease flush failed: {e:#}");
    }
    if let Err(e) = state.inventory.save() {
        warn!("saving devices failed: {e:#}");
    }
    result
}

async fn run_until_shutdown(services: &mut Services) -> Result<()> {
    let mut sigterm = signal(SignalKind::terminate())?;
    tokio::select! {
        Some(finished) = services.join_next() => match finished {
            Ok(Ok(())) => Err(anyhow!("a service stopped unexpectedly")),
            Ok(Err(e)) => Err(e),
            Err(e) => Err(e.into()),
        },
        _ = tokio::signal::ctrl_c() => Ok(()),
        _ = sigterm.recv() => Ok(()),
    }
}

async fn persist_leases(state: Arc<AppState>) -> Result<()> {
    state.leases.persist_loop().await
}

async fn persist_devices(state: Arc<AppState>) -> Result<()> {
    state.inventory.persist_loop().await
}

async fn housekeeping(state: Arc<AppState>) -> Result<()> {
    let mut interval = tokio::time::interval(HOUSEKEEPING_INTERVAL);
    loop {
        interval.tick().await;
        let now = now_secs();
        state.dhcp.offers.purge_expired(now);
        let purged = state.leases.purge_expired(now, LEASE_RETENTION_SECS);
        if purged > 0 {
            info!("purged {purged} old lease records");
        }
    }
}
