use std::net::Ipv4Addr;
use std::sync::Arc;

use dhcproto::v4::{DhcpOption, Message, MessageType, OptionCode};
use ipnet::Ipv4Net;
use tracing::{debug, info, warn};

use super::allocator::Allocator;
use super::client::Client;
use super::hostname;
use super::reply::{self, Grant, ReplyContext};
use crate::config::{Config, Subnet};
use crate::leases::{Lease, LeaseState, LeaseTable};
use crate::notify::Notice;
use crate::state::AppState;
use crate::util::now_secs;

const DECLINE_HOLD_SECS: u64 = 3600;
/// Client identities one hardware address may hold at once (dual boot, VMs sharing a NIC).
/// Beyond that it is most likely one device inventing identities to drain the pool.
const MAX_IDS_PER_MAC: usize = 4;
/// Addresses one hardware address may hold back by declining. Without a limit, one host that
/// declines every offer takes the whole pool out of service for an hour.
const MAX_DECLINES_PER_MAC: usize = 4;

/// `iface_addrs` are the addresses of the receiving interface.
pub fn handle(state: &AppState, iface_addrs: &[Ipv4Net], req: &Message) -> Option<Message> {
    let kind = req.opts().msg_type()?;
    state.dhcp.messages.count(kind);
    let reply = respond(state, iface_addrs, req, kind)?;
    state.dhcp.messages.count(reply.opts().msg_type()?);
    Some(reply)
}

fn respond(
    state: &AppState,
    iface_addrs: &[Ipv4Net],
    req: &Message,
    kind: MessageType,
) -> Option<Message> {
    let exchange = Exchange::new(state, iface_addrs, req)?;
    match kind {
        MessageType::Discover => exchange.discover(),
        MessageType::Request => exchange.request(),
        MessageType::Decline => exchange.decline(),
        MessageType::Release => exchange.release(),
        MessageType::Inform if exchange.subnet().cidr.contains(&req.ciaddr()) => {
            Some(reply::inform_ack(&exchange.reply_context(), req))
        }
        other => {
            debug!("ignoring DHCP {other:?} from {}", exchange.client.mac);
            None
        }
    }
}

struct Exchange<'a> {
    state: &'a AppState,
    req: &'a Message,
    config: Arc<Config>,
    subnet_index: usize,
    server_ip: Ipv4Addr,
    client: Client,
    now: u64,
}

impl<'a> Exchange<'a> {
    fn new(state: &'a AppState, iface_addrs: &[Ipv4Net], req: &'a Message) -> Option<Self> {
        let client = Client::from_request(req)?;
        let config = state.config();
        let (subnet_index, server_ip) = select_subnet(&config, iface_addrs, req.giaddr())?;
        Some(Self {
            state,
            req,
            config,
            subnet_index,
            server_ip,
            client,
            now: now_secs(),
        })
    }

    fn discover(&self) -> Option<Message> {
        let (ip, hostname) = {
            let leases = self.state.leases.read();
            if self.has_too_many_ids(&leases) {
                warn!(
                    "{} uses too many client identities; not offering",
                    self.client.mac
                );
                return None;
            }
            let ip = self
                .allocator(&leases)
                .select(&self.client, self.requested_ip());
            (ip, self.hostname(&leases))
        };
        let Some(ip) = ip else {
            let subnet = self.subnet().cidr;
            warn!("no free address in {subnet} for {}", self.client.mac);
            self.state.notify(Notice::pool_exhausted(subnet));
            return None;
        };
        self.state
            .dhcp
            .offers
            .hold(ip, self.client.key(), self.client.mac, self.now);
        debug!("offering {ip} to {}", self.client.mac);
        Some(reply::offer(
            &self.reply_context(),
            self.req,
            self.grant(ip, hostname.as_deref()),
        ))
    }

    fn request(&self) -> Option<Message> {
        if self.chose_other_server() {
            self.state.dhcp.offers.withdraw(self.client.key());
            return None;
        }
        let ip = self.requested_ip().or_else(|| self.ciaddr())?;
        let (superseded, hostname) = {
            let leases = self.state.leases.read();
            if !self.allocator(&leases).may_request(ip, &self.client)
                || self.has_too_many_ids(&leases)
            {
                info!("NAK {ip} for {}", self.client.mac);
                return Some(reply::nak(&self.reply_context(), self.req));
            }
            (
                self.other_active_leases(&leases, ip),
                self.hostname(&leases),
            )
        };
        for lease in superseded {
            self.state.commit_lease(lease.released(self.now));
        }

        let grant = self.grant(ip, hostname.as_deref());
        let expires_at = self.now + u64::from(grant.lease_secs);
        self.state
            .commit_lease(self.new_lease(ip, LeaseState::Active, grant.hostname, expires_at));
        self.state.dhcp.offers.withdraw(self.client.key());
        info!(
            "ACK {ip} to {} ({}) for {}s",
            self.client.mac,
            hostname.as_deref().unwrap_or("-"),
            grant.lease_secs
        );
        Some(reply::ack(&self.reply_context(), self.req, grant))
    }

    fn decline(&self) -> Option<Message> {
        let ip = self.requested_ip()?;
        // Only an address this client was offered or holds; anything else would let any host
        // take addresses out of the pool.
        let offered = self
            .state
            .dhcp
            .offers
            .offered_to(self.client.key(), self.now)
            == Some(ip);
        let leased = self
            .state
            .leases
            .get(ip)
            .is_some_and(|lease| lease.is_active(self.now) && self.client.owns(&lease));
        if !(offered || leased) || !self.subnet().cidr.contains(&ip) {
            return None;
        }
        if self.declined_by_mac() >= MAX_DECLINES_PER_MAC {
            warn!(
                "{} declined {ip}, but already holds back too many addresses; ignoring",
                self.client.mac
            );
            return None;
        }
        warn!(
            "{} declined {ip}; address is in use by another host",
            self.client.mac
        );
        self.state
            .notify(Notice::address_conflict(ip, self.client.mac));
        let hold_until = self.now + DECLINE_HOLD_SECS;
        self.state
            .commit_lease(self.new_lease(ip, LeaseState::Declined, None, hold_until));
        self.state.dhcp.offers.withdraw(self.client.key());
        None
    }

    fn release(&self) -> Option<Message> {
        let ip = self.req.ciaddr();
        let lease = self.state.leases.get(ip)?;
        if lease.is_active(self.now) && self.client.owns(&lease) {
            info!("{} released {ip}", self.client.mac);
            self.state.commit_lease(lease.released(self.now));
        }
        None
    }

    fn chose_other_server(&self) -> bool {
        matches!(
            self.req.opts().get(OptionCode::ServerIdentifier),
            Some(DhcpOption::ServerIdentifier(id)) if *id != self.server_ip
        )
    }

    fn other_active_leases(&self, leases: &LeaseTable, keep: Ipv4Addr) -> Vec<Lease> {
        leases
            .of_client(self.client.mac, self.client.client_id.as_deref())
            .into_iter()
            .filter(|lease| lease.ip != keep && lease.is_active(self.now))
            .filter(|lease| self.subnet().cidr.contains(&lease.ip))
            .cloned()
            .collect()
    }

    fn new_lease(
        &self,
        ip: Ipv4Addr,
        state: LeaseState,
        hostname: Option<&str>,
        expires_at: u64,
    ) -> Lease {
        Lease {
            ip,
            mac: self.client.mac,
            client_id: self.client.client_id.clone(),
            hostname: hostname.map(String::from),
            state,
            expires_at,
            updated_at_ms: 0,
            updated_by: String::new(),
        }
    }

    fn grant<'h>(&self, ip: Ipv4Addr, hostname: Option<&'h str>) -> Grant<'h> {
        Grant {
            ip,
            lease_secs: self
                .subnet()
                .lease_secs
                .unwrap_or(self.config.shared.dhcp.lease_secs),
            hostname,
        }
    }

    fn hostname(&self, leases: &LeaseTable) -> Option<String> {
        let nodes = self.state.ha.node_names();
        hostname::for_client(&self.config, &nodes, leases, &self.client, self.now)
    }

    fn has_too_many_ids(&self, leases: &LeaseTable) -> bool {
        let leased = leases
            .with_mac(self.client.mac)
            .filter(|lease| lease.is_active(self.now) && !self.client.owns(lease))
            .count();
        let offered =
            self.state
                .dhcp
                .offers
                .held_for_other_ids(self.client.key(), self.client.mac, self.now);
        leased + offered >= MAX_IDS_PER_MAC
    }

    fn declined_by_mac(&self) -> usize {
        self.state
            .leases
            .read()
            .with_mac(self.client.mac)
            .filter(|lease| lease.state == LeaseState::Declined && lease.blocks_address(self.now))
            .count()
    }

    fn requested_ip(&self) -> Option<Ipv4Addr> {
        match self.req.opts().get(OptionCode::RequestedIpAddress) {
            Some(DhcpOption::RequestedIpAddress(ip)) => Some(*ip),
            _ => None,
        }
    }

    fn ciaddr(&self) -> Option<Ipv4Addr> {
        Some(self.req.ciaddr()).filter(|ip| !ip.is_unspecified())
    }

    fn subnet(&self) -> &Subnet {
        &self.config.shared.dhcp.subnets[self.subnet_index]
    }

    fn reply_context(&self) -> ReplyContext<'_> {
        ReplyContext {
            config: &self.config,
            subnet: self.subnet(),
            server_ip: self.server_ip,
            ha: &self.state.ha,
        }
    }

    fn allocator<'t>(&'t self, leases: &'t LeaseTable) -> Allocator<'t> {
        Allocator {
            dhcp: &self.config.shared.dhcp,
            subnet: self.subnet(),
            server_ip: self.server_ip,
            leases,
            runtime: &self.state.dhcp,
            now: self.now,
        }
    }
}

/// Relayed requests are matched by giaddr, direct ones by the receiving interface's address.
fn select_subnet(
    config: &Config,
    iface_addrs: &[Ipv4Net],
    giaddr: Ipv4Addr,
) -> Option<(usize, Ipv4Addr)> {
    let subnets = &config.shared.dhcp.subnets;
    let index_of = |ip: Ipv4Addr| subnets.iter().position(|s| s.cidr.contains(&ip));
    if !giaddr.is_unspecified() {
        return Some((index_of(giaddr)?, iface_addrs.first()?.addr()));
    }
    iface_addrs
        .iter()
        .find_map(|a| Some((index_of(a.addr())?, a.addr())))
}
