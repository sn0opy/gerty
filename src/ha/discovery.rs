use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::net::UdpSocket;
use tracing::{debug, info, warn};

use super::auth::{PeerKey, Signed, is_fresh, sign, verify};
use super::peer_url;
use crate::state::AppState;
use crate::util::{ipv4_interfaces, now_secs};

/// Administratively scoped multicast group (RFC 2365); beacons never leave the local link.
const GROUP: Ipv4Addr = Ipv4Addr::new(239, 255, 80, 67);
const DISCOVERY_PORT: u16 = 8067;
const BEACON_INTERVAL: Duration = Duration::from_secs(30);
const MIN_REPLY_GAP: Duration = Duration::from_secs(1);
const MAX_BEACON: usize = 1024;
const RECEIVE_RETRY: Duration = Duration::from_secs(1);

/// "I am `node`, my web UI and peer API listen on `port`", signed with the peer secret.
#[derive(Serialize, Deserialize)]
struct Beacon {
    node: String,
    port: u16,
    /// Tells our own looped-back beacons apart from another node with the same name.
    instance: u64,
    ts: u64,
    sig: String,
}

impl Beacon {
    fn new(key: &PeerKey, node: &str, port: u16, instance: u64) -> Self {
        Self::at(key, node, port, instance, now_secs())
    }

    fn at(key: &PeerKey, node: &str, port: u16, instance: u64, ts: u64) -> Self {
        let sig = sign(
            key,
            &signed(node, &port.to_string(), &ts.to_string()),
            &instance.to_be_bytes(),
        );
        Self {
            node: node.to_string(),
            port,
            instance,
            ts,
            sig,
        }
    }

    /// Beacons travel in plain text, so a recorded one must not work for long.
    fn verify(&self, key: &PeerKey) -> bool {
        let (port, ts) = (self.port.to_string(), self.ts.to_string());
        let signed = signed(&self.node, &port, &ts);
        is_fresh(self.ts, now_secs())
            && verify(key, &signed, &self.instance.to_be_bytes(), &self.sig)
    }
}

fn signed<'a>(node: &'a str, port: &'a str, ts: &'a str) -> Signed<'a> {
    Signed {
        method: "BEACON",
        path: "",
        ts,
        nonce: "",
        node,
        port,
    }
}

/// Announces this node on every local network and passes nodes with the same secret on
/// to the heartbeat loop, which checks them before they become peers.
pub async fn discovery_loop(state: Arc<AppState>, key: PeerKey) -> Result<()> {
    let socket = bind()?;
    let instance: u64 = rand::random();
    let mut joined = HashSet::new();
    let mut announce = tokio::time::interval(BEACON_INTERVAL);
    let mut last_announced = Instant::now();
    let mut name_clash_reported = false;
    let mut buf = [0u8; MAX_BEACON];
    info!("discovering peers on udp/{DISCOVERY_PORT} ({GROUP})");

    loop {
        tokio::select! {
            _ = announce.tick() => {
                join_new_interfaces(&socket, &mut joined);
                send_beacon(&state, &key, instance).await;
                last_announced = Instant::now();
            }
            received = socket.recv_from(&mut buf) => {
                let (len, src) = match received {
                    Ok(received) => received,
                    Err(e) => {
                        warn!("discovery: {e}");
                        tokio::time::sleep(RECEIVE_RETRY).await;
                        continue;
                    }
                };
                let config = state.config();
                let Ok(beacon) = serde_json::from_slice::<Beacon>(&buf[..len]) else {
                    continue;
                };
                if beacon.instance == instance
                    || !beacon.verify(&key)
                    || !state.peer_replays.first_use(&beacon.sig)
                {
                    continue;
                }
                if beacon.node == config.node.name {
                    if !std::mem::replace(&mut name_clash_reported, true) {
                        warn!("{} also uses our node name; give every node its own node.name", src.ip());
                    }
                    continue;
                }
                if state.ha.knows_node(&beacon.node) {
                    continue;
                }
                let url = peer_url(src.ip(), beacon.port);
                debug!("beacon from {} at {url}", beacon.node);
                state.ha.add_candidate(url);
                if last_announced.elapsed() >= MIN_REPLY_GAP {
                    send_beacon(&state, &key, instance).await;
                    last_announced = Instant::now();
                }
            }
        }
    }
}

/// Several nodes on one machine (or a restarted one) may share the port.
fn bind() -> Result<UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_reuse_port(true)?;
    socket.set_nonblocking(true)?;
    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, DISCOVERY_PORT));
    socket
        .bind(&addr.into())
        .with_context(|| format!("binding discovery socket udp/{addr}"))?;
    Ok(UdpSocket::from_std(socket.into())?)
}

fn local_addresses() -> Vec<Ipv4Addr> {
    let mut addrs: Vec<Ipv4Addr> = ipv4_interfaces()
        .map(|(_, net)| net.addr())
        .filter(|ip| !ip.is_loopback())
        .collect();
    addrs.sort();
    addrs.dedup();
    addrs
}

fn join_new_interfaces(socket: &UdpSocket, joined: &mut HashSet<Ipv4Addr>) {
    for addr in local_addresses() {
        if joined.contains(&addr) {
            continue;
        }
        match socket.join_multicast_v4(GROUP, addr) {
            Ok(()) => {
                joined.insert(addr);
            }
            Err(e) => debug!("joining {GROUP} on {addr}: {e}"),
        }
    }
}

async fn send_beacon(state: &AppState, key: &PeerKey, instance: u64) {
    let config = state.config();
    let beacon = Beacon::new(
        key,
        &config.node.name,
        config.node.web_listen.port(),
        instance,
    );
    let Ok(payload) = serde_json::to_vec(&beacon) else {
        return;
    };
    for addr in local_addresses() {
        if let Err(e) = send_on(addr, &payload).await {
            debug!("sending beacon via {addr}: {e:#}");
        }
    }
}

async fn send_on(interface: Ipv4Addr, payload: &[u8]) -> Result<()> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_multicast_if_v4(&interface)?;
    socket.set_multicast_ttl_v4(1)?;
    socket.set_multicast_loop_v4(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((interface, 0)).into())?;
    let socket = UdpSocket::from_std(socket.into())?;
    socket
        .send_to(payload, SocketAddr::from((GROUP, DISCOVERY_PORT)))
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beacons_need_the_same_secret() {
        let key = PeerKey::derive("a-long-shared-secret").unwrap();
        let other = PeerKey::derive("another-secret-value").unwrap();
        let beacon = Beacon::new(&key, "dhcp2", 8067, 7);
        assert!(beacon.verify(&key));
        assert!(!beacon.verify(&other));

        let moved = Beacon {
            port: 9000,
            ..Beacon::new(&key, "dhcp2", 8067, 7)
        };
        assert!(!moved.verify(&key));

        let old = now_secs() - 3600;
        assert!(!Beacon::at(&key, "dhcp2", 8067, 7, old).verify(&key));
    }
}
