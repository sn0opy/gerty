use std::fmt::Display;
use std::time::{Duration, Instant};

use tracing::{debug, warn};

const MAX_BACKOFF: Duration = Duration::from_secs(60);
const RTT_WEIGHT: f64 = 0.2;
/// Early samples include the connection or TLS handshake, so they replace instead of average.
const FIRST_SAMPLES: u64 = 2;

#[derive(Clone, Copy, Debug, Default)]
pub struct Health {
    pub rtt_ms: Option<f64>,
    failures_in_a_row: u32,
    retry_at: Option<Instant>,
    pub answered: u64,
    pub failed: u64,
}

impl Health {
    pub fn backing_off(&self, now: Instant) -> bool {
        self.retry_at.is_some_and(|at| at > now)
    }

    pub fn answered(&mut self, rtt: Duration) {
        let sample = rtt.as_secs_f64() * 1000.0;
        self.rtt_ms = Some(match self.rtt_ms {
            Some(avg) if self.answered >= FIRST_SAMPLES => avg + RTT_WEIGHT * (sample - avg),
            _ => sample,
        });
        self.failures_in_a_row = 0;
        self.retry_at = None;
        self.answered += 1;
    }

    pub fn failed(&mut self, upstream: impl Display, reason: &str) {
        self.failed += 1;
        self.failures_in_a_row += 1;
        let backoff = Duration::from_secs(1 << self.failures_in_a_row.min(6)).min(MAX_BACKOFF);
        self.retry_at = Some(Instant::now() + backoff);
        if self.failures_in_a_row == 1 {
            warn!("upstream {upstream} failed: {reason}");
        } else {
            debug!("upstream {upstream} failed again: {reason}");
        }
    }
}
