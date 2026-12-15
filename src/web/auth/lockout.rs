use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use crate::util::client_prefix;

const FREE_ATTEMPTS: u32 = 5;
const MAX_BLOCK: Duration = Duration::from_secs(300);
const MAX_TRACKED: usize = 4096;
/// Failures are forgotten after this long without another one.
const FORGET_AFTER: Duration = Duration::from_secs(3600);

/// Blocks clients after repeated wrong passwords, doubling the wait up to `MAX_BLOCK`.
#[derive(Default)]
pub struct Lockout {
    clients: HashMap<IpAddr, Failures>,
}

struct Failures {
    count: u32,
    last: Instant,
    blocked_until: Instant,
}

impl Lockout {
    pub fn blocked_for(&self, ip: IpAddr, now: Instant) -> Option<Duration> {
        let failures = self.clients.get(&client_prefix(ip))?;
        let left = failures.blocked_until.saturating_duration_since(now);
        (!left.is_zero()).then_some(left)
    }

    /// Returns whether this failure starts a block.
    pub fn failed(&mut self, ip: IpAddr, now: Instant) -> bool {
        if self.clients.len() >= MAX_TRACKED {
            self.clients
                .retain(|_, f| now.duration_since(f.last) < FORGET_AFTER);
        }
        if self.clients.len() >= MAX_TRACKED {
            // Blocked clients stay, so nobody can lift their own block by failing from many addresses.
            self.clients.retain(|_, f| f.blocked_until > now);
        }
        if self.clients.len() >= MAX_TRACKED {
            self.clients.clear();
        }
        let failures = self.clients.entry(client_prefix(ip)).or_insert(Failures {
            count: 0,
            last: now,
            blocked_until: now,
        });
        if now.duration_since(failures.last) >= FORGET_AFTER {
            failures.count = 0;
        }
        failures.count = failures.count.saturating_add(1);
        failures.last = now;
        let Some(over) = failures.count.checked_sub(FREE_ATTEMPTS) else {
            return false;
        };
        let block = Duration::from_secs(1u64 << over.min(9)).min(MAX_BLOCK);
        failures.blocked_until = now + block;
        over == 0
    }

    pub fn succeeded(&mut self, ip: IpAddr) {
        self.clients.remove(&client_prefix(ip));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_failures_block_with_growing_waits() {
        let mut lockout = Lockout::default();
        let ip: IpAddr = "192.0.2.7".parse().unwrap();
        let now = Instant::now();
        for _ in 0..FREE_ATTEMPTS - 1 {
            assert!(!lockout.failed(ip, now));
        }
        assert_eq!(lockout.blocked_for(ip, now), None);
        assert!(lockout.failed(ip, now));
        assert_eq!(lockout.blocked_for(ip, now), Some(Duration::from_secs(1)));
        assert!(!lockout.failed(ip, now));
        assert_eq!(lockout.blocked_for(ip, now), Some(Duration::from_secs(2)));
        for _ in 0..20 {
            lockout.failed(ip, now);
        }
        assert_eq!(lockout.blocked_for(ip, now), Some(MAX_BLOCK));
        assert_eq!(lockout.blocked_for(ip, now + MAX_BLOCK), None);

        let other: IpAddr = "192.0.2.8".parse().unwrap();
        assert_eq!(lockout.blocked_for(other, now), None);
        lockout.succeeded(ip);
        assert_eq!(lockout.blocked_for(ip, now), None);
    }

    #[test]
    fn a_full_table_keeps_blocked_clients() {
        let mut lockout = Lockout::default();
        let now = Instant::now();
        let ip: IpAddr = "192.0.2.7".parse().unwrap();
        for _ in 0..FREE_ATTEMPTS {
            lockout.failed(ip, now);
        }
        for i in 0..MAX_TRACKED as u32 {
            lockout.failed(IpAddr::V4((0x0a00_0000 + i).into()), now);
        }
        assert!(lockout.blocked_for(ip, now).is_some());
    }

    #[test]
    fn ipv6_clients_are_grouped_by_prefix() {
        let mut lockout = Lockout::default();
        let now = Instant::now();
        for i in 0..FREE_ATTEMPTS {
            lockout.failed(format!("2001:db8::{i}").parse().unwrap(), now);
        }
        let neighbour: IpAddr = "2001:db8::ffff".parse().unwrap();
        assert!(lockout.blocked_for(neighbour, now).is_some());
        let elsewhere: IpAddr = "2001:db8:1::1".parse().unwrap();
        assert!(lockout.blocked_for(elsewhere, now).is_none());
    }
}
