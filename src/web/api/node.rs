use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::ensure;
use axum::Json;
use axum::extract::State;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::config::{Config, Role};
use crate::dhcp::wanted_interfaces;
use crate::state::AppState;
use crate::tls::{check_files, generated_cert_path};
use crate::util::ipv4_interfaces;
use crate::web::error::ApiResult;

#[derive(Serialize, JsonSchema)]
pub struct NodeSettings {
    name: String,
    role: Role,
    /// `null`: every interface with an address in a subnet.
    interfaces: Option<Vec<String>>,
    available: Vec<Interface>,
    dhcp_listening_on: Vec<String>,
    peers: Vec<String>,
    env_peers: Vec<String>,
    discovery: bool,
    heartbeat_secs: u64,
    failover_secs: u64,
    web_listen: SocketAddr,
    dns_listen: Vec<SocketAddr>,
    ntp_listen: Vec<SocketAddr>,
    tls_cert: Option<PathBuf>,
    tls_key: Option<PathBuf>,
    generated_cert: PathBuf,
    state_dir: PathBuf,
    peer_secret: SecretSource,
}

#[derive(Serialize, JsonSchema)]
#[serde(rename_all = "lowercase")]
enum SecretSource {
    Env,
    File,
    Unset,
}

#[derive(Serialize, JsonSchema)]
struct Interface {
    name: String,
    addresses: Vec<String>,
    in_subnet: bool,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NodeEdit {
    role: Role,
    /// Omitted or `null`: every interface with an address in a subnet.
    interfaces: Option<Vec<String>>,
    peers: Vec<String>,
    discovery: bool,
    #[schemars(range(min = 1))]
    heartbeat_secs: u64,
    /// Must be greater than heartbeat_secs.
    #[schemars(range(min = 2))]
    failover_secs: u64,
    /// IP address and port, e.g. 0.0.0.0:8067 or [::]:8067.
    web_listen: SocketAddr,
    dns_listen: Vec<SocketAddr>,
    ntp_listen: Vec<SocketAddr>,
    /// Omitted or `null`: the generated certificate.
    tls_cert: Option<PathBuf>,
    /// Set together with `tls_cert`.
    tls_key: Option<PathBuf>,
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    /// HTTPS origin of a peer (no path, credentials, query or fragment).
    #[schemars(url)]
    url: String,
}

pub async fn show(State(state): State<Arc<AppState>>) -> Json<NodeSettings> {
    Json(settings_of(&state.config()))
}

pub async fn replace(
    State(state): State<Arc<AppState>>,
    Json(edit): Json<NodeEdit>,
) -> ApiResult<Json<NodeSettings>> {
    let config = state
        .blocking(move |s| {
            if let (Some(cert), Some(key)) = (&edit.tls_cert, &edit.tls_key) {
                check_files(cert, key)?;
            }
            s.update_node(|node| {
                node.role = edit.role;
                node.interfaces = edit.interfaces;
                node.peers = edit.peers;
                node.discovery = edit.discovery;
                node.heartbeat_secs = edit.heartbeat_secs;
                node.failover_secs = edit.failover_secs;
                node.web_listen = edit.web_listen;
                node.dns_listen = edit.dns_listen;
                node.ntp_listen = edit.ntp_listen;
                node.tls_cert = edit.tls_cert;
                node.tls_key = edit.tls_key;
                Ok(())
            })
        })
        .await?;
    Ok(Json(settings_of(&config)))
}

pub async fn pin(
    State(state): State<Arc<AppState>>,
    Json(pin): Json<Pin>,
) -> ApiResult<Json<NodeSettings>> {
    let config = state
        .blocking(move |s| {
            s.update_node(|node| {
                ensure!(
                    !node.peers().contains(&pin.url),
                    "{} is already a configured peer",
                    pin.url
                );
                node.peers.push(pin.url);
                Ok(())
            })
        })
        .await?;
    Ok(Json(settings_of(&config)))
}

fn settings_of(config: &Config) -> NodeSettings {
    let node = &config.node;
    NodeSettings {
        name: node.name.clone(),
        role: node.role,
        interfaces: node.interfaces.clone(),
        available: interfaces(config),
        dhcp_listening_on: wanted_interfaces(config),
        peers: node.peers.clone(),
        env_peers: node.peers_from_env.clone(),
        discovery: node.discovery,
        heartbeat_secs: node.heartbeat_secs,
        failover_secs: node.failover_secs,
        web_listen: node.web_listen,
        dns_listen: node.dns_listen.clone(),
        ntp_listen: node.ntp_listen.clone(),
        tls_cert: node.tls_cert.clone(),
        tls_key: node.tls_key.clone(),
        generated_cert: generated_cert_path(&node.state_dir),
        state_dir: node.state_dir.clone(),
        peer_secret: if node.peer_secret_from_env.is_some() {
            SecretSource::Env
        } else if !node.peer_secret.is_empty() {
            SecretSource::File
        } else {
            SecretSource::Unset
        },
    }
}

fn interfaces(config: &Config) -> Vec<Interface> {
    let subnets = &config.shared.dhcp.subnets;
    let mut available: BTreeMap<String, Interface> = BTreeMap::new();
    for (name, net) in ipv4_interfaces().filter(|(_, net)| !net.addr().is_loopback()) {
        let interface = available.entry(name.clone()).or_insert_with(|| Interface {
            name,
            addresses: Vec::new(),
            in_subnet: false,
        });
        interface.addresses.push(net.to_string());
        interface.in_subnet |= subnets.iter().any(|s| s.cidr.contains(&net.addr()));
    }
    available.into_values().collect()
}
