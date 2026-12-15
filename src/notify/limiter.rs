use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use crate::config::EventKind;

/// The same event, e.g. a flapping peer, is reported once in this time.
const REPEAT_AFTER: Duration = Duration::from_secs(15 * 60);
const WINDOW: Duration = Duration::from_secs(3600);
/// Caps a burst, e.g. every device of a new network showing up at once. Each kind has its own
/// budget, so a flood of failed logins can't hide a failover.
const MAX_PER_KIND: usize = 20;

#[derive(Default)]
pub struct Limiter {
    last: HashMap<String, Instant>,
    recent: HashMap<EventKind, VecDeque<Instant>>,
}

impl Limiter {
    pub fn allows(&mut self, kind: EventKind, key: &str, now: Instant) -> bool {
        self.last
            .retain(|_, at| now.duration_since(*at) < REPEAT_AFTER);
        let recent = self.recent.entry(kind).or_default();
        while recent
            .front()
            .is_some_and(|at| now.duration_since(*at) >= WINDOW)
        {
            recent.pop_front();
        }
        if self.last.contains_key(key) || recent.len() >= MAX_PER_KIND {
            return false;
        }
        self.last.insert(key.to_owned(), now);
        recent.push_back(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeats_and_bursts_are_held_back() {
        let mut limiter = Limiter::default();
        let now = Instant::now();
        let peer = EventKind::Peer;
        assert!(limiter.allows(peer, "peer-down", now));
        assert!(!limiter.allows(peer, "peer-down", now + Duration::from_secs(60)));
        assert!(limiter.allows(peer, "peer-down", now + REPEAT_AFTER));

        let mut limiter = Limiter::default();
        for i in 0..MAX_PER_KIND {
            assert!(limiter.allows(EventKind::LoginBlocked, &format!("login {i}"), now));
        }
        assert!(!limiter.allows(EventKind::LoginBlocked, "one more", now));
        assert!(limiter.allows(EventKind::Failover, "serving true", now));
        assert!(limiter.allows(EventKind::LoginBlocked, "one more", now + WINDOW));
    }
}
