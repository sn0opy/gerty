use std::time::{Duration, Instant};

/// Offsets further apart than this count as disagreeing servers.
pub const AGREEMENT_NS: i128 = 128_000_000;
/// Like ntpd's panic threshold: a jump this large is accepted only once it persists.
const MAX_STEP_NS: i128 = 1_000 * 1_000_000_000;
const STEP_CONFIRMATIONS: u32 = 3;

/// Index of the offset to follow among `sorted` ones: the median, provided a majority of
/// servers agree with it, so that one wrong or malicious server cannot move our time.
pub fn choose(sorted: &[i128]) -> Option<usize> {
    let median = sorted.len().checked_sub(1)? / 2;
    let agreeing = sorted
        .iter()
        .filter(|o| (**o - sorted[median]).abs() <= AGREEMENT_NS)
        .count();
    (agreeing * 2 > sorted.len()).then_some(median)
}

/// Compares new time estimates with what the monotonic clock predicts from the last accepted
/// one. Stepping the system clock does not upset it; a sudden change in upstream time does.
#[derive(Default)]
pub struct StepGuard {
    last: Option<(Instant, i128)>,
    /// Distinct measurements that showed the jump; the same one seen again does not count.
    refused: u32,
    refused_sample: Option<Instant>,
}

impl StepGuard {
    pub fn accept(&mut self, estimate_ns: i128, now: Instant) -> Result<(), Duration> {
        if let Some((at, last)) = self.last {
            let elapsed = if now >= at {
                nanos(now - at)
            } else {
                -nanos(at - now)
            };
            let jump = (estimate_ns - last.saturating_add(elapsed)).abs();
            if jump > MAX_STEP_NS {
                if self.refused_sample != Some(now) {
                    self.refused += 1;
                    self.refused_sample = Some(now);
                }
                if self.refused < STEP_CONFIRMATIONS {
                    return Err(Duration::from_nanos(
                        u64::try_from(jump).unwrap_or(u64::MAX),
                    ));
                }
            }
        }
        self.refused = 0;
        self.refused_sample = None;
        self.last = Some((now, estimate_ns));
        Ok(())
    }
}

fn nanos(d: Duration) -> i128 {
    i128::try_from(d.as_nanos()).unwrap_or(i128::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i128 = 1_000_000;

    #[test]
    fn follows_the_median_only_when_most_servers_agree() {
        assert_eq!(choose(&[]), None);
        assert_eq!(choose(&[5 * MS]), Some(0));
        assert_eq!(choose(&[5 * MS, 6 * MS]), Some(0));
        assert_eq!(choose(&[5 * MS, 3_600_000 * MS]), None);
        assert_eq!(choose(&[-3_600_000 * MS, 5 * MS, 6 * MS]), Some(1));
        assert_eq!(choose(&[-3_600_000 * MS, 5 * MS, 3_600_000 * MS]), None);
    }

    #[test]
    fn large_jumps_need_confirmation() {
        let mut guard = StepGuard::default();
        let start = Instant::now();
        let hour = 3_600_000 * MS;
        assert!(guard.accept(0, start).is_ok());
        let later = start + Duration::from_secs(60);
        assert!(guard.accept(60_000 * MS, later).is_ok());
        for _ in 0..5 {
            assert!(guard.accept(60_000 * MS + hour, later).is_err());
        }
        let (second, third) = (
            later + Duration::from_secs(64),
            later + Duration::from_secs(128),
        );
        assert!(guard.accept(124_000 * MS + hour, second).is_err());
        assert!(guard.accept(188_000 * MS + hour, third).is_ok());
        let earlier = later - Duration::from_secs(1_000);
        assert!(guard.accept(hour - 940_000 * MS, earlier).is_ok());
    }
}
