use std::net::{Ipv4Addr, SocketAddr};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::{Meta, NodeConfig, Role};
use crate::dhcp::wanted_interfaces;
use crate::state::AppState;
use crate::util::{concrete_addrs, host_ipv4s, now_ms};

pub const STATUS_PATH: &str = "/api/peer/status";
pub const LEASES_PATH: &str = "/api/peer/leases";
pub const REMOVED_DEVICES_PATH: &str = "/api/peer/devices/removed";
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
    #[serde(default)]
    pub services: ServiceAddrs,
}

/// Where a node serves DNS and NTP, with wildcards replaced by the addresses they stand for.
/// Nodes that predate it report none.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ServiceAddrs {
    pub dns: Vec<SocketAddr>,
    pub ntp: Vec<SocketAddr>,
}

impl ServiceAddrs {
    pub fn of(node: &NodeConfig, wildcard: &[Ipv4Addr]) -> Self {
        Self {
            dns: concrete_addrs(&node.dns_listen, wildcard),
            ntp: concrete_addrs(&node.ntp_listen, wildcard),
        }
    }

    pub fn of_host(node: &NodeConfig) -> Self {
        Self::of(node, &host_ipv4s())
    }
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
            services: ServiceAddrs::of_host(&config.node),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_peers_report_no_services() {
        let json = r#"{"name":"dhcp2","role":"standby","serving":false,"dhcp":true,
            "config_meta":{"revision":1,"updated_at":0},"peers":[],"time_ms":0}"#;
        let info: PeerInfo = serde_json::from_str(json).unwrap();
        assert_eq!(info.services, ServiceAddrs::default());
    }
}
