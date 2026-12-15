use std::net::SocketAddr;
use std::time::{Duration, Instant};

use tracing::{info, warn};

use super::select::{AGREEMENT_NS, choose};
use super::source::{Outcome, PollRange, Sample, Source, SourceState, SourceView};
use crate::config::NtpConfig;

/// How many servers one pool name contributes.
const POOL_SIZE: usize = 4;
/// Pool servers that miss this many polls in a row are replaced.
const POOL_MAX_MISSES: u32 = 4;
const FIRST_RESOLVE_RETRY: Duration = Duration::from_secs(16);
/// Dropped pool servers that are not taken again when the pool name is looked up anew.
const POOL_AVOID: usize = 16;

struct Entry {
    name: String,
    pool: bool,
    members: Vec<Source>,
    next_resolve: Instant,
    resolve_backoff: Duration,
    avoid: Vec<SocketAddr>,
    /// Why the entry has no members right now, once that is known.
    vacant: Option<(SourceState, String)>,
}

impl Entry {
    fn new(name: String, pool: bool, now: Instant) -> Self {
        Self {
            name,
            pool,
            members: Vec::new(),
            next_resolve: now,
            resolve_backoff: FIRST_RESOLVE_RETRY,
            avoid: Vec::new(),
            vacant: None,
        }
    }

    fn wanted(&self) -> usize {
        if self.pool { POOL_SIZE } else { 1 }
    }

    fn needs_addresses(&self) -> bool {
        self.members.len() < self.wanted()
    }
}

pub struct Sources {
    entries: Vec<Entry>,
    range: PollRange,
}

impl Sources {
    pub fn new(config: &NtpConfig, now: Instant) -> Self {
        let mut sources = Self {
            entries: Vec::new(),
            range: PollRange::from_config(config),
        };
        sources.reconfigure(config, now);
        sources
    }

    /// Keeps the state of servers and pools that stay configured.
    pub fn reconfigure(&mut self, config: &NtpConfig, now: Instant) {
        self.range = PollRange::from_config(config);
        let mut old = std::mem::take(&mut self.entries);
        let wanted = config
            .upstreams
            .iter()
            .map(|name| (name, false))
            .chain(config.pools.iter().map(|name| (name, true)));
        for (name, pool) in wanted {
            let entry = match old.iter().position(|e| e.name == *name && e.pool == pool) {
                Some(i) => old.swap_remove(i),
                None => Entry::new(name.clone(), pool, now),
            };
            self.entries.push(entry);
        }
        for source in self.entries.iter_mut().flat_map(|e| &mut e.members) {
            source.reconfigure(self.range, now);
        }
    }

    pub fn to_resolve(&self, now: Instant) -> Vec<(usize, String)> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, e)| e.needs_addresses() && e.next_resolve <= now)
            .map(|(i, e)| (i, e.name.clone()))
            .collect()
    }

    pub fn resolved(
        &mut self,
        entry: usize,
        result: Result<Vec<SocketAddr>, String>,
        now: Instant,
    ) {
        let in_use: Vec<SocketAddr> = self.addresses().collect();
        let range = self.range;
        let e = &mut self.entries[entry];
        match result {
            Ok(addrs) => {
                let missing = e.wanted() - e.members.len();
                let fresh: Vec<SocketAddr> = addrs
                    .into_iter()
                    .filter(|a| !in_use.contains(a) && !e.avoid.contains(a))
                    .take(missing)
                    .collect();
                if fresh.is_empty() && e.members.is_empty() && e.vacant.is_none() {
                    e.vacant = Some((SourceState::Unreachable, "no addresses".into()));
                }
                e.members
                    .extend(fresh.into_iter().map(|a| Source::new(a, range, now)));
            }
            Err(error) => {
                warn!("NTP: looking up {}: {error}", e.name);
                e.vacant = Some((SourceState::Unreachable, format!("lookup failed: {error}")));
            }
        }
        e.next_resolve = now + e.resolve_backoff;
        e.resolve_backoff = (e.resolve_backoff * 2).min(range.max);
    }

    fn addresses(&self) -> impl Iterator<Item = SocketAddr> + '_ {
        self.entries.iter().flat_map(|e| &e.members).map(|s| s.addr)
    }

    pub fn due(&self, now: Instant) -> Vec<(usize, SocketAddr)> {
        self.entries
            .iter()
            .enumerate()
            .flat_map(|(i, e)| e.members.iter().map(move |s| (i, s)))
            .filter(|(_, s)| s.next_due <= now)
            .map(|(i, s)| (i, s.addr))
            .collect()
    }

    pub fn record(&mut self, entry: usize, addr: SocketAddr, outcome: Outcome, now: Instant) {
        let range = self.range;
        let e = &mut self.entries[entry];
        let Some(i) = e.members.iter().position(|s| s.addr == addr) else {
            return;
        };
        let answered = matches!(outcome, Outcome::Sample(_));
        let source = &mut e.members[i];
        source.record(outcome, range, now);
        if answered {
            e.resolve_backoff = FIRST_RESOLVE_RETRY;
        } else if source.misses == 1 && source.last.is_some() {
            warn!(
                "NTP: {addr} ({}) stopped answering: {}",
                e.name,
                source.error.as_deref().unwrap_or("")
            );
        }
        let dropped = if let Some(reason) = &source.refused {
            Some((SourceState::Refused, reason.clone()))
        } else if e.pool && source.misses >= POOL_MAX_MISSES {
            Some((
                SourceState::Unreachable,
                format!("{addr} stopped answering"),
            ))
        } else {
            None
        };
        if let Some((state, reason)) = dropped {
            info!("NTP: dropping {addr} ({}): {reason}", e.name);
            e.members.remove(i);
            if e.pool {
                if e.avoid.len() == POOL_AVOID {
                    e.avoid.remove(0);
                }
                e.avoid.push(addr);
            }
            e.vacant = Some((state, reason));
            e.next_resolve = now + e.resolve_backoff;
        }
    }

    /// Labels every source and returns the one to follow, if `accept` agrees to it.
    pub fn select(&mut self, accept: impl FnOnce(&Sample) -> bool) -> Option<(SocketAddr, Sample)> {
        let mut usable: Vec<(i128, &mut Source)> = Vec::new();
        for source in self.entries.iter_mut().flat_map(|e| &mut e.members) {
            source.selection = None;
            if let Some(offset) = source.usable().map(|s| s.offset_ns) {
                usable.push((offset, source));
            }
        }
        usable.sort_by_key(|(offset, _)| *offset);
        let offsets: Vec<i128> = usable.iter().map(|(o, _)| *o).collect();
        let Some(chosen) = choose(&offsets) else {
            for (_, source) in usable {
                source.selection = Some(SourceState::Candidate);
            }
            return None;
        };
        let reference = offsets[chosen];
        for (offset, source) in &mut usable {
            source.selection = Some(if (*offset - reference).abs() <= AGREEMENT_NS {
                SourceState::Agrees
            } else {
                SourceState::Disagrees
            });
        }
        let source = &mut usable[chosen].1;
        let sample = source.usable().cloned()?;
        if accept(&sample) {
            source.selection = Some(SourceState::InUse);
            Some((source.addr, sample))
        } else {
            source.selection = Some(SourceState::Candidate);
            None
        }
    }

    pub fn next_wake(&self) -> Option<Instant> {
        let polls = self
            .entries
            .iter()
            .flat_map(|e| &e.members)
            .map(|s| s.next_due);
        let lookups = self
            .entries
            .iter()
            .filter(|e| e.needs_addresses())
            .map(|e| e.next_resolve);
        polls.chain(lookups).min()
    }

    pub fn views(&self) -> Vec<SourceView> {
        self.entries
            .iter()
            .flat_map(|e| {
                let members = e.members.iter().map(|s| s.view(&e.name, e.pool));
                let vacant = e.members.is_empty().then(|| vacant_view(e));
                members.chain(vacant)
            })
            .collect()
    }
}

fn vacant_view(e: &Entry) -> SourceView {
    let (state, error) = match &e.vacant {
        Some((state, error)) => (*state, Some(error.clone())),
        None => (SourceState::Pending, None),
    };
    SourceView {
        name: e.name.clone(),
        pool: e.pool,
        address: None,
        state,
        stratum: None,
        offset_ms: None,
        delay_ms: None,
        poll_secs: None,
        answered: 0,
        polled: 0,
        last_reply_secs: None,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i128 = 1_000_000;

    fn config() -> NtpConfig {
        NtpConfig {
            upstreams: vec!["a.example".into()],
            pools: vec!["pool.example".into()],
            poll_secs: 64,
            max_poll_secs: 1024,
        }
    }

    fn addr(n: u8) -> SocketAddr {
        SocketAddr::from(([192, 0, 2, n], 123))
    }

    fn sample(offset_ms: i128) -> Outcome {
        Outcome::Sample(Sample {
            offset_ns: offset_ms * MS,
            delay_ns: 10 * MS,
            stratum: 2,
            root_delay: 0.0,
            root_dispersion: 0.0,
            at_ns: 0,
            at: Instant::now(),
        })
    }

    fn states(sources: &Sources) -> Vec<(Option<String>, SourceState)> {
        sources
            .views()
            .into_iter()
            .map(|v| (v.address, v.state))
            .collect()
    }

    fn resolved_sources(now: Instant) -> Sources {
        let mut sources = Sources::new(&config(), now);
        assert_eq!(sources.to_resolve(now).len(), 2);
        sources.resolved(0, Ok(vec![addr(1), addr(2)]), now);
        sources.resolved(1, Ok((1..=6).map(addr).collect()), now);
        sources
    }

    #[test]
    fn servers_take_one_address_and_pools_several_distinct_ones() {
        let now = Instant::now();
        let sources = resolved_sources(now);
        let addresses: Vec<SocketAddr> = sources.addresses().collect();
        assert_eq!(addresses, [1, 2, 3, 4, 5].map(addr));
        assert_eq!(sources.due(now).len(), 5);
        assert!(sources.to_resolve(now).is_empty());
    }

    #[test]
    fn the_majority_decides_and_outliers_are_labelled() {
        let now = Instant::now();
        let mut sources = resolved_sources(now);
        for (i, (entry, a)) in sources.due(now).into_iter().enumerate() {
            let offset = if i == 4 { 5_000 } else { i as i128 };
            sources.record(entry, a, sample(offset), now);
        }
        let (chosen, _) = sources.select(|_| true).unwrap();
        assert_eq!(chosen, addr(3));
        let labels: Vec<SourceState> = states(&sources).into_iter().map(|(_, s)| s).collect();
        use SourceState::*;
        assert_eq!(labels, [Agrees, Agrees, InUse, Agrees, Disagrees]);

        assert!(sources.select(|_| false).is_none());
        assert_eq!(states(&sources)[2].1, Candidate);
    }

    #[test]
    fn refused_and_dead_pool_servers_are_replaced() {
        let now = Instant::now();
        let mut sources = resolved_sources(now);
        sources.record(1, addr(2), Outcome::Kiss(*b"DENY"), now);
        for _ in 0..POOL_MAX_MISSES {
            sources.record(1, addr(3), Outcome::Failed("timeout".into()), now);
        }
        sources.record(0, addr(1), Outcome::Kiss(*b"DENY"), now);
        assert_eq!(sources.addresses().count(), 2);
        let views = states(&sources);
        assert_eq!(views[0], (None, SourceState::Refused));

        let later = now + Duration::from_secs(40);
        assert_eq!(sources.to_resolve(later).len(), 2);
        sources.resolved(1, Ok((2..=8).map(addr).collect()), later);
        let addresses: Vec<SocketAddr> = sources.addresses().collect();
        assert_eq!(addresses, [4, 5, 6, 7].map(addr));
    }

    #[test]
    fn reconfiguring_keeps_known_entries() {
        let now = Instant::now();
        let mut sources = resolved_sources(now);
        let mut next = config();
        next.upstreams.push("b.example".into());
        next.max_poll_secs = 128;
        sources.reconfigure(&next, now);
        assert_eq!(sources.addresses().count(), 5);
        assert_eq!(sources.to_resolve(now), [(1, "b.example".to_string())]);
    }
}
