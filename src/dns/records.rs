use std::net::Ipv4Addr;

use hickory_proto::rr::rdata::SOA;
use hickory_proto::rr::{Name, RData, Record};
use ipnet::{IpNet, Ipv4Net};

use crate::config::Config;
use crate::leases::LeaseTable;
use crate::util::now_secs;

const SOA_REFRESH: i32 = 3600;
const SOA_RETRY: i32 = 600;
const SOA_EXPIRE: i32 = 86_400;

/// Reservations win over dynamic leases; among leases the most recent one wins.
pub fn lookup_host(config: &Config, leases: &LeaseTable, host: &str) -> Option<Ipv4Addr> {
    if let Some(reservation) = config.shared.dhcp.reservations.by_hostname(host) {
        return Some(reservation.ip);
    }
    let now = now_secs();
    leases
        .with_hostname(host)
        .filter(|lease| lease.is_active(now))
        .max_by_key(|lease| lease.updated_at_ms)
        .map(|lease| lease.ip)
}

pub fn lookup_ptr(config: &Config, leases: &LeaseTable, ip: Ipv4Addr) -> Option<String> {
    let reserved = config
        .shared
        .dhcp
        .reservations
        .by_ip(ip)
        .and_then(|r| r.hostname.clone());
    reserved.or_else(|| {
        leases
            .get(ip)
            .filter(|lease| lease.is_active(now_secs()))
            .and_then(|lease| lease.hostname.clone())
    })
}

pub fn parse_reverse_name(name: &Name) -> Option<Ipv4Addr> {
    match name.parse_arpa_name().ok()? {
        IpNet::V4(net) if net.prefix_len() == 32 => Some(net.addr()),
        _ => None,
    }
}

pub fn reverse_zone(net: &Ipv4Net) -> Name {
    let whole_octets = usize::from(net.prefix_len() / 8).max(1);
    Name::from(net.network()).trim_to(whole_octets + 2)
}

pub fn soa(config: &Config, zone: Name) -> Record {
    let domain = &config.shared.dns.domain;
    let ttl = config.shared.dns.ttl;
    let primary_ns = Name::from_ascii(format!("{}.{domain}.", config.node.name))
        .unwrap_or_else(|_| zone.clone());
    let contact =
        Name::from_ascii(format!("hostmaster.{domain}.")).unwrap_or_else(|_| zone.clone());
    let serial = (now_secs() / 60) as u32;
    let soa = SOA::new(
        primary_ns,
        contact,
        serial,
        SOA_REFRESH,
        SOA_RETRY,
        SOA_EXPIRE,
        ttl,
    );
    Record::from_rdata(zone, ttl, RData::SOA(soa))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reverse_names() {
        let name = Name::from_ascii("10.1.168.192.in-addr.arpa.").unwrap();
        assert_eq!(
            parse_reverse_name(&name),
            Some(Ipv4Addr::new(192, 168, 1, 10))
        );
        let partial = Name::from_ascii("1.168.192.in-addr.arpa.").unwrap();
        assert_eq!(parse_reverse_name(&partial), None);
        let zone = reverse_zone(&"192.168.1.0/24".parse().unwrap());
        assert_eq!(zone.to_ascii(), "1.168.192.in-addr.arpa.");
    }
}
