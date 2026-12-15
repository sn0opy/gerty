use std::net::{Ipv4Addr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use ipnet::Ipv4Net;
use socket2::{Domain, Protocol, Socket, Type};

use crate::util::ipv4_interfaces;

const REFRESH_INTERVAL: Duration = Duration::from_secs(10);

/// The interface's IPv4 addresses, re-read periodically instead of per packet.
pub struct InterfaceAddrs {
    name: String,
    addrs: Vec<Ipv4Net>,
    refreshed: Instant,
}

impl InterfaceAddrs {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.to_string(),
            addrs: read_interface_addrs(name),
            refreshed: Instant::now(),
        }
    }

    pub fn current(&mut self) -> &[Ipv4Net] {
        if self.refreshed.elapsed() > REFRESH_INTERVAL || self.addrs.is_empty() {
            self.addrs = read_interface_addrs(&self.name);
            self.refreshed = Instant::now();
        }
        &self.addrs
    }
}

fn read_interface_addrs(name: &str) -> Vec<Ipv4Net> {
    ipv4_interfaces()
        .filter(|(interface, _)| interface == name)
        .map(|(_, net)| net)
        .collect()
}

pub fn interfaces_in(subnets: &[Ipv4Net]) -> Vec<String> {
    let mut names: Vec<String> = ipv4_interfaces()
        .filter(|(_, net)| !net.addr().is_loopback())
        .filter(|(_, net)| subnets.iter().any(|subnet| subnet.contains(&net.addr())))
        .map(|(interface, _)| interface)
        .collect();
    names.sort();
    names.dedup();
    names
}

/// Bound to the wildcard address but tied to one interface, so broadcasts are
/// received and sent on the right link.
pub fn bind_udp(interface: &str, port: u16) -> Result<tokio::net::UdpSocket> {
    let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    socket.set_reuse_address(true)?;
    socket.set_broadcast(true)?;
    socket
        .bind_device(Some(interface.as_bytes()))
        .with_context(|| format!("binding to device {interface} (needs CAP_NET_RAW)"))?;
    socket.set_nonblocking(true)?;
    let addr = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    socket
        .bind(&addr.into())
        .with_context(|| format!("binding {addr} on {interface}"))?;
    Ok(tokio::net::UdpSocket::from_std(socket.into())?)
}
