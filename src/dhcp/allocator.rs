use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::Mutex;

use ipnet::Ipv4Net;

use super::DhcpRuntime;
use super::client::Client;
use crate::config::{DhcpConfig, Reservation, Subnet};
use crate::leases::{LeaseState, LeaseTable};
use crate::util::lock;

/// Where the next free-address search starts in each pool. Walking the pool
/// round-robin (like Kea's iterative allocator) keeps the search short and
/// reuses the addresses that were handed out longest ago first.
#[derive(Default)]
pub struct PoolCursors(Mutex<HashMap<Ipv4Net, Cursor>>);

#[derive(Clone, Copy)]
struct Cursor {
    next: Ipv4Addr,
    /// A full pool is not searched again before this second, so a flood of requests from
    /// made-up clients costs one scan per second instead of one per packet.
    full_until: u64,
}

impl PoolCursors {
    fn get(&self, subnet: &Subnet) -> Cursor {
        lock(&self.0)
            .get(&subnet.cidr)
            .copied()
            .filter(|cursor| subnet.in_pool(cursor.next))
            .unwrap_or(Cursor {
                next: subnet.pool_start,
                full_until: 0,
            })
    }

    fn advance_past(&self, subnet: &Subnet, ip: Ipv4Addr) {
        let next = Ipv4Addr::from(u32::from(ip).wrapping_add(1));
        let cursor = Cursor {
            next,
            full_until: 0,
        };
        lock(&self.0).insert(subnet.cidr, cursor);
    }

    /// Lease changes may free addresses.
    pub fn reopen(&self) {
        for cursor in lock(&self.0).values_mut() {
            cursor.full_until = 0;
        }
    }

    fn mark_full(&self, subnet: &Subnet, now: u64) {
        let mut cursor = self.get(subnet);
        cursor.full_until = now + 1;
        lock(&self.0).insert(subnet.cidr, cursor);
    }
}

pub struct Allocator<'a> {
    pub dhcp: &'a DhcpConfig,
    pub subnet: &'a Subnet,
    pub server_ip: Ipv4Addr,
    pub leases: &'a LeaseTable,
    pub runtime: &'a DhcpRuntime,
    pub now: u64,
}

impl Allocator<'_> {
    pub fn select(&self, client: &Client, requested: Option<Ipv4Addr>) -> Option<Ipv4Addr> {
        if let Some(reservation) = self.usable_reservation(client) {
            return Some(reservation.ip);
        }
        self.previous_address(client)
            .or_else(|| self.pending_offer(client))
            .or_else(|| requested.filter(|ip| self.is_free_pool_address(*ip, client)))
            .or_else(|| self.next_free_address(client))
    }

    pub fn may_request(&self, ip: Ipv4Addr, client: &Client) -> bool {
        match self.usable_reservation(client) {
            Some(reservation) => reservation.ip == ip,
            None => self.is_free_pool_address(ip, client),
        }
    }

    fn usable_reservation(&self, client: &Client) -> Option<&Reservation> {
        self.dhcp
            .reservations
            .by_mac(client.mac)
            .filter(|r| self.subnet.cidr.contains(&r.ip))
            .filter(|r| self.is_available(r.ip, client))
    }

    fn previous_address(&self, client: &Client) -> Option<Ipv4Addr> {
        self.leases
            .of_client(client.mac, client.client_id.as_deref())
            .into_iter()
            .filter(|lease| lease.state != LeaseState::Declined)
            .filter(|lease| self.is_free_pool_address(lease.ip, client))
            .max_by_key(|lease| lease.updated_at_ms)
            .map(|lease| lease.ip)
    }

    fn pending_offer(&self, client: &Client) -> Option<Ipv4Addr> {
        self.runtime
            .offers
            .offered_to(client.key(), self.now)
            .filter(|ip| self.is_free_pool_address(*ip, client))
    }

    fn next_free_address(&self, client: &Client) -> Option<Ipv4Addr> {
        let cursors = &self.runtime.cursors;
        let cursor = cursors.get(self.subnet);
        if self.now < cursor.full_until {
            return None;
        }
        let pool_start = u32::from(self.subnet.pool_start);
        let pool_size = self.subnet.pool_size();
        let offset = u32::from(cursor.next) - pool_start;
        let offers = self.runtime.offers.table();
        let found = (0..pool_size)
            .map(|i| Ipv4Addr::from(pool_start + (offset + i) % pool_size))
            .find(|ip| {
                self.is_open(*ip, client) && !offers.is_held_for_other(*ip, client.key(), self.now)
            });
        drop(offers);
        match found {
            Some(ip) => cursors.advance_past(self.subnet, ip),
            None => cursors.mark_full(self.subnet, self.now),
        }
        found
    }

    fn is_free_pool_address(&self, ip: Ipv4Addr, client: &Client) -> bool {
        self.subnet.in_pool(ip) && self.is_available(ip, client)
    }

    fn is_available(&self, ip: Ipv4Addr, client: &Client) -> bool {
        self.is_open(ip, client)
            && !self
                .runtime
                .offers
                .table()
                .is_held_for_other(ip, client.key(), self.now)
    }

    /// Available apart from offers to other clients.
    fn is_open(&self, ip: Ipv4Addr, client: &Client) -> bool {
        self.is_assignable(ip)
            && !self.is_reserved_for_other(ip, client)
            && !self.is_leased_to_other(ip, client)
    }

    fn is_assignable(&self, ip: Ipv4Addr) -> bool {
        self.subnet.is_host_address(ip)
            && ip != self.server_ip
            && !self.subnet.routers.contains(&ip)
    }

    fn is_reserved_for_other(&self, ip: Ipv4Addr, client: &Client) -> bool {
        self.dhcp
            .reservations
            .by_ip(ip)
            .is_some_and(|r| r.mac != client.mac)
    }

    fn is_leased_to_other(&self, ip: Ipv4Addr, client: &Client) -> bool {
        self.leases.get(ip).is_some_and(|lease| {
            lease.blocks_address(self.now)
                && (lease.state == LeaseState::Declined || !client.owns(lease))
        })
    }
}
