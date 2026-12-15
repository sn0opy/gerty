use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::{Mutex, MutexGuard};

use super::client::ClientKey;
use crate::mac::MacAddr;
use crate::util::lock;

const OFFER_HOLD_SECS: u64 = 60;

struct Offer {
    client: ClientKey,
    mac: MacAddr,
    expires_at: u64,
}

#[derive(Default)]
pub struct OfferTable {
    by_ip: HashMap<Ipv4Addr, Offer>,
    by_client: HashMap<ClientKey, Ipv4Addr>,
    by_mac: HashMap<MacAddr, Vec<Ipv4Addr>>,
}

impl OfferTable {
    fn withdraw(&mut self, client: &ClientKey) {
        if let Some(ip) = self.by_client.get(client).copied() {
            self.remove(ip);
        }
    }

    fn remove(&mut self, ip: Ipv4Addr) -> Option<Offer> {
        let offer = self.by_ip.remove(&ip)?;
        self.by_client.remove(&offer.client);
        if let Some(ips) = self.by_mac.get_mut(&offer.mac) {
            ips.retain(|held| *held != ip);
            if ips.is_empty() {
                self.by_mac.remove(&offer.mac);
            }
        }
        Some(offer)
    }

    pub fn is_held_for_other(&self, ip: Ipv4Addr, client: &ClientKey, now: u64) -> bool {
        self.by_ip
            .get(&ip)
            .is_some_and(|offer| offer.expires_at > now && offer.client != *client)
    }
}

/// Addresses offered but not yet requested; kept in memory only.
#[derive(Default)]
pub struct Offers(Mutex<OfferTable>);

impl Offers {
    pub fn hold(&self, ip: Ipv4Addr, client: &ClientKey, mac: MacAddr, now: u64) {
        let mut table = lock(&self.0);
        table.withdraw(client);
        table.remove(ip);
        table.by_client.insert(client.clone(), ip);
        table.by_mac.entry(mac).or_default().push(ip);
        table.by_ip.insert(
            ip,
            Offer {
                client: client.clone(),
                mac,
                expires_at: now + OFFER_HOLD_SECS,
            },
        );
    }

    pub fn withdraw(&self, client: &ClientKey) {
        lock(&self.0).withdraw(client);
    }

    /// For checking many addresses under one lock.
    pub fn table(&self) -> MutexGuard<'_, OfferTable> {
        lock(&self.0)
    }

    pub fn offered_to(&self, client: &ClientKey, now: u64) -> Option<Ipv4Addr> {
        let table = lock(&self.0);
        let ip = *table.by_client.get(client)?;
        table
            .by_ip
            .get(&ip)
            .filter(|offer| offer.expires_at > now)
            .map(|_| ip)
    }

    pub fn held_for_other_ids(&self, client: &ClientKey, mac: MacAddr, now: u64) -> usize {
        let table = lock(&self.0);
        table.by_mac.get(&mac).map_or(0, |ips| {
            ips.iter()
                .filter(|ip| table.is_held_for_other(**ip, client, now))
                .count()
        })
    }

    pub fn purge_expired(&self, now: u64) {
        let mut table = lock(&self.0);
        let expired: Vec<Ipv4Addr> = table
            .by_ip
            .iter()
            .filter(|(_, offer)| offer.expires_at <= now)
            .map(|(ip, _)| *ip)
            .collect();
        for ip in expired {
            table.remove(ip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_offer_per_client() {
        let offers = Offers::default();
        let a = ClientKey::Mac(MacAddr([0, 0, 0, 0, 0, 1]));
        let b = ClientKey::Mac(MacAddr([0, 0, 0, 0, 0, 2]));
        let ip1 = Ipv4Addr::new(10, 0, 0, 1);
        let ip2 = Ipv4Addr::new(10, 0, 0, 2);

        let mac = MacAddr([0; 6]);
        let held = |ip, client| offers.table().is_held_for_other(ip, client, 0);

        offers.hold(ip1, &a, mac, 0);
        assert!(held(ip1, &b));
        assert!(!held(ip1, &a));
        assert_eq!(offers.held_for_other_ids(&b, mac, 0), 1);

        offers.hold(ip2, &a, mac, 0);
        assert!(!held(ip1, &b));
        assert!(held(ip2, &b));
        assert_eq!(offers.held_for_other_ids(&b, mac, 0), 1);
        assert_eq!(offers.held_for_other_ids(&a, mac, 0), 0);

        assert!(
            !offers
                .table()
                .is_held_for_other(ip2, &b, OFFER_HOLD_SECS + 1)
        );
        offers.purge_expired(OFFER_HOLD_SECS + 1);
        let table = offers.table();
        assert!(table.by_client.is_empty() && table.by_mac.is_empty());
    }
}
