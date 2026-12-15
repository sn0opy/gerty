use std::net::{IpAddr, Ipv4Addr};

use ipnet::Ipv4Net;

use crate::config::Config;

const SHARED_ADDRESS_SPACE: Ipv4Net = Ipv4Net::new_assert(Ipv4Addr::new(100, 64, 0, 0), 10);

/// Recursion, filtering and rewrites are only offered to our own networks, never to the open internet.
pub fn is_trusted(config: &Config, client: IpAddr) -> bool {
    is_private_or_local(client) || is_in_dhcp_subnet(config, client)
}

pub fn may_recurse(config: &Config, client: IpAddr) -> bool {
    let dns = &config.shared.dns;
    !(dns.upstreams.is_empty() && dns.forwards.is_empty()) && is_trusted(config, client)
}

fn is_in_dhcp_subnet(config: &Config, client: IpAddr) -> bool {
    match client.to_canonical() {
        IpAddr::V4(v4) => config.shared.dhcp.subnet_for(v4).is_some(),
        IpAddr::V6(_) => false,
    }
}

fn is_private_or_local(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            v4.is_loopback()
                || v4.is_private()
                || v4.is_link_local()
                || SHARED_ADDRESS_SPACE.contains(&v4)
        }
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_ranges() {
        for ip in [
            "10.1.2.3",
            "192.168.0.1",
            "100.64.1.1",
            "::1",
            "fd00::1",
            "::ffff:10.0.0.1",
        ] {
            assert!(is_private_or_local(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["8.8.8.8", "2001:db8::1"] {
            assert!(!is_private_or_local(ip.parse().unwrap()), "{ip}");
        }
    }
}
