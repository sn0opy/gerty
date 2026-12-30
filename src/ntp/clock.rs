use std::sync::RwLock;
use std::time::Instant;

use schemars::JsonSchema;
use serde::Serialize;

use super::packet::system_unix_nanos;
use crate::util::{read, write};

/// Assumed frequency error of the local clock between upstream polls.
const DRIFT_PPM: f64 = 15.0;
/// After this long without an upstream sync we report ourselves unsynchronised.
pub const MAX_SYNC_AGE_SECS: f64 = 86_400.0;

#[derive(Clone, Debug, Serialize, JsonSchema)]
pub struct SyncInfo {
    pub source: String,
    pub stratum: u8,
    pub ref_id: [u8; 4],
    pub offset_ms: f64,
    pub delay_ms: f64,
    /// Upstream root delay + our delay to it, seconds.
    pub root_delay: f64,
    /// Upstream root dispersion + our measurement error, seconds.
    pub root_dispersion: f64,
    #[serde(skip)]
    pub offset_ns: i128,
    #[serde(skip)]
    pub synced_at_ns: i128,
    #[serde(skip)]
    pub synced_at: Instant,
}

impl SyncInfo {
    pub fn age_secs(&self) -> f64 {
        self.synced_at.elapsed().as_secs_f64()
    }

    pub fn served_stratum(&self) -> u8 {
        self.stratum.saturating_add(1).min(15)
    }

    /// Counted on from the sync with the monotonic clock, so that steps of the system clock
    /// in between don't reach clients.
    fn now_ns(&self) -> i128 {
        self.synced_at_ns + self.offset_ns + self.synced_at.elapsed().as_nanos() as i128
    }

    pub fn dispersion_now(&self) -> f64 {
        self.root_dispersion + self.age_secs().max(0.0) * DRIFT_PPM * 1e-6
    }
}

/// Our best estimate of true time: the system clock at the last sync plus the measured
/// upstream offset.
#[derive(Default)]
pub struct ClockState(RwLock<Option<SyncInfo>>);

impl ClockState {
    pub fn now_ns(&self) -> i128 {
        read(&self.0)
            .as_ref()
            .map_or_else(system_unix_nanos, SyncInfo::now_ns)
    }

    pub fn current(&self) -> Option<SyncInfo> {
        read(&self.0)
            .clone()
            .filter(|s| s.age_secs() < MAX_SYNC_AGE_SECS)
    }

    pub fn set(&self, info: SyncInfo) {
        *write(&self.0) = Some(info);
    }
}
