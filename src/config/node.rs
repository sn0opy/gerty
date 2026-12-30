use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::{Result, ensure};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::util::system_hostname;

use super::env::{PEER_SECRET_ENV, PEERS_ENV};

const MIN_PEER_SECRET_LEN: usize = 16;
const MAX_NAME_LEN: usize = 64;
/// Linux allows 15 bytes plus the terminating zero.
const MAX_INTERFACE_NAME_LEN: usize = 15;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    Primary,
    #[default]
    Standby,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NodeConfig {
    pub name: String,
    pub role: Role,
    /// `None` serves DHCP on every interface with an address in a configured subnet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interfaces: Option<Vec<String>>,
    /// Peers to contact besides those found on the LAN; see `peers()`.
    pub peers: Vec<String>,
    pub discovery: bool,
    /// From `GERTY_PEERS`, kept out of the file, which the service rewrites.
    #[serde(skip)]
    pub peers_from_env: Vec<String>,
    /// Overridden by `GERTY_PEER_SECRET`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub peer_secret: String,
    #[serde(skip)]
    pub peer_secret_from_env: Option<String>,
    pub web_listen: SocketAddr,
    /// Certificate chain and key (PEM) for browsers and scrapers; peers always get the
    /// certificate made from the peer secret.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_cert: Option<PathBuf>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_key: Option<PathBuf>,
    pub dns_listen: Vec<SocketAddr>,
    pub ntp_listen: Vec<SocketAddr>,
    pub state_dir: PathBuf,
    pub heartbeat_secs: u64,
    pub failover_secs: u64,
}

impl Default for NodeConfig {
    fn default() -> Self {
        let any = |port| SocketAddr::from(([0, 0, 0, 0], port));
        Self {
            name: system_hostname().unwrap_or_else(|| "gerty".into()),
            role: Role::default(),
            interfaces: None,
            peers: Vec::new(),
            discovery: true,
            peers_from_env: Vec::new(),
            peer_secret: String::new(),
            peer_secret_from_env: None,
            web_listen: any(8067),
            tls_cert: None,
            tls_key: None,
            dns_listen: vec![any(53)],
            ntp_listen: vec![any(123)],
            state_dir: PathBuf::from("/var/lib/gerty"),
            heartbeat_secs: 2,
            failover_secs: 10,
        }
    }
}

impl NodeConfig {
    pub fn peer_secret(&self) -> &str {
        self.peer_secret_from_env
            .as_deref()
            .unwrap_or(&self.peer_secret)
    }

    pub fn peers(&self) -> Vec<String> {
        let mut peers = Vec::new();
        for url in self.peers.iter().chain(&self.peers_from_env) {
            if !peers.contains(url) {
                peers.push(url.clone());
            }
        }
        peers
    }

    pub fn restart_pending(&self, saved: &NodeConfig) -> Vec<&'static str> {
        [
            ("discovery", self.discovery != saved.discovery),
            ("web_listen", self.web_listen != saved.web_listen),
            (
                "tls",
                self.tls_cert != saved.tls_cert || self.tls_key != saved.tls_key,
            ),
        ]
        .into_iter()
        .filter_map(|(name, changed)| changed.then_some(name))
        .collect()
    }

    pub fn joins_peers(&self) -> bool {
        !self.peer_secret().is_empty() && (self.discovery || !self.peers().is_empty())
    }

    pub fn dns_enabled(&self) -> bool {
        !self.dns_listen.is_empty()
    }

    pub fn ntp_enabled(&self) -> bool {
        !self.ntp_listen.is_empty()
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            is_node_name(&self.name),
            "node.name must be 1 to {MAX_NAME_LEN} ASCII characters without spaces"
        );
        for name in self.interfaces.iter().flatten() {
            ensure!(
                is_interface_name(name),
                "node.interfaces: '{name}' is not an interface name"
            );
        }
        ensure!(
            self.peer_secret().is_empty() || self.peer_secret().len() >= MIN_PEER_SECRET_LEN,
            "node.peer_secret or {PEER_SECRET_ENV} must be at least {MIN_PEER_SECRET_LEN} characters"
        );
        ensure!(
            self.peers().is_empty() || !self.peer_secret().is_empty(),
            "node.peers need node.peer_secret or {PEER_SECRET_ENV}"
        );
        for peer in &self.peers() {
            ensure!(
                is_peer_url(peer),
                "peer '{peer}' in node.peers or {PEERS_ENV} must look like https://host:port"
            );
        }
        ensure!(
            self.tls_cert.is_some() == self.tls_key.is_some(),
            "node.tls_cert and node.tls_key go together"
        );
        ensure!(self.heartbeat_secs >= 1, "node.heartbeat_secs must be >= 1");
        ensure!(
            self.failover_secs > self.heartbeat_secs,
            "node.failover_secs must be greater than node.heartbeat_secs"
        );
        Ok(())
    }
}

/// Sent to peers in a header, so plain ASCII only.
fn is_node_name(name: &str) -> bool {
    (1..=MAX_NAME_LEN).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_graphic())
}

/// Peer API paths are appended to it.
fn is_peer_url(url: &str) -> bool {
    reqwest::Url::parse(url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host().is_some()
            && u.username().is_empty()
            && u.password().is_none()
            && u.path() == "/"
            && u.query().is_none()
            && u.fragment().is_none()
    })
}

fn is_interface_name(name: &str) -> bool {
    (1..=MAX_INTERFACE_NAME_LEN).contains(&name.len())
        && name != "."
        && name != ".."
        && name.bytes().all(|b| b.is_ascii_graphic() && b != b'/')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_settings_read_at_startup_need_a_restart() {
        let started = NodeConfig::default();
        let mut saved = started.clone();
        saved.role = Role::Standby;
        saved.failover_secs = 30;
        saved.peers = vec!["https://10.0.0.2:8067".into()];
        saved.dns_listen.clear();
        saved.ntp_listen.clear();
        assert!(started.restart_pending(&saved).is_empty());

        saved.discovery = !started.discovery;
        saved.tls_key = Some("/etc/gerty/key.pem".into());
        assert_eq!(started.restart_pending(&saved), ["discovery", "tls"]);
    }

    #[test]
    fn peer_urls() {
        for url in [
            "https://10.0.0.2:8067",
            "https://dhcp2.lan:8067/",
            "https://[fd00::2]",
        ] {
            assert!(is_peer_url(url), "{url}");
        }
        for url in [
            "http://10.0.0.2:8067",
            "https://",
            "https://10.0.0.2:8067/api",
            "https://u:p@10.0.0.2",
            "https://10.0.0.2?x",
        ] {
            assert!(!is_peer_url(url), "{url}");
        }
    }

    #[test]
    fn node_names() {
        assert!(is_node_name("dhcp1.lan"));
        for name in ["", "dhcp 1", "küche", "a\nb"] {
            assert!(!is_node_name(name), "{name}");
        }
    }

    #[test]
    fn interface_names() {
        for name in ["eth0", "enp3s0", "br-lan", "wlan0.100"] {
            assert!(is_interface_name(name), "{name}");
        }
        for name in ["", ".", "..", "a/b", "eth 0", "averyveryverylongname"] {
            assert!(!is_interface_name(name), "{name}");
        }
    }
}
