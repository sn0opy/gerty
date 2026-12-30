use std::collections::{HashMap, HashSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;
use tracing::{info, warn};

use super::failover::{AlivePeer, should_serve};
use super::{PeerInfo, ServiceAddrs};
use crate::config::{NodeConfig, Role};
use crate::util::lock;

/// How a peer seen at `ip` with its web server on `port` is addressed; also its identity among
/// known peers and candidates.
pub fn peer_url(ip: IpAddr, port: u16) -> String {
    format!("https://{}", SocketAddr::new(ip.to_canonical(), port))
}

const MAX_CANDIDATES: usize = 64;
const PROBES_PER_ROUND: usize = 16;
const FORGET_AFTER: Duration = Duration::from_secs(3600);

struct Peer {
    url: String,
    configured: bool,
    added: Instant,
    info: Option<PeerInfo>,
    reachable: bool,
    last_seen: Option<Instant>,
    last_error: Option<String>,
    in_sync: bool,
    clock_offset_ms: i64,
}

impl Peer {
    fn new(url: &str, configured: bool) -> Self {
        Self {
            url: url.to_string(),
            configured,
            added: Instant::now(),
            info: None,
            reachable: false,
            last_seen: None,
            last_error: None,
            in_sync: false,
            clock_offset_ms: 0,
        }
    }

    fn seen_within(&self, window: Duration) -> bool {
        self.last_seen.is_some_and(|t| t.elapsed() < window)
    }

    fn is_stale(&self) -> bool {
        !self.configured && self.added.elapsed() > FORGET_AFTER && !self.seen_within(FORGET_AFTER)
    }

    fn name(&self) -> Option<&str> {
        self.info.as_ref().map(|i| i.name.as_str())
    }
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct PeerView {
    pub url: String,
    pub configured: bool,
    pub name: Option<String>,
    pub role: Option<Role>,
    pub serving: bool,
    pub reachable: bool,
    pub last_seen_secs: Option<u64>,
    pub last_error: Option<String>,
    pub in_sync: bool,
    /// How far the peer's clock is ahead of ours.
    pub clock_offset_ms: Option<i64>,
    pub services: ServiceAddrs,
}

#[derive(Clone, Debug)]
pub struct KnownNode {
    pub name: String,
    pub reachable: bool,
    pub serving: bool,
    pub services: ServiceAddrs,
}

pub struct HaState {
    peers: Mutex<Vec<Peer>>,
    /// Addresses heard of through discovery, callers or other peers, still to be checked.
    candidates: Mutex<HashSet<String>>,
    /// Candidates that did not check out, and when they may be tried again.
    rejected: Mutex<HashMap<String, Instant>>,
    serving: AtomicBool,
    /// Whether serving was decided before, so that starting up isn't reported as a change.
    decided: AtomicBool,
    started: Instant,
}

pub(super) struct Contact {
    pub needs_sync: bool,
    /// It was reachable before and now answers again.
    pub returned: bool,
}

impl HaState {
    pub fn new(urls: &[String]) -> Self {
        Self {
            peers: Mutex::new(urls.iter().map(|url| Peer::new(url, true)).collect()),
            candidates: Mutex::default(),
            rejected: Mutex::default(),
            serving: AtomicBool::new(false),
            decided: AtomicBool::new(false),
            started: Instant::now(),
        }
    }

    /// Follows the configured peer list and forgets learned peers that are long gone.
    pub fn set_configured(&self, urls: &[String]) {
        let mut peers = lock(&self.peers);
        peers.retain(|p| (!p.configured || urls.contains(&p.url)) && !p.is_stale());
        for url in urls {
            match peers.iter_mut().find(|p| &p.url == url) {
                Some(peer) => peer.configured = true,
                None => peers.push(Peer::new(url, true)),
            }
        }
    }

    pub fn urls(&self) -> Vec<String> {
        lock(&self.peers).iter().map(|p| p.url.clone()).collect()
    }

    /// Peers we can reach, passed on so that every node ends up knowing every other.
    pub fn reachable_urls(&self) -> Vec<String> {
        lock(&self.peers)
            .iter()
            .filter(|p| p.reachable)
            .map(|p| p.url.clone())
            .collect()
    }

    /// A node only reachable under an old address counts as unknown, so that it is found
    /// again at its new one.
    pub fn node_names(&self) -> Vec<String> {
        lock(&self.peers)
            .iter()
            .filter_map(|p| p.name().map(String::from))
            .collect()
    }

    pub fn knows_node(&self, name: &str) -> bool {
        lock(&self.peers)
            .iter()
            .any(|p| p.reachable && p.name() == Some(name))
    }

    pub fn note_caller(&self, url: String, node: &str) {
        if !self.knows_node(node) {
            self.add_candidate(url);
        }
    }

    pub fn add_candidate(&self, url: String) {
        let known = lock(&self.peers).iter().any(|p| p.url == url);
        let rejected = lock(&self.rejected)
            .get(&url)
            .is_some_and(|until| Instant::now() < *until);
        let mut candidates = lock(&self.candidates);
        if !known && !rejected && candidates.len() < MAX_CANDIDATES {
            candidates.insert(url);
        }
    }

    pub(super) fn take_candidates(&self) -> Vec<String> {
        let mut candidates = lock(&self.candidates);
        let batch: Vec<String> = candidates.iter().take(PROBES_PER_ROUND).cloned().collect();
        for url in &batch {
            candidates.remove(url);
        }
        batch
    }

    pub(super) fn reject(&self, url: String, retry_after: Duration) {
        let mut rejected = lock(&self.rejected);
        let now = Instant::now();
        rejected.retain(|_, until| *until > now);
        rejected.insert(url, now + retry_after);
    }

    /// Adds a candidate that just answered, so that other addresses of the same node are
    /// recognized right away.
    pub(super) fn add_learned(&self, url: &str, info: PeerInfo) {
        let mut peers = lock(&self.peers);
        if !peers.iter().any(|p| p.url == url) {
            peers.push(Peer {
                info: Some(info),
                reachable: true,
                last_seen: Some(Instant::now()),
                ..Peer::new(url, false)
            });
        }
    }

    pub fn serving(&self) -> bool {
        self.serving.load(Ordering::Relaxed)
    }

    pub fn views(&self) -> Vec<PeerView> {
        lock(&self.peers)
            .iter()
            .map(|p| PeerView {
                url: p.url.clone(),
                configured: p.configured,
                name: p.info.as_ref().map(|i| i.name.clone()),
                role: p.info.as_ref().map(|i| i.role),
                serving: p.reachable && p.info.as_ref().is_some_and(|i| i.serving),
                reachable: p.reachable,
                last_seen_secs: p.last_seen.map(|t| t.elapsed().as_secs()),
                last_error: p.last_error.clone(),
                in_sync: p.reachable && p.in_sync,
                clock_offset_ms: p.reachable.then_some(p.clock_offset_ms),
                services: p
                    .info
                    .as_ref()
                    .map(|i| i.services.clone())
                    .unwrap_or_default(),
            })
            .collect()
    }

    /// One entry per node that ever answered; where a node is known under several addresses,
    /// a reachable one wins.
    pub fn nodes(&self) -> Vec<KnownNode> {
        let mut nodes: Vec<KnownNode> = Vec::new();
        for peer in lock(&self.peers).iter() {
            let Some(info) = &peer.info else { continue };
            let node = KnownNode {
                name: info.name.clone(),
                reachable: peer.reachable,
                serving: peer.reachable && info.serving,
                services: info.services.clone(),
            };
            match nodes.iter_mut().find(|n| n.name == node.name) {
                Some(known) if node.reachable && !known.reachable => *known = node,
                Some(_) => {}
                None => nodes.push(node),
            }
        }
        nodes
    }

    /// Peers that receive incremental lease pushes; the rest catch up with a full sync.
    pub fn in_sync_urls(&self) -> Vec<String> {
        lock(&self.peers)
            .iter()
            .filter(|p| p.reachable && p.in_sync)
            .map(|p| p.url.clone())
            .collect()
    }

    pub(super) fn record_success(
        &self,
        url: &str,
        info: PeerInfo,
        clock_offset_ms: i64,
        own_name: &str,
    ) -> Contact {
        self.with_peer(url, |peer| {
            let returned = !peer.reachable && peer.last_seen.is_some();
            if !peer.reachable {
                info!("peer {url} ({}) is reachable", info.name);
                if info.name == own_name {
                    warn!("peer {url} uses our node name; give every node its own node.name");
                }
            }
            peer.reachable = true;
            peer.last_seen = Some(Instant::now());
            peer.last_error = None;
            peer.info = Some(info);
            peer.clock_offset_ms = clock_offset_ms;
            Contact {
                needs_sync: !peer.in_sync,
                returned,
            }
        })
        .unwrap_or(Contact {
            needs_sync: false,
            returned: false,
        })
    }

    /// Returns the peer's name if it was reachable until now.
    pub(super) fn record_failure(&self, url: &str, error: String) -> Option<String> {
        self.with_peer(url, |peer| {
            let lost = peer.reachable;
            if lost {
                warn!("peer {url} became unreachable: {error}");
            }
            peer.reachable = false;
            peer.in_sync = false;
            peer.last_error = Some(error);
            lost.then(|| peer.name().unwrap_or(url).to_string())
        })
        .flatten()
    }

    pub(super) fn mark_out_of_sync(&self, url: &str, error: String) {
        self.with_peer(url, |peer| {
            peer.in_sync = false;
            peer.last_error = Some(error);
        });
    }

    pub(super) fn mark_in_sync(&self, url: &str) {
        self.with_peer(url, |peer| peer.in_sync = true);
    }

    /// Returns whether this node serves now if that changed.
    pub(super) fn update_serving(&self, node: &NodeConfig) -> Option<bool> {
        let grace = Duration::from_secs(node.failover_secs);
        let serving = {
            let peers = lock(&self.peers);
            let alive: Vec<AlivePeer> = peers
                .iter()
                .filter(|p| p.seen_within(grace))
                .filter_map(|p| p.info.as_ref())
                .filter(|i| i.dhcp)
                .map(|i| AlivePeer {
                    name: &i.name,
                    role: i.role,
                })
                .collect();
            should_serve(node.role, &node.name, &alive, self.started.elapsed(), grace)
        };
        let was_serving = self.serving.swap(serving, Ordering::Relaxed);
        let first = !self.decided.swap(true, Ordering::Relaxed);
        match (was_serving, serving) {
            (false, true) => info!("DHCP: now serving clients ({:?})", node.role),
            (true, false) => info!("DHCP: standing by ({:?})", node.role),
            _ => return None,
        }
        (!first).then_some(serving)
    }

    fn with_peer<T>(&self, url: &str, update: impl FnOnce(&mut Peer) -> T) -> Option<T> {
        lock(&self.peers)
            .iter_mut()
            .find(|p| p.url == url)
            .map(update)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Meta;

    fn info(name: &str) -> PeerInfo {
        PeerInfo {
            name: name.into(),
            role: Role::Standby,
            serving: false,
            dhcp: true,
            config_meta: Meta::default(),
            peers: Vec::new(),
            time_ms: 0,
            services: ServiceAddrs::default(),
        }
    }

    #[test]
    fn candidates_skip_known_and_rejected_peers() {
        let ha = HaState::new(&["https://dhcp2.lan:8067".into()]);
        ha.record_success("https://dhcp2.lan:8067", info("dhcp2"), 0, "dhcp1");

        ha.note_caller("https://192.168.1.3:8067".into(), "dhcp2");
        ha.note_caller("https://192.168.1.4:8067".into(), "dhcp3");
        ha.add_candidate("https://dhcp2.lan:8067".into());
        ha.add_candidate("https://192.168.1.5:8067".into());
        let mut candidates = ha.take_candidates();
        candidates.sort();
        assert_eq!(
            candidates,
            ["https://192.168.1.4:8067", "https://192.168.1.5:8067"]
        );
        assert!(ha.take_candidates().is_empty());

        ha.reject("https://192.168.1.5:8067".into(), Duration::from_secs(60));
        ha.add_candidate("https://192.168.1.5:8067".into());
        assert!(ha.take_candidates().is_empty());
    }

    #[test]
    fn nodes_at_a_new_address_are_found_again() {
        let ha = HaState::new(&[]);
        ha.add_learned("https://192.168.1.3:8067", info("dhcp2"));
        assert!(ha.knows_node("dhcp2"));
        ha.record_failure("https://192.168.1.3:8067", "timeout".into());
        assert!(!ha.knows_node("dhcp2"));
    }

    #[test]
    fn nodes_prefer_their_reachable_address() {
        let ha = HaState::new(&[]);
        ha.add_learned("https://192.168.1.3:8067", info("dhcp2"));
        ha.add_learned("https://192.168.1.4:8067", info("dhcp2"));
        ha.record_failure("https://192.168.1.3:8067", "timeout".into());
        let nodes = ha.nodes();
        assert_eq!(nodes.len(), 1);
        assert!(nodes[0].reachable);
    }

    #[test]
    fn learned_peers_survive_config_changes() {
        let ha = HaState::new(&["https://a:8067".into()]);
        ha.add_learned("https://b:8067", info("b"));
        ha.set_configured(&["https://c:8067".into()]);
        let mut urls = ha.urls();
        urls.sort();
        assert_eq!(urls, ["https://b:8067", "https://c:8067"]);
    }
}
