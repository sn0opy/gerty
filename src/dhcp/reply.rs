use std::net::{Ipv4Addr, SocketAddr};

use dhcproto::v4::{DhcpOption, DhcpOptions, Message, MessageType, Opcode, OptionCode};

use super::servers::{Cluster, Service};
use crate::config::{Config, Servers, Subnet};
use crate::ha::HaState;

pub const SERVER_PORT: u16 = 67;
pub const CLIENT_PORT: u16 = 68;

const ECHOED_OPTIONS: [OptionCode; 2] = [
    OptionCode::ClientIdentifier,
    OptionCode::RelayAgentInformation,
];

pub struct ReplyContext<'a> {
    pub config: &'a Config,
    pub subnet: &'a Subnet,
    pub server_ip: Ipv4Addr,
    pub ha: &'a HaState,
}

pub struct Grant<'a> {
    pub ip: Ipv4Addr,
    pub lease_secs: u32,
    pub hostname: Option<&'a str>,
}

pub fn offer(ctx: &ReplyContext, req: &Message, grant: Grant) -> Message {
    configured(ctx, req, MessageType::Offer, Some(grant))
}

pub fn ack(ctx: &ReplyContext, req: &Message, grant: Grant) -> Message {
    configured(ctx, req, MessageType::Ack, Some(grant))
}

pub fn inform_ack(ctx: &ReplyContext, req: &Message) -> Message {
    configured(ctx, req, MessageType::Ack, None)
}

pub fn nak(ctx: &ReplyContext, req: &Message) -> Message {
    let mut reply = skeleton(ctx, req, MessageType::Nak, Ipv4Addr::UNSPECIFIED);
    // RFC 2131 4.3.2: the relay must broadcast a NAK, the client may have moved networks.
    if !req.giaddr().is_unspecified() {
        reply.set_flags(req.flags().set_broadcast());
    }
    reply
        .opts_mut()
        .insert(DhcpOption::Message("address not available".into()));
    reply
}

fn configured(
    ctx: &ReplyContext,
    req: &Message,
    msg_type: MessageType,
    grant: Option<Grant>,
) -> Message {
    let yiaddr = grant.as_ref().map_or(Ipv4Addr::UNSPECIFIED, |g| g.ip);
    let mut reply = skeleton(ctx, req, msg_type, yiaddr);
    if msg_type == MessageType::Ack {
        reply.set_ciaddr(req.ciaddr());
    }
    let opts = reply.opts_mut();
    if let Some(grant) = grant {
        insert_lease_options(opts, &grant);
    }
    insert_network_options(opts, ctx);
    reply
}

fn skeleton(ctx: &ReplyContext, req: &Message, msg_type: MessageType, yiaddr: Ipv4Addr) -> Message {
    let unspecified = Ipv4Addr::UNSPECIFIED;
    let mut reply = Message::new_with_id(
        req.xid(),
        unspecified,
        yiaddr,
        unspecified,
        req.giaddr(),
        req.chaddr(),
    );
    reply
        .set_opcode(Opcode::BootReply)
        .set_htype(req.htype())
        .set_flags(req.flags());
    let opts = reply.opts_mut();
    opts.insert(DhcpOption::MessageType(msg_type));
    opts.insert(DhcpOption::ServerIdentifier(ctx.server_ip));
    for code in ECHOED_OPTIONS {
        if let Some(opt) = req.opts().get(code) {
            opts.insert(opt.clone());
        }
    }
    reply
}

fn insert_lease_options(opts: &mut DhcpOptions, grant: &Grant) {
    opts.insert(DhcpOption::AddressLeaseTime(grant.lease_secs));
    opts.insert(DhcpOption::Renewal(grant.lease_secs / 2));
    opts.insert(DhcpOption::Rebinding(grant.lease_secs / 8 * 7));
    if let Some(hostname) = grant.hostname {
        opts.insert(DhcpOption::Hostname(hostname.to_string()));
    }
}

fn insert_network_options(opts: &mut DhcpOptions, ctx: &ReplyContext) {
    let subnet = ctx.subnet;
    opts.insert(DhcpOption::SubnetMask(subnet.cidr.netmask()));
    opts.insert(DhcpOption::BroadcastAddr(subnet.cidr.broadcast()));
    if !subnet.routers.is_empty() {
        opts.insert(DhcpOption::Router(subnet.routers.clone()));
    }
    let cluster = [&subnet.dns_servers, &subnet.ntp_servers]
        .contains(&&Servers::Cluster)
        .then(|| Cluster::answered_by_self(&ctx.config.node, ctx.ha, ctx.server_ip));
    let dns = servers(ctx, cluster.as_ref(), &subnet.dns_servers, Service::Dns);
    if !dns.is_empty() {
        opts.insert(DhcpOption::DomainNameServer(dns));
    }
    let ntp = servers(ctx, cluster.as_ref(), &subnet.ntp_servers, Service::Ntp);
    if !ntp.is_empty() {
        opts.insert(DhcpOption::NtpServers(ntp));
    }
    let domain = subnet
        .domain
        .as_ref()
        .unwrap_or(&ctx.config.shared.dns.domain);
    opts.insert(DhcpOption::DomainName(domain.clone()));
}

fn servers(
    ctx: &ReplyContext,
    cluster: Option<&Cluster>,
    configured: &Servers,
    service: Service,
) -> Vec<Ipv4Addr> {
    let chosen = match configured {
        Servers::Listed(ips) => ips.clone(),
        Servers::Cluster => cluster.map_or_else(Vec::new, |c| c.offered(service, ctx.subnet.cidr)),
    };
    if !chosen.is_empty() {
        chosen
    } else if service.enabled(&ctx.config.node) {
        vec![ctx.server_ip]
    } else {
        Vec::new()
    }
}

/// RFC 2131 4.1, with the relay's source port honoured as in RFC 8357.
/// Clients without an address get broadcasts: unicasting to them would need ARP injection.
pub fn destination(req: &Message, reply: &Message, src: SocketAddr) -> SocketAddr {
    let giaddr = req.giaddr();
    if !giaddr.is_unspecified() {
        let port = if src.ip() == giaddr {
            src.port()
        } else {
            SERVER_PORT
        };
        return SocketAddr::from((giaddr, port));
    }
    let is_nak = reply.opts().msg_type() == Some(MessageType::Nak);
    let ciaddr = req.ciaddr();
    let to_ciaddr = reply.yiaddr() == ciaddr || reply.yiaddr().is_unspecified();
    if !is_nak && !ciaddr.is_unspecified() && to_ciaddr {
        return SocketAddr::from((ciaddr, CLIENT_PORT));
    }
    SocketAddr::from((Ipv4Addr::BROADCAST, CLIENT_PORT))
}
