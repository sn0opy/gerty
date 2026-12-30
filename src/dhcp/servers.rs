use std::net::{IpAddr, Ipv4Addr, SocketAddr};

use ipnet::Ipv4Net;
use schemars::JsonSchema;
use serde::Serialize;

use crate::config::{DNS_PORT, NodeConfig};
use crate::ha::{HaState, KnownNode, ServiceAddrs};

const NTP_PORT: u16 = 123;
/// Keeps the option short, whatever peers report.
const MAX_OFFERED: usize = 8;

#[derive(Clone, Copy, Debug)]
pub enum Service {
    Dns,
    Ntp,
}

impl Service {
    /// DHCP options carry bare addresses, so clients always use this port.
    pub fn port(self) -> u16 {
        match self {
            Self::Dns => DNS_PORT,
            Self::Ntp => NTP_PORT,
        }
    }

    pub fn enabled(self, node: &NodeConfig) -> bool {
        match self {
            Self::Dns => node.dns_enabled(),
            Self::Ntp => node.ntp_enabled(),
        }
    }

    fn addrs(self, services: &ServiceAddrs) -> &[SocketAddr] {
        match self {
            Self::Dns => &services.dns,
            Self::Ntp => &services.ntp,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Verdict {
    Offered,
    Off,
    Unreachable,
    Ipv6,
    OtherSubnet,
    OtherPort,
    Duplicate,
    OverLimit,
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct Candidate {
    pub node: String,
    pub addr: Option<SocketAddr>,
    pub verdict: Verdict,
}

/// The nodes of the cluster, the one answering DHCP first.
pub struct Cluster {
    nodes: Vec<KnownNode>,
}

impl Cluster {
    pub fn answered_by_self(node: &NodeConfig, ha: &HaState, server_ip: Ipv4Addr) -> Self {
        let own = own_node(node, true, ServiceAddrs::of(node, &[server_ip]));
        Self::ordered(own, ha.nodes(), &node.name)
    }

    /// For a reply from whichever node serves DHCP now, as far as this node knows.
    pub fn answered_now(node: &NodeConfig, ha: &HaState) -> Self {
        let serving = ha.serving();
        let own = own_node(node, serving, ServiceAddrs::of_host(node));
        let peers = ha.nodes();
        let answering = match peers.iter().find(|p| p.serving && p.name != node.name) {
            Some(peer) if !serving => peer.name.clone(),
            _ => node.name.clone(),
        };
        Self::ordered(own, peers, &answering)
    }

    fn ordered(own: KnownNode, peers: Vec<KnownNode>, answering: &str) -> Self {
        let mut nodes: Vec<KnownNode> = peers.into_iter().filter(|p| p.name != own.name).collect();
        nodes.push(own);
        nodes.sort_by(|a, b| (a.name != answering, &a.name).cmp(&(b.name != answering, &b.name)));
        Self { nodes }
    }

    pub fn answering(&self) -> &KnownNode {
        &self.nodes[0]
    }

    pub fn answering_serves(&self, service: Service) -> bool {
        !service.addrs(&self.answering().services).is_empty()
    }

    /// The answering node's own address in `cidr`, as an empty server list makes it offer.
    pub fn answering_addr(&self, service: Service, cidr: Ipv4Net) -> Option<Ipv4Addr> {
        service
            .addrs(&self.answering().services)
            .iter()
            .find_map(|addr| ipv4(addr).filter(|ip| cidr.contains(ip)))
    }

    pub fn offered(&self, service: Service, cidr: Ipv4Net) -> Vec<Ipv4Addr> {
        self.judge(service, cidr)
            .filter(|(_, _, verdict)| *verdict == Verdict::Offered)
            .filter_map(|(_, addr, _)| addr.as_ref().and_then(ipv4))
            .collect()
    }

    /// Every address of every node, the offered ones first.
    pub fn candidates(&self, service: Service, cidr: Ipv4Net) -> Vec<Candidate> {
        let mut candidates: Vec<Candidate> = self
            .judge(service, cidr)
            .map(|(node, addr, verdict)| Candidate {
                node: node.name.clone(),
                addr,
                verdict,
            })
            .collect();
        candidates.sort_by_key(|c| c.verdict != Verdict::Offered);
        candidates
    }

    fn judge(
        &self,
        service: Service,
        cidr: Ipv4Net,
    ) -> impl Iterator<Item = (&KnownNode, Option<SocketAddr>, Verdict)> {
        let mut offered = Vec::new();
        self.nodes.iter().flat_map(move |node| {
            let addrs = service.addrs(&node.services);
            if addrs.is_empty() {
                return vec![(node, None, Verdict::Off)];
            }
            addrs
                .iter()
                .map(|&addr| {
                    let verdict = verdict(node, addr, service, cidr, &offered);
                    if verdict == Verdict::Offered {
                        offered.extend(ipv4(&addr));
                    }
                    (node, Some(addr), verdict)
                })
                .collect()
        })
    }
}

fn own_node(node: &NodeConfig, serving: bool, services: ServiceAddrs) -> KnownNode {
    KnownNode {
        name: node.name.clone(),
        reachable: true,
        serving,
        services,
    }
}

fn verdict(
    node: &KnownNode,
    addr: SocketAddr,
    service: Service,
    cidr: Ipv4Net,
    offered: &[Ipv4Addr],
) -> Verdict {
    if !node.reachable {
        return Verdict::Unreachable;
    }
    let Some(ip) = ipv4(&addr) else {
        return Verdict::Ipv6;
    };
    if !cidr.contains(&ip) {
        Verdict::OtherSubnet
    } else if addr.port() != service.port() {
        Verdict::OtherPort
    } else if offered.contains(&ip) {
        Verdict::Duplicate
    } else if offered.len() >= MAX_OFFERED {
        Verdict::OverLimit
    } else {
        Verdict::Offered
    }
}

fn ipv4(addr: &SocketAddr) -> Option<Ipv4Addr> {
    match addr.ip().to_canonical() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(name: &str, reachable: bool, dns: &[&str]) -> KnownNode {
        KnownNode {
            name: name.into(),
            reachable,
            serving: false,
            services: ServiceAddrs {
                dns: dns.iter().map(|a| a.parse().unwrap()).collect(),
                ntp: Vec::new(),
            },
        }
    }

    fn cluster() -> Cluster {
        Cluster::ordered(
            node("dhcp2", true, &["192.168.1.3:53"]),
            vec![
                node(
                    "dhcp1",
                    true,
                    &["192.168.1.2:53", "10.0.0.2:53", "[fd00::2]:53"],
                ),
                node("dhcp3", true, &["192.168.1.4:5353", "192.168.1.3:53"]),
                node("dhcp4", false, &["192.168.1.5:53"]),
            ],
            "dhcp2",
        )
    }

    fn net() -> Ipv4Net {
        "192.168.1.0/24".parse().unwrap()
    }

    #[test]
    fn answering_node_comes_first_and_the_rest_by_name() {
        let ips: Vec<String> = cluster()
            .offered(Service::Dns, net())
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(ips, ["192.168.1.3", "192.168.1.2"]);
    }

    #[test]
    fn every_address_left_out_says_why() {
        let verdicts: Vec<(String, Verdict)> = cluster()
            .candidates(Service::Dns, net())
            .into_iter()
            .map(|c| (c.node, c.verdict))
            .collect();
        let expect = [
            ("dhcp2", Verdict::Offered),
            ("dhcp1", Verdict::Offered),
            ("dhcp1", Verdict::OtherSubnet),
            ("dhcp1", Verdict::Ipv6),
            ("dhcp3", Verdict::OtherPort),
            ("dhcp3", Verdict::Duplicate),
            ("dhcp4", Verdict::Unreachable),
        ]
        .map(|(n, v)| (n.to_string(), v));
        assert_eq!(verdicts, expect);
        let ntp = cluster().candidates(Service::Ntp, net());
        assert!(ntp.iter().all(|c| c.verdict == Verdict::Off));
    }

    #[test]
    fn offers_are_capped() {
        let many: Vec<String> = (1..=MAX_OFFERED + 2)
            .map(|i| format!("192.168.1.{i}:53"))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let cluster = Cluster::ordered(node("dhcp1", true, &many), Vec::new(), "dhcp1");
        assert_eq!(cluster.offered(Service::Dns, net()).len(), MAX_OFFERED);
    }

    #[test]
    fn answering_addr_is_the_one_in_the_subnet() {
        let cluster = Cluster::ordered(
            node("dhcp1", true, &["10.0.0.2:53", "192.168.1.2:5353"]),
            Vec::new(),
            "dhcp1",
        );
        assert_eq!(
            cluster.answering_addr(Service::Dns, net()),
            Some(Ipv4Addr::new(192, 168, 1, 2))
        );
        assert_eq!(cluster.answering_addr(Service::Ntp, net()), None);
    }
}
