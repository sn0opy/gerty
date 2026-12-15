use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::Result;
use tokio::task::JoinSet;
use tracing::{debug, info, warn};

use super::client::PeerClient;
use super::clock;
use crate::config::Meta;
use crate::notify::Notice;
use crate::state::{AppState, LeaseUpdates};
use crate::util::{lock, now_ms};

const PROBE_RETRY: Duration = Duration::from_secs(60);
const OWN_ADDRESS_RETRY: Duration = Duration::from_secs(3600);

/// Heartbeats all peers and decides whether we serve DHCP. Lease and config sync run on
/// their own, so a slow peer cannot hold up that decision past the failover time.
pub async fn heartbeat_loop(state: Arc<AppState>, client: Arc<PeerClient>) -> Result<()> {
    let mut changes = state.config_changes();
    let syncing = Arc::new(Mutex::new(HashSet::new()));
    loop {
        let config = state.config();
        state.ha.set_configured(&config.node.peers());
        let mut checks = JoinSet::new();
        for url in state.ha.urls() {
            let state = state.clone();
            let client = client.clone();
            checks.spawn(async move { check_peer(&state, &client, url).await });
        }
        let due = checks.join_all().await;
        if let Some(serving) = state.ha.update_serving(&config.node) {
            state.notify(Notice::serving(serving));
        }
        for sync in due.into_iter().flatten() {
            start_sync(&state, &client, &syncing, sync);
        }
        learn_new_peers(&state, &client).await;

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(config.node.heartbeat_secs)) => {}
            _ = changes.changed() => {}
        }
    }
}

/// Without a peer secret there is nobody to sync with; the role alone decides whether we serve.
pub async fn standalone_loop(state: Arc<AppState>) -> Result<()> {
    let mut changes = state.config_changes();
    loop {
        let config = state.config();
        state.ha.update_serving(&config.node);
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(config.node.heartbeat_secs)) => {}
            _ = changes.changed() => {}
        }
    }
}

/// Candidates become peers once they answer correctly signed and turn out to be new.
async fn learn_new_peers(state: &AppState, client: &Arc<PeerClient>) {
    let mut probes = JoinSet::new();
    for url in state.ha.take_candidates() {
        let client = client.clone();
        probes.spawn(async move {
            let result = client.status(&url).await;
            (url, result)
        });
    }
    let own_name = state.config().node.name.clone();
    for (url, result) in probes.join_all().await {
        match result {
            Ok(info) if info.name == own_name => state.ha.reject(url, OWN_ADDRESS_RETRY),
            Ok(info) if state.ha.knows_node(&info.name) => state.ha.reject(url, PROBE_RETRY),
            Ok(info) => {
                info!("found peer {url} ({})", info.name);
                state.ha.add_learned(&url, info);
            }
            Err(e) => {
                debug!("candidate peer {url}: {e:#}");
                state.ha.reject(url, PROBE_RETRY);
            }
        }
    }
}

/// What a peer's heartbeat showed is out of step with us.
struct SyncDue {
    url: String,
    leases: bool,
    remote_meta: Meta,
}

async fn check_peer(state: &AppState, client: &PeerClient, url: String) -> Option<SyncDue> {
    let sent_ms = now_ms();
    let info = match client.status(&url).await {
        Ok(info) => info,
        Err(e) => {
            let error = format!("{e:#}");
            if let Some(name) = state.ha.record_failure(&url, error.clone()) {
                state.notify(Notice::peer(&name, &url, Some(&error)));
            }
            return None;
        }
    };
    let clock_offset_ms = clock::offset_ms(sent_ms, now_ms(), info.time_ms);
    let remote_meta = info.config_meta.clone();
    for peer in &info.peers {
        state.ha.add_candidate(peer.clone());
    }

    let name = info.name.clone();
    let config = state.config();
    let contact = state
        .ha
        .record_success(&url, info, clock_offset_ms, &config.node.name);
    if contact.returned {
        state.notify(Notice::peer(&name, &url, None));
    }
    let local_meta = &config.shared.meta;
    let config_differs =
        remote_meta.is_newer_than(local_meta) || local_meta.is_newer_than(&remote_meta);
    (contact.needs_sync || config_differs).then_some(SyncDue {
        url,
        leases: contact.needs_sync,
        remote_meta,
    })
}

/// At most one sync per peer at a time.
fn start_sync(
    state: &Arc<AppState>,
    client: &Arc<PeerClient>,
    syncing: &Arc<Mutex<HashSet<String>>>,
    due: SyncDue,
) {
    if !lock(syncing).insert(due.url.clone()) {
        return;
    }
    let (state, client, syncing) = (state.clone(), client.clone(), syncing.clone());
    tokio::spawn(async move {
        sync_peer(&state, &client, &due).await;
        lock(&syncing).remove(&due.url);
    });
}

async fn sync_peer(state: &Arc<AppState>, client: &PeerClient, due: &SyncDue) {
    let url = due.url.as_str();
    if due.leases {
        // Before the snapshot, so that leases handed out meanwhile are pushed as well.
        state.ha.mark_in_sync(url);
        match exchange_all_leases(state, client, url).await {
            Ok(updated) => info!("lease sync with {url} complete ({updated} updated locally)"),
            Err(e) => state.ha.mark_out_of_sync(url, format!("lease sync: {e:#}")),
        }
    }
    if let Err(e) = reconcile_config(state, client, url, &due.remote_meta).await {
        warn!("config sync with {url} failed: {e:#}");
    }
}

async fn exchange_all_leases(state: &AppState, client: &PeerClient, url: &str) -> Result<usize> {
    let remote = client.leases(url).await?;
    let updated = state.merge_leases(remote);
    client.push_leases(url, &state.leases.snapshot()).await?;
    Ok(updated)
}

async fn reconcile_config(
    state: &Arc<AppState>,
    client: &PeerClient,
    url: &str,
    remote_meta: &Meta,
) -> Result<()> {
    let config = state.config();
    let local = &config.shared;
    if remote_meta.is_newer_than(&local.meta) {
        let remote = client.config(url).await?;
        let revision = remote.meta.revision;
        if state.blocking(|s| s.accept_remote_shared(remote)).await? {
            info!("adopted config revision {revision} from {url}");
        }
    } else if local.meta.is_newer_than(remote_meta) {
        client.push_config(url, local).await?;
        info!("pushed config revision {} to {url}", local.meta.revision);
    }
    Ok(())
}

/// Streams local lease changes to in-sync peers in batches.
pub async fn lease_push_loop(
    state: Arc<AppState>,
    client: Arc<PeerClient>,
    mut updates: LeaseUpdates,
) -> Result<()> {
    let mut batch = Vec::new();
    while updates.recv_many(&mut batch, usize::MAX).await > 0 {
        let leases = Arc::new(std::mem::take(&mut batch));
        let mut pushes = JoinSet::new();
        for url in state.ha.in_sync_urls() {
            let client = client.clone();
            let leases = leases.clone();
            pushes.spawn(async move {
                let result = client.push_leases(&url, &leases).await;
                (url, result)
            });
        }
        for (url, result) in pushes.join_all().await {
            if let Err(e) = result {
                warn!("lease push to {url} failed: {e:#}");
                state
                    .ha
                    .mark_out_of_sync(&url, format!("lease push: {e:#}"));
            }
        }
    }
    Ok(())
}
