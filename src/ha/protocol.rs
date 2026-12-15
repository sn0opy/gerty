use serde::{Deserialize, Serialize};

use crate::config::{Meta, Role};
use crate::dhcp::wanted_interfaces;
use crate::state::AppState;
use crate::util::now_ms;

pub const STATUS_PATH: &str = "/api/peer/status";
pub const LEASES_PATH: &str = "/api/peer/leases";
pub const CONFIG_PATH: &str = "/api/peer/config";
pub const MAX_BODY: usize = 32 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PeerInfo {
    pub name: String,
    pub role: Role,
    pub serving: bool,
    /// Has interfaces to serve DHCP on; a node without them cannot take over.
    pub dhcp: bool,
    pub config_meta: Meta,
    /// Peers this node can reach.
    pub peers: Vec<String>,
    pub time_ms: u64,
}

impl PeerInfo {
    pub fn of(state: &AppState) -> Self {
        let config = state.config();
        Self {
            name: config.node.name.clone(),
            role: config.node.role,
            serving: state.ha.serving(),
            dhcp: !wanted_interfaces(&config).is_empty(),
            config_meta: config.shared.meta.clone(),
            peers: state.ha.reachable_urls(),
            time_ms: now_ms(),
        }
    }
}
