use std::net::IpAddr;
use std::num::NonZeroUsize;
use std::time::{Duration, Instant};

use lru::LruCache;

use crate::util::client_prefix;

/// Requests a client may send back to back, enough for a burst at startup.
const BURST: f64 = 8.0;
/// Beyond the burst, one request per interval.
const INTERVAL: Duration = Duration::from_secs(2);
/// Spoofed sources can only push others out, which forgives those clients rather than
/// limiting them.
const MAX_CLIENTS: NonZeroUsize = NonZeroUsize::new(4096).unwrap();
/// Of the requests over the limit, the first and every so many after it get a RATE
/// kiss-o'-death; the rest get nothing, so a flood is not reflected.
const KISS_EVERY: u32 = 4;

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Answer,
    Kiss,
    Drop,
}

/// A token bucket per client, like chrony's `ratelimit`.
pub struct RateLimiter(LruCache<IpAddr, Bucket>);

struct Bucket {
    tokens: f64,
    at: Instant,
    refused: u32,
}

impl Default for RateLimiter {
    fn default() -> Self {
        Self(LruCache::new(MAX_CLIENTS))
    }
}

impl RateLimiter {
    pub fn check(&mut self, ip: IpAddr, now: Instant) -> Verdict {
        let bucket = self.0.get_or_insert_mut(client_prefix(ip), || Bucket {
            tokens: BURST,
            at: now,
            refused: 0,
        });
        let refill = now.duration_since(bucket.at).as_secs_f64() / INTERVAL.as_secs_f64();
        bucket.tokens = (bucket.tokens + refill).min(BURST);
        bucket.at = now;
        if bucket.tokens >= 1.0 {
            bucket.tokens -= 1.0;
            bucket.refused = 0;
            return Verdict::Answer;
        }
        bucket.refused = bucket.refused.wrapping_add(1);
        if bucket.refused % KISS_EVERY == 1 {
            Verdict::Kiss
        } else {
            Verdict::Drop
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bursts_pass_floods_are_kissed_then_dropped() {
        let mut limiter = RateLimiter::default();
        let ip: IpAddr = "192.168.1.50".parse().unwrap();
        let now = Instant::now();
        for _ in 0..BURST as usize {
            assert_eq!(limiter.check(ip, now), Verdict::Answer);
        }
        let over: Vec<_> = (0..5).map(|_| limiter.check(ip, now)).collect();
        assert_eq!(
            over,
            [
                Verdict::Kiss,
                Verdict::Drop,
                Verdict::Drop,
                Verdict::Drop,
                Verdict::Kiss
            ]
        );
        assert_eq!(limiter.check(ip, now + INTERVAL), Verdict::Answer);
        assert_eq!(
            limiter.check("192.168.1.51".parse().unwrap(), now),
            Verdict::Answer
        );
    }
}
