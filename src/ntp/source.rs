use std::net::SocketAddr;
use std::sync::RwLock;
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::Serialize;

use crate::config::NtpConfig;
use crate::util::{read, write};

/// Offset changes up to this between two polls let the interval grow, larger ones shrink it.
const STABLE_NS: i128 = 4_000_000;
const UNSTABLE_NS: i128 = 8_000_000;
/// A source counts while one of its last three polls was answered.
const RECENT_POLLS: u8 = 0b111;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PollRange {
    pub min: Duration,
    pub max: Duration,
}

impl PollRange {
    pub fn from_config(ntp: &NtpConfig) -> Self {
        Self {
            min: Duration::from_secs(ntp.poll_secs),
            max: Duration::from_secs(ntp.max_poll_secs.max(ntp.poll_secs)),
        }
    }

    pub fn clamp(self, poll: Duration) -> Duration {
        poll.clamp(self.min, self.max)
    }
}

#[derive(Clone, Debug)]
pub struct Sample {
    pub offset_ns: i128,
    pub delay_ns: i128,
    pub stratum: u8,
    pub root_delay: f64,
    pub root_dispersion: f64,
    /// System time of the measurement, Unix nanoseconds.
    pub at_ns: i128,
    pub at: Instant,
}

#[derive(Debug)]
pub enum Outcome {
    Sample(Sample),
    /// Kiss-o'-death code, e.g. RATE or DENY.
    Kiss([u8; 4]),
    Failed(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SourceState {
    Pending,
    InUse,
    Agrees,
    Disagrees,
    /// Answering, but no majority of sources agrees on a time.
    Candidate,
    Unreachable,
    RateLimited,
    Refused,
}

pub struct Source {
    pub addr: SocketAddr,
    pub poll: Duration,
    pub next_due: Instant,
    reach: u8,
    polls: u32,
    pub misses: u32,
    pub last: Option<Sample>,
    rate_limited: bool,
    pub refused: Option<String>,
    pub error: Option<String>,
    pub selection: Option<SourceState>,
}

impl Source {
    pub fn new(addr: SocketAddr, range: PollRange, now: Instant) -> Self {
        Self {
            addr,
            poll: range.min,
            next_due: now,
            reach: 0,
            polls: 0,
            misses: 0,
            last: None,
            rate_limited: false,
            refused: None,
            error: None,
            selection: None,
        }
    }

    pub fn record(&mut self, outcome: Outcome, range: PollRange, now: Instant) {
        self.polls = self.polls.saturating_add(1);
        self.reach <<= 1;
        self.rate_limited = false;
        match outcome {
            Outcome::Sample(sample) => {
                self.reach |= 1;
                self.misses = 0;
                self.error = None;
                let change = self
                    .last
                    .as_ref()
                    .map(|last| (sample.offset_ns - last.offset_ns).abs());
                self.poll = match change {
                    Some(c) if c <= STABLE_NS => self.poll * 2,
                    Some(c) if c > UNSTABLE_NS => self.poll / 2,
                    _ => self.poll,
                };
                self.last = Some(sample);
            }
            Outcome::Kiss(code) if &code == b"RATE" => {
                self.rate_limited = true;
                self.error = Some("asked to poll less often".into());
                self.poll *= 4;
            }
            Outcome::Kiss(code) if [b"DENY", b"RSTR"].contains(&&code) => {
                self.refused = Some(format!("refused access ({})", kiss_text(code)));
            }
            Outcome::Kiss(code) => self.miss(format!("kiss-o'-death {}", kiss_text(code))),
            Outcome::Failed(error) => self.miss(error),
        }
        self.poll = range.clamp(self.poll);
        self.next_due = now + self.poll;
    }

    fn miss(&mut self, error: String) {
        self.misses += 1;
        self.error = Some(error);
        self.poll *= 2;
    }

    pub fn usable(&self) -> Option<&Sample> {
        self.last
            .as_ref()
            .filter(|_| self.reach & RECENT_POLLS != 0)
    }

    pub fn state(&self) -> SourceState {
        if let Some(selection) = self.selection {
            selection
        } else if self.refused.is_some() {
            SourceState::Refused
        } else if self.rate_limited {
            SourceState::RateLimited
        } else if self.polls == 0 {
            SourceState::Pending
        } else {
            SourceState::Unreachable
        }
    }

    pub fn reconfigure(&mut self, range: PollRange, now: Instant) {
        self.poll = range.clamp(self.poll);
        self.next_due = self.next_due.min(now + self.poll);
    }

    pub fn view(&self, name: &str, pool: bool) -> SourceView {
        let sample = self.last.as_ref();
        SourceView {
            name: name.to_string(),
            pool,
            address: Some(self.addr.to_string()),
            state: self.state(),
            stratum: sample.map(|s| s.stratum),
            offset_ms: sample.map(|s| s.offset_ns as f64 / 1e6),
            delay_ms: sample.map(|s| s.delay_ns as f64 / 1e6),
            poll_secs: Some(self.poll.as_secs()),
            answered: self.reach.count_ones(),
            polled: self.polls.min(u8::BITS),
            last_reply_secs: sample.map(|s| s.at.elapsed().as_secs()),
            error: self.refused.clone().or_else(|| self.error.clone()),
        }
    }
}

fn kiss_text(code: [u8; 4]) -> String {
    String::from_utf8_lossy(&code)
        .trim_end_matches('\0')
        .to_string()
}

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SourceView {
    /// The configured server or pool name.
    pub name: String,
    pub pool: bool,
    pub address: Option<String>,
    pub state: SourceState,
    pub stratum: Option<u8>,
    pub offset_ms: Option<f64>,
    pub delay_ms: Option<f64>,
    pub poll_secs: Option<u64>,
    /// Of the last `polled` (at most eight) polls.
    pub answered: u32,
    pub polled: u32,
    pub last_reply_secs: Option<u64>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct SourceBoard(RwLock<Vec<SourceView>>);

impl SourceBoard {
    pub fn get(&self) -> Vec<SourceView> {
        read(&self.0).clone()
    }

    pub fn set(&self, views: Vec<SourceView>) {
        *write(&self.0) = views;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: i128 = 1_000_000;

    fn range() -> PollRange {
        PollRange {
            min: Duration::from_secs(64),
            max: Duration::from_secs(1024),
        }
    }

    fn sample(offset_ns: i128) -> Outcome {
        Outcome::Sample(Sample {
            offset_ns,
            delay_ns: 10 * MS,
            stratum: 2,
            root_delay: 0.0,
            root_dispersion: 0.0,
            at_ns: 0,
            at: Instant::now(),
        })
    }

    fn source() -> Source {
        Source::new("192.0.2.1:123".parse().unwrap(), range(), Instant::now())
    }

    #[test]
    fn stable_time_polls_less_often_up_to_the_maximum() {
        let mut s = source();
        let now = Instant::now();
        s.record(sample(0), range(), now);
        assert_eq!(s.poll.as_secs(), 64);
        for expected in [128, 256, 512, 1024, 1024] {
            s.record(sample(MS), range(), now);
            assert_eq!(s.poll.as_secs(), expected);
        }
        s.record(sample(20 * MS), range(), now);
        assert_eq!(s.poll.as_secs(), 512);
        assert_eq!(s.next_due, now + Duration::from_secs(512));
    }

    #[test]
    fn failures_back_off_and_age_out() {
        let mut s = source();
        let now = Instant::now();
        assert_eq!(s.state(), SourceState::Pending);
        s.record(sample(0), range(), now);
        assert!(s.usable().is_some());
        for _ in 0..3 {
            s.record(Outcome::Failed("timeout".into()), range(), now);
        }
        assert_eq!(s.poll.as_secs(), 512);
        assert!(s.usable().is_none());
        assert_eq!(s.state(), SourceState::Unreachable);
        assert_eq!(s.view("x", false).answered, 1);
    }

    #[test]
    fn kiss_codes() {
        let mut s = source();
        let now = Instant::now();
        s.record(Outcome::Kiss(*b"RATE"), range(), now);
        assert_eq!(
            (s.state(), s.poll.as_secs()),
            (SourceState::RateLimited, 256)
        );
        s.record(Outcome::Kiss(*b"DENY"), range(), now);
        assert_eq!(s.state(), SourceState::Refused);
        assert_eq!(s.refused.as_deref(), Some("refused access (DENY)"));
    }
}
