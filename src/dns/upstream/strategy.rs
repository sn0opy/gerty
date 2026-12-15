use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Instant;

use super::health::Health;
use crate::config::UpstreamStrategy;

/// Every this many queries the best upstream is skipped once, so the others' latency stays known.
const EXPLORE_EVERY: u64 = 32;

/// The strategy, changeable without reconnecting, and the query count it rotates by.
#[derive(Debug)]
pub struct Picker {
    strategy: AtomicU8,
    queries: AtomicU64,
}

struct Rank {
    backing_off: bool,
    rtt_ms: f64,
    index: usize,
}

impl Picker {
    pub fn new(strategy: UpstreamStrategy) -> Self {
        Self {
            strategy: AtomicU8::new(strategy as u8),
            queries: AtomicU64::new(0),
        }
    }

    pub fn strategy(&self) -> UpstreamStrategy {
        UpstreamStrategy::ALL[usize::from(self.strategy.load(Ordering::Relaxed))]
    }

    pub fn set(&self, strategy: UpstreamStrategy) {
        self.strategy.store(strategy as u8, Ordering::Relaxed);
    }

    /// The upstreams to ask in turn, and how many of them at the front are healthy.
    pub fn order<'a>(&self, health: impl Iterator<Item = &'a Health>) -> (Vec<usize>, usize) {
        let strategy = self.strategy();
        let mut ranked = rank(strategy, health);
        let healthy = ranked.iter().filter(|r| !r.backing_off).count();
        let query = self.queries.fetch_add(1, Ordering::Relaxed) + 1;
        match strategy {
            UpstreamStrategy::Fastest if healthy > 1 && query.is_multiple_of(EXPLORE_EVERY) => {
                let other = 1 + (query / EXPLORE_EVERY) as usize % (healthy - 1);
                ranked[..=other].rotate_right(1);
            }
            UpstreamStrategy::RoundRobin if healthy > 1 => {
                ranked[..healthy].rotate_left(query as usize % healthy);
            }
            _ => {}
        }
        (ranked.into_iter().map(|r| r.index).collect(), healthy)
    }

    /// The upstream asked first, where the strategy has one.
    pub fn preferred<'a>(&self, health: impl Iterator<Item = &'a Health>) -> Option<usize> {
        match self.strategy() {
            UpstreamStrategy::Fastest | UpstreamStrategy::InOrder => {
                rank(self.strategy(), health).first().map(|r| r.index)
            }
            UpstreamStrategy::RoundRobin | UpstreamStrategy::Parallel => None,
        }
    }
}

/// Healthy before backing off; the fastest strategy then sorts by average latency, where
/// untried upstreams count as fastest, the others keep the configured order.
fn rank<'a>(strategy: UpstreamStrategy, health: impl Iterator<Item = &'a Health>) -> Vec<Rank> {
    let now = Instant::now();
    let mut ranked: Vec<Rank> = health
        .enumerate()
        .map(|(index, health)| Rank {
            backing_off: health.backing_off(now),
            rtt_ms: health.rtt_ms.unwrap_or(0.0),
            index,
        })
        .collect();
    let by_latency = strategy == UpstreamStrategy::Fastest;
    ranked.sort_by(|a, b| {
        a.backing_off.cmp(&b.backing_off).then(if by_latency {
            a.rtt_ms.total_cmp(&b.rtt_ms)
        } else {
            std::cmp::Ordering::Equal
        })
    });
    ranked
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn healths() -> Vec<Health> {
        (0..3).map(|_| Health::default()).collect()
    }

    fn firsts(picker: &Picker, health: &[Health], queries: usize) -> Vec<usize> {
        (0..queries)
            .map(|_| picker.order(health.iter()).0[0])
            .collect()
    }

    #[test]
    fn in_order_keeps_the_list_and_skips_failures() {
        let picker = Picker::new(UpstreamStrategy::InOrder);
        let mut health = healths();
        assert_eq!(picker.order(health.iter()), (vec![0, 1, 2], 3));
        health[0].failed("a", "down");
        assert_eq!(picker.order(health.iter()), (vec![1, 2, 0], 2));
    }

    #[test]
    fn round_robin_takes_turns_among_healthy_upstreams() {
        let picker = Picker::new(UpstreamStrategy::RoundRobin);
        let mut health = healths();
        assert_eq!(firsts(&picker, &health, 6), [1, 2, 0, 1, 2, 0]);
        health[1].failed("b", "down");
        let (order, healthy) = picker.order(health.iter());
        assert_eq!((order[2], healthy), (1, 2));
        assert!(!firsts(&picker, &health, 4).contains(&1));
    }

    #[test]
    fn fastest_prefers_low_latency_and_explores() {
        let picker = Picker::new(UpstreamStrategy::Fastest);
        let mut health = healths();
        for (h, ms) in health.iter_mut().zip([30, 5, 20]) {
            h.answered(Duration::from_millis(ms));
        }
        let firsts = firsts(&picker, &health, EXPLORE_EVERY as usize);
        assert!(firsts[..EXPLORE_EVERY as usize - 1].iter().all(|&i| i == 1));
        assert_ne!(firsts[EXPLORE_EVERY as usize - 1], 1);
        assert_eq!(picker.preferred(health.iter()), Some(1));

        picker.set(UpstreamStrategy::RoundRobin);
        assert_eq!(picker.preferred(health.iter()), None);
    }
}
