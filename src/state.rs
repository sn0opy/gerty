use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use anyhow::{Context, Result};
use tokio::sync::{mpsc, watch};
use tracing::info;

use crate::config::{Config, NodeConfig, Role, SharedConfig};
use crate::dhcp::DhcpRuntime;
use crate::dns::Forwarder;
use crate::dns::filter::FilterEngine;
use crate::dns::stats::QueryStats;
use crate::ha::HaState;
use crate::ha::auth::{PeerKey, ReplayGuard};
use crate::inventory::Inventory;
use crate::leases::{Lease, LeaseStore};
use crate::notify::{Notice, Notifier};
use crate::ntp::clock::ClockState;
use crate::ntp::source::SourceBoard;
use crate::problems::Problems;
use crate::util::{atomic_write, lock, read, write};
use crate::web::SessionKey;

pub const LEASE_FILE: &str = "leases.jsonl";
/// Fingerprint of the shared config as last written, to notice edits made by hand.
const SHARED_FINGERPRINT_FILE: &str = "shared-config.sha256";

pub struct AppState {
    config_path: PathBuf,
    config: RwLock<Arc<Config>>,
    config_write: Mutex<()>,
    config_changed: watch::Sender<()>,
    pub started_node: NodeConfig,
    pub leases: LeaseStore,
    pub inventory: Inventory,
    lease_updates: mpsc::UnboundedSender<Lease>,
    pub dhcp: DhcpRuntime,
    pub ha: HaState,
    pub clock: ClockState,
    pub ntp_sources: SourceBoard,
    pub filter: FilterEngine,
    pub forwarder: Forwarder,
    pub dns_stats: QueryStats,
    /// `None` without a peer secret: no replication, no discovery.
    pub peer_key: Option<PeerKey>,
    pub peer_replays: ReplayGuard,
    pub sessions: SessionKey,
    pub notifier: Notifier,
    pub problems: Problems,
}

pub type LeaseUpdates = mpsc::UnboundedReceiver<Lease>;

impl AppState {
    pub fn new(config_path: PathBuf, mut config: Config) -> Result<(Arc<Self>, LeaseUpdates)> {
        if take_local_edits(&mut config)? {
            save(&config_path, &config)?;
        }
        let leases = LeaseStore::open(config.node.state_dir.join(LEASE_FILE))?;
        let inventory = Inventory::open(&config.node.state_dir, &leases.read());
        let sessions = SessionKey::load_or_create(&config.node.state_dir)?;
        let ha = HaState::new(&config.node.peers());
        let (lease_updates, lease_updates_rx) = mpsc::unbounded_channel();
        let filter = FilterEngine::new(&config.shared.filtering);
        let forwarder = Forwarder::new(&config.shared.dns);
        let secret = config.node.peer_secret();
        let peer_key = (!secret.is_empty())
            .then(|| PeerKey::derive(secret))
            .transpose()?;
        let state = Self {
            started_node: config.node.clone(),
            config_path,
            config: RwLock::new(Arc::new(config)),
            config_write: Mutex::new(()),
            config_changed: watch::Sender::new(()),
            leases,
            inventory,
            lease_updates,
            dhcp: DhcpRuntime::default(),
            ha,
            clock: ClockState::default(),
            ntp_sources: SourceBoard::default(),
            filter,
            forwarder,
            dns_stats: QueryStats::default(),
            peer_key,
            peer_replays: ReplayGuard::default(),
            sessions,
            notifier: Notifier::new()?,
            problems: Problems::default(),
        };
        Ok((Arc::new(state), lease_updates_rx))
    }

    pub fn config(&self) -> Arc<Config> {
        read(&self.config).clone()
    }

    pub fn config_changes(&self) -> watch::Receiver<()> {
        self.config_changed.subscribe()
    }

    pub fn commit_lease(&self, lease: Lease) {
        let config = self.config();
        let lease = self.leases.commit(lease, &config.node.name);
        self.dhcp.cursors.reopen();
        let new_device = self.inventory.observe(&lease);
        if let Some(device) =
            new_device.filter(|d| config.shared.dhcp.reservations.by_mac(d.mac).is_none())
        {
            let vendors = self.inventory.vendors.table();
            let notice = Notice::new_device(&device, vendors.lookup(device.mac));
            self.notifier.send(&config.shared.notifications, notice);
        }
        let _ = self.lease_updates.send(lease);
    }

    pub fn notify(&self, notice: Notice) {
        self.notifier
            .send(&self.config().shared.notifications, notice);
    }

    /// Takes leases from a peer; whoever handed them out reports new devices.
    pub fn merge_leases(&self, incoming: Vec<Lease>) -> usize {
        let accepted = self.leases.merge(incoming);
        self.dhcp.cursors.reopen();
        for lease in &accepted {
            self.inventory.observe(lease);
        }
        accepted.len()
    }

    /// Config writes save and fsync the file, so callers on the async workers go through here.
    pub async fn blocking<T, F>(self: &Arc<Self>, work: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce(&AppState) -> Result<T> + Send + 'static,
    {
        let state = self.clone();
        tokio::task::spawn_blocking(move || work(&state)).await?
    }

    pub fn update_shared<F>(&self, edit: F) -> Result<Arc<Config>>
    where
        F: FnOnce(&mut SharedConfig) -> Result<()>,
    {
        let _guard = lock(&self.config_write);
        let current = self.config();
        let mut next = (*current).clone();
        edit(&mut next.shared)?;
        next.shared.validate()?;
        next.shared.hash_secrets()?;
        next.shared.meta = current.shared.meta.next(&current.node.name);
        self.install(next)
    }

    /// Settings of this node only; they are not replicated and keep the revision.
    pub fn update_node<F>(&self, edit: F) -> Result<Arc<Config>>
    where
        F: FnOnce(&mut NodeConfig) -> Result<()>,
    {
        let _guard = lock(&self.config_write);
        let mut next = (*self.config()).clone();
        edit(&mut next.node)?;
        next.node.validate()?;
        self.install(next)
    }

    pub fn accept_remote_shared(&self, remote: SharedConfig) -> Result<bool> {
        let _guard = lock(&self.config_write);
        let current = self.config();
        if !remote.meta.is_newer_than(&current.shared.meta) {
            return Ok(false);
        }
        remote.validate()?;
        let mut next = (*current).clone();
        next.shared = remote;
        next.shared.hash_secrets()?;
        self.install(next)?;
        Ok(true)
    }

    fn install(&self, next: Config) -> Result<Arc<Config>> {
        save(&self.config_path, &next)?;
        let previous = self.config();
        let next = Arc::new(next);
        *write(&self.config) = next.clone();
        self.filter
            .apply_config(&previous.shared.filtering, &next.shared.filtering);
        self.forwarder
            .apply_config(&previous.shared.dns, &next.shared.dns);
        self.config_changed.send_replace(());
        Ok(next)
    }
}

fn save(path: &Path, config: &Config) -> Result<()> {
    config.save(path)?;
    let fingerprint = config.node.state_dir.join(SHARED_FINGERPRINT_FILE);
    atomic_write(&fingerprint, config.shared.fingerprint().as_bytes())
        .with_context(|| format!("writing {}", fingerprint.display()))
}

/// Shared sections edited by hand get a new revision so that peers adopt them. A standby
/// that starts for the first time takes the config from its peers instead.
fn take_local_edits(config: &mut Config) -> Result<bool> {
    let hashed = config.shared.hash_secrets()?;
    let fingerprint_file = config.node.state_dir.join(SHARED_FINGERPRINT_FILE);
    let known = std::fs::read_to_string(&fingerprint_file).ok();
    let first_start = known.is_none();
    let edited =
        known.as_deref() != Some(config.shared.fingerprint().as_str()) && !config.shared.is_blank();
    let joins_peers = first_start && config.node.role == Role::Standby && config.node.joins_peers();
    if edited && !joins_peers {
        config.shared.meta = config.shared.meta.next(&config.node.name);
        info!(
            "local config changes published as revision {}",
            config.shared.meta.revision
        );
    }
    Ok(hashed || edited || first_start)
}
