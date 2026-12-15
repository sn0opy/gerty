use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::Hash;
use std::net::Ipv4Addr;

use super::Lease;
use crate::mac::MacAddr;

type Index<K> = HashMap<K, BTreeSet<Ipv4Addr>>;

/// All lease records keyed by IP, with secondary indexes for client and hostname lookups.
#[derive(Default)]
pub struct LeaseTable {
    by_ip: BTreeMap<Ipv4Addr, Lease>,
    by_mac: Index<MacAddr>,
    by_client_id: Index<String>,
    by_hostname: Index<String>,
}

impl LeaseTable {
    pub fn get(&self, ip: Ipv4Addr) -> Option<&Lease> {
        self.by_ip.get(&ip)
    }

    pub fn len(&self) -> usize {
        self.by_ip.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_ip.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Lease> {
        self.by_ip.values()
    }

    pub fn of_client(&self, mac: MacAddr, client_id: Option<&str>) -> Vec<&Lease> {
        let by_id = client_id.and_then(|id| self.by_client_id.get(id));
        let by_mac = self.by_mac.get(&mac);
        let candidates: BTreeSet<&Ipv4Addr> = by_id.into_iter().chain(by_mac).flatten().collect();
        candidates
            .into_iter()
            .filter_map(|ip| self.by_ip.get(ip))
            .filter(|lease| lease.belongs_to(mac, client_id))
            .collect()
    }

    pub fn with_mac(&self, mac: MacAddr) -> impl Iterator<Item = &Lease> {
        self.by_mac
            .get(&mac)
            .into_iter()
            .flatten()
            .filter_map(|ip| self.by_ip.get(ip))
    }

    pub fn with_hostname(&self, hostname: &str) -> impl Iterator<Item = &Lease> {
        self.by_hostname
            .get(hostname)
            .into_iter()
            .flatten()
            .filter_map(|ip| self.by_ip.get(ip))
    }

    pub(super) fn insert(&mut self, lease: Lease) {
        self.remove(lease.ip);
        add_to(&mut self.by_mac, lease.mac, lease.ip);
        if let Some(id) = &lease.client_id {
            add_to(&mut self.by_client_id, id.clone(), lease.ip);
        }
        if let Some(hostname) = &lease.hostname {
            add_to(&mut self.by_hostname, hostname.clone(), lease.ip);
        }
        self.by_ip.insert(lease.ip, lease);
    }

    pub(super) fn remove(&mut self, ip: Ipv4Addr) -> Option<Lease> {
        let lease = self.by_ip.remove(&ip)?;
        remove_from(&mut self.by_mac, &lease.mac, ip);
        if let Some(id) = &lease.client_id {
            remove_from(&mut self.by_client_id, id, ip);
        }
        if let Some(hostname) = &lease.hostname {
            remove_from(&mut self.by_hostname, hostname, ip);
        }
        Some(lease)
    }

    pub(super) fn expired_before(&self, cutoff: u64) -> Vec<Ipv4Addr> {
        self.iter()
            .filter(|l| l.expires_at < cutoff)
            .map(|l| l.ip)
            .collect()
    }
}

fn add_to<K: Hash + Eq>(index: &mut Index<K>, key: K, ip: Ipv4Addr) {
    index.entry(key).or_default().insert(ip);
}

fn remove_from<K, Q>(index: &mut Index<K>, key: &Q, ip: Ipv4Addr)
where
    K: Hash + Eq + std::borrow::Borrow<Q>,
    Q: Hash + Eq + ?Sized,
{
    if let Some(ips) = index.get_mut(key) {
        ips.remove(&ip);
        if ips.is_empty() {
            index.remove(key);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::leases::LeaseState;

    fn lease(ip: [u8; 4], mac: u8, hostname: Option<&str>) -> Lease {
        Lease {
            ip: Ipv4Addr::from(ip),
            mac: MacAddr([0, 0, 0, 0, 0, mac]),
            client_id: None,
            hostname: hostname.map(String::from),
            state: LeaseState::Active,
            expires_at: 1000,
            updated_at_ms: 1,
            updated_by: "a".into(),
        }
    }

    #[test]
    fn indexes_follow_replacements() {
        let mut table = LeaseTable::default();
        table.insert(lease([10, 0, 0, 5], 1, Some("pc")));
        table.insert(lease([10, 0, 0, 6], 1, None));
        assert_eq!(table.of_client(MacAddr([0, 0, 0, 0, 0, 1]), None).len(), 2);
        assert_eq!(table.with_hostname("pc").count(), 1);

        table.insert(lease([10, 0, 0, 5], 2, Some("laptop")));
        assert_eq!(table.of_client(MacAddr([0, 0, 0, 0, 0, 1]), None).len(), 1);
        assert_eq!(table.with_hostname("pc").count(), 0);
        assert_eq!(table.with_hostname("laptop").count(), 1);

        table.remove(Ipv4Addr::new(10, 0, 0, 5));
        assert!(table.by_hostname.is_empty());
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn client_id_takes_precedence_over_mac() {
        let mut table = LeaseTable::default();
        let mut with_id = lease([10, 0, 0, 5], 1, None);
        with_id.client_id = Some("01ab".into());
        table.insert(with_id);

        let mac = MacAddr([0, 0, 0, 0, 0, 1]);
        assert_eq!(table.of_client(mac, Some("01ab")).len(), 1);
        assert_eq!(table.of_client(mac, Some("ffff")).len(), 0);
        assert_eq!(table.of_client(mac, None).len(), 1);
    }
}
