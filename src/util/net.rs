use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use ipnet::Ipv4Net;
use tokio::net::UdpSocket;

pub fn host_ipv4s() -> Vec<Ipv4Addr> {
    let mut ips: Vec<Ipv4Addr> = ipv4_interfaces()
        .map(|(_, net)| net.addr())
        .filter(|ip| !ip.is_loopback())
        .collect();
    ips.sort();
    ips.dedup();
    ips
}

/// `listen` with wildcard addresses replaced by `wildcard`; on Linux, `[::]` accepts IPv4 too.
pub fn concrete_addrs(listen: &[SocketAddr], wildcard: &[Ipv4Addr]) -> Vec<SocketAddr> {
    let mut addrs = Vec::new();
    for addr in listen {
        let concrete: Vec<SocketAddr> = if addr.ip().is_unspecified() {
            wildcard
                .iter()
                .map(|&ip| SocketAddr::new(ip.into(), addr.port()))
                .collect()
        } else {
            vec![*addr]
        };
        for addr in concrete {
            if !addrs.contains(&addr) {
                addrs.push(addr);
            }
        }
    }
    addrs
}

pub fn ipv4_interfaces() -> impl Iterator<Item = (String, Ipv4Net)> {
    nix::ifaddrs::getifaddrs()
        .into_iter()
        .flatten()
        .filter_map(|a| {
            let ip = a.address?.as_sockaddr_in()?.ip();
            let mask = a.netmask?.as_sockaddr_in()?.ip();
            Some((a.interface_name, Ipv4Net::with_netmask(ip, mask).ok()?))
        })
}

/// IPv6 clients pick freely from their /64, so that is what counts as one client.
pub fn client_prefix(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) & u128::MAX << 64).into()),
        v4 => v4,
    }
}

/// A socket on a fresh ephemeral port that only accepts datagrams from `peer`.
pub async fn connected_udp(peer: SocketAddr) -> std::io::Result<UdpSocket> {
    let local: SocketAddr = match peer {
        SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
        SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
    };
    let socket = UdpSocket::bind(local).await?;
    socket.connect(peer).await?;
    Ok(socket)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_become_the_given_addresses() {
        let listen: Vec<SocketAddr> = ["0.0.0.0:53", "[::]:53", "10.0.0.2:5353", "[fd00::2]:53"]
            .map(|a| a.parse().unwrap())
            .into();
        let wildcard = [Ipv4Addr::new(192, 168, 1, 2), Ipv4Addr::new(10, 0, 0, 2)];
        let concrete: Vec<String> = concrete_addrs(&listen, &wildcard)
            .iter()
            .map(ToString::to_string)
            .collect();
        assert_eq!(
            concrete,
            [
                "192.168.1.2:53",
                "10.0.0.2:53",
                "10.0.0.2:5353",
                "[fd00::2]:53"
            ]
        );
    }

    #[test]
    fn ipv6_clients_are_grouped_by_prefix() {
        let a: IpAddr = "2001:db8::1".parse().unwrap();
        let b: IpAddr = "2001:db8::ffff".parse().unwrap();
        let c: IpAddr = "2001:db8:1::1".parse().unwrap();
        assert_eq!(client_prefix(a), client_prefix(b));
        assert_ne!(client_prefix(a), client_prefix(c));
        let mapped: IpAddr = "::ffff:192.0.2.7".parse().unwrap();
        assert_eq!(
            client_prefix(mapped),
            "192.0.2.7".parse::<IpAddr>().unwrap()
        );
    }
}
