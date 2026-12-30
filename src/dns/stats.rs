use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use schemars::JsonSchema;
use serde::Serialize;

use crate::util::{lock, now_secs};

const WINDOW_HOURS: usize = 24;
/// Per hour; with 24 hours and names of up to 253 bytes this stays below ~50 MiB.
const MAX_TRACKED_DOMAINS: usize = 5_000;
const MAX_TRACKED_BLOCKED: usize = 2_000;
const MAX_TRACKED_CLIENTS: usize = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    Forwarded,
    Cached,
    Blocked,
    Rewritten,
    Local,
    Failed,
    Refused,
}

impl Outcome {
    pub const ALL: [Self; 7] = [
        Self::Forwarded,
        Self::Cached,
        Self::Blocked,
        Self::Rewritten,
        Self::Local,
        Self::Failed,
        Self::Refused,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Forwarded => "forwarded",
            Self::Cached => "cached",
            Self::Blocked => "blocked",
            Self::Rewritten => "rewritten",
            Self::Local => "local",
            Self::Failed => "failed",
            Self::Refused => "refused",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, JsonSchema)]
pub struct Counts {
    pub total: u64,
    pub forwarded: u64,
    pub cached: u64,
    pub blocked: u64,
    pub rewritten: u64,
    pub local: u64,
    pub failed: u64,
    pub refused: u64,
    #[serde(skip)]
    upstream_micros: u64,
}

impl Counts {
    fn add(&mut self, other: &Counts) {
        self.total += other.total;
        self.forwarded += other.forwarded;
        self.cached += other.cached;
        self.blocked += other.blocked;
        self.rewritten += other.rewritten;
        self.local += other.local;
        self.failed += other.failed;
        self.refused += other.refused;
        self.upstream_micros += other.upstream_micros;
    }

    fn record(&mut self, outcome: Outcome, elapsed: Duration) {
        self.total += 1;
        let counter = match outcome {
            Outcome::Forwarded => {
                self.upstream_micros += u64::try_from(elapsed.as_micros()).unwrap_or(u64::MAX);
                &mut self.forwarded
            }
            Outcome::Cached => &mut self.cached,
            Outcome::Blocked => &mut self.blocked,
            Outcome::Rewritten => &mut self.rewritten,
            Outcome::Local => &mut self.local,
            Outcome::Failed => &mut self.failed,
            Outcome::Refused => &mut self.refused,
        };
        *counter += 1;
    }

    pub fn avg_upstream_ms(&self) -> Option<f64> {
        (self.forwarded > 0).then(|| self.upstream_micros as f64 / self.forwarded as f64 / 1000.0)
    }
}

/// Counts per key, bounded so a flood of random names cannot exhaust memory.
#[derive(Clone, Debug)]
struct Tally<K> {
    counts: HashMap<K, u64>,
    limit: usize,
}

impl<K: Eq + Hash + Clone> Tally<K> {
    fn new(limit: usize) -> Self {
        Self {
            counts: HashMap::new(),
            limit,
        }
    }

    fn bump<Q>(&mut self, key: &Q)
    where
        K: std::borrow::Borrow<Q>,
        Q: Eq + Hash + ToOwned<Owned = K> + ?Sized,
    {
        if let Some(count) = self.counts.get_mut(key) {
            *count += 1;
        } else if self.counts.len() < self.limit {
            self.counts.insert(key.to_owned(), 1);
        }
    }

    fn merge_into(&self, into: &mut HashMap<K, u64>) {
        for (key, count) in &self.counts {
            *into.entry(key.clone()).or_default() += count;
        }
    }
}

#[derive(Clone, Debug)]
struct Bucket {
    hour: u64,
    counts: Counts,
    domains: Tally<String>,
    blocked: Tally<String>,
    clients: Tally<IpAddr>,
}

impl Bucket {
    fn new(hour: u64) -> Self {
        Self {
            hour,
            counts: Counts::default(),
            domains: Tally::new(MAX_TRACKED_DOMAINS),
            blocked: Tally::new(MAX_TRACKED_BLOCKED),
            clients: Tally::new(MAX_TRACKED_CLIENTS),
        }
    }
}

/// The hour being counted, and finished hours, which no longer change.
#[derive(Debug)]
struct Window {
    current: Bucket,
    finished: VecDeque<Arc<Bucket>>,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            current: Bucket::new(0),
            finished: VecDeque::new(),
        }
    }
}

/// Several finished hours added up; kept until another hour finishes.
#[derive(Debug, Default)]
struct Merged {
    hours: Vec<u64>,
    counts: Counts,
    domains: HashMap<String, u64>,
    blocked: HashMap<String, u64>,
    clients: HashMap<IpAddr, u64>,
}

impl Merged {
    fn of(buckets: &[Arc<Bucket>]) -> Self {
        let mut merged = Self::default();
        for bucket in buckets {
            merged.hours.push(bucket.hour);
            merged.counts.add(&bucket.counts);
            bucket.domains.merge_into(&mut merged.domains);
            bucket.blocked.merge_into(&mut merged.blocked);
            bucket.clients.merge_into(&mut merged.clients);
        }
        merged
    }
}

/// Hourly buckets over the last day, kept in memory only, and totals since the start.
/// Every query records under the window lock, so summaries copy only the current hour there.
#[derive(Debug, Default)]
pub struct QueryStats {
    window: Mutex<Window>,
    merged: Mutex<Arc<Merged>>,
    totals: [AtomicU64; Outcome::ALL.len()],
}

#[derive(Debug, Serialize, JsonSchema)]
pub struct HourCounts {
    pub hour: u64,
    pub total: u64,
    pub blocked: u64,
}

#[derive(Debug)]
pub struct Summary {
    pub counts: Counts,
    pub hours: Vec<HourCounts>,
    pub top_domains: Vec<(String, u64)>,
    pub top_blocked: Vec<(String, u64)>,
    pub top_clients: Vec<(IpAddr, u64)>,
}

impl QueryStats {
    /// Refused queries come from outside; their names are not worth the memory.
    pub fn record(&self, client: IpAddr, name: Option<&str>, outcome: Outcome, elapsed: Duration) {
        self.record_at(now_secs() / 3600, client, name, outcome, elapsed);
    }

    fn record_at(
        &self,
        hour: u64,
        client: IpAddr,
        name: Option<&str>,
        outcome: Outcome,
        elapsed: Duration,
    ) {
        self.totals[outcome as usize].fetch_add(1, Ordering::Relaxed);
        let mut window = lock(&self.window);
        if window.current.hour != hour {
            let finished = std::mem::replace(&mut window.current, Bucket::new(hour));
            if finished.counts.total > 0 {
                window.finished.push_back(Arc::new(finished));
            }
            while window.finished.len() >= WINDOW_HOURS {
                window.finished.pop_front();
            }
        }
        let bucket = &mut window.current;
        bucket.counts.record(outcome, elapsed);
        // Refused outsiders would crowd the LAN clients out of the bounded tally.
        let Some(name) = name else {
            return;
        };
        bucket.clients.bump(&client.to_canonical());
        bucket.domains.bump(name);
        if outcome == Outcome::Blocked {
            bucket.blocked.bump(name);
        }
    }

    pub fn totals(&self) -> impl Iterator<Item = (Outcome, u64)> + '_ {
        Outcome::ALL.into_iter().map(|outcome| {
            (
                outcome,
                self.totals[outcome as usize].load(Ordering::Relaxed),
            )
        })
    }

    pub fn summary(&self, top: usize) -> Summary {
        self.summary_at(now_secs() / 3600, top)
    }

    fn summary_at(&self, current_hour: u64, top: usize) -> Summary {
        let first_hour = current_hour + 1 - WINDOW_HOURS as u64;
        let (finished, current) = {
            let window = lock(&self.window);
            let finished: Vec<_> = window
                .finished
                .iter()
                .filter(|b| (first_hour..=current_hour).contains(&b.hour))
                .cloned()
                .collect();
            let current = if (first_hour..=current_hour).contains(&window.current.hour) {
                window.current.clone()
            } else {
                Bucket::new(current_hour)
            };
            (finished, current)
        };
        let past = self.merged(&finished);

        let mut counts = past.counts;
        counts.add(&current.counts);
        let hours = (first_hour..=current_hour)
            .map(|hour| {
                let c = finished
                    .iter()
                    .map(|b| &**b)
                    .chain([&current])
                    .find(|b| b.hour == hour)
                    .map(|b| b.counts)
                    .unwrap_or_default();
                HourCounts {
                    hour,
                    total: c.total,
                    blocked: c.blocked,
                }
            })
            .collect();
        Summary {
            counts,
            hours,
            top_domains: top_n(&past.domains, &current.domains.counts, top),
            top_blocked: top_n(&past.blocked, &current.blocked.counts, top),
            top_clients: top_n(&past.clients, &current.clients.counts, top),
        }
    }

    fn merged(&self, finished: &[Arc<Bucket>]) -> Arc<Merged> {
        let hours: Vec<u64> = finished.iter().map(|b| b.hour).collect();
        let cached = lock(&self.merged).clone();
        if cached.hours == hours {
            return cached;
        }
        let merged = Arc::new(Merged::of(finished));
        *lock(&self.merged) = merged.clone();
        merged
    }
}

/// The `n` largest sums over both maps.
fn top_n<K: Ord + Hash + Clone>(
    a: &HashMap<K, u64>,
    b: &HashMap<K, u64>,
    n: usize,
) -> Vec<(K, u64)> {
    let mut entries: Vec<(&K, u64)> = a
        .iter()
        .map(|(k, c)| (k, c + b.get(k).copied().unwrap_or(0)))
        .chain(
            b.iter()
                .filter(|(k, _)| !a.contains_key(*k))
                .map(|(k, c)| (k, *c)),
        )
        .collect();
    let order = |x: &(&K, u64), y: &(&K, u64)| y.1.cmp(&x.1).then_with(|| x.0.cmp(y.0));
    if entries.len() > n {
        entries.select_nth_unstable_by(n, order);
        entries.truncate(n);
    }
    entries.sort_unstable_by(order);
    entries.into_iter().map(|(k, c)| (k.clone(), c)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn aggregates_recent_hours_only() {
        let stats = QueryStats::default();
        let a: IpAddr = "192.168.1.10".parse().unwrap();
        let b: IpAddr = "192.168.1.11".parse().unwrap();
        stats.record_at(100, a, Some("old.example"), Outcome::Forwarded, MS);
        stats.record_at(130, a, Some("ads.example"), Outcome::Blocked, MS);
        stats.record_at(130, b, Some("ads.example"), Outcome::Blocked, MS);
        stats.record_at(131, b, Some("www.example"), Outcome::Forwarded, 3 * MS);

        let s = stats.summary_at(131, 10);
        assert_eq!(s.counts.total, 3);
        let again = stats.summary_at(131, 10);
        assert_eq!(again.top_domains, s.top_domains);
        assert_eq!(s.counts.blocked, 2);
        assert_eq!(s.counts.avg_upstream_ms(), Some(3.0));
        assert_eq!(s.top_domains[0], ("ads.example".to_string(), 2));
        assert_eq!(s.top_blocked.len(), 1);
        assert_eq!(s.top_clients[0], (b, 2));
        assert_eq!(s.hours.len(), WINDOW_HOURS);
        assert_eq!(s.hours.last().unwrap().total, 1);
    }

    #[test]
    fn tally_is_bounded() {
        let mut tally: Tally<String> = Tally::new(2);
        for name in ["a", "b", "c", "a"] {
            tally.bump(name);
        }
        assert_eq!(tally.counts.len(), 2);
        assert_eq!(tally.counts["a"], 2);
    }
}
