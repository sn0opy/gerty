use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Instant;

use anyhow::Result;
use tokio::task::JoinSet;
use tokio::time::sleep_until;
use tracing::{debug, info, warn};

use super::client::{measure, resolve};
use super::clock::SyncInfo;
use super::select::StepGuard;
use super::source::Sample;
use super::sources::Sources;
use crate::state::AppState;

/// Keeps measuring the configured servers and pools and follows the time most of them agree on.
pub async fn sync_loop(state: Arc<AppState>) -> Result<()> {
    let mut changes = state.config_changes();
    let mut config = state.config().shared.ntp.clone();
    let mut sources = Sources::new(&config, Instant::now());
    let mut steps = StepGuard::default();
    let mut following: Option<SocketAddr> = None;
    loop {
        lookup_due(&mut sources).await;
        poll_due(&mut sources).await;

        let chosen = sources.select(|s| {
            steps
                .accept(s.at_ns + s.offset_ns, s.at)
                .inspect_err(|jump| {
                    warn!("NTP: time jumped by {jump:?}; waiting for it to persist")
                })
                .is_ok()
        });
        match chosen {
            Some((addr, sample)) => {
                if following != Some(addr) {
                    info!(
                        "NTP synced to {addr} (stratum {}, offset {:.3} ms, delay {:.3} ms)",
                        sample.stratum,
                        sample.offset_ns as f64 / 1e6,
                        sample.delay_ns as f64 / 1e6
                    );
                }
                state.clock.set(sync_info(addr, &sample));
                following = Some(addr);
            }
            None if following.take().is_some() => {
                warn!("NTP: no majority of servers agrees on the time; keeping the previous one");
            }
            None => {}
        }
        state.ntp_sources.set(sources.views());

        let wake = sources.next_wake();
        tokio::select! {
            () = sleep_until_opt(wake) => {}
            _ = changes.changed() => {
                let next = state.config().shared.ntp.clone();
                if next != config {
                    debug!("NTP: configuration changed");
                    sources.reconfigure(&next, Instant::now());
                    config = next;
                }
            }
        }
    }
}

async fn sleep_until_opt(at: Option<Instant>) {
    match at {
        Some(at) => sleep_until(at.into()).await,
        None => std::future::pending().await,
    }
}

async fn lookup_due(sources: &mut Sources) {
    let mut lookups = JoinSet::new();
    for (entry, name) in sources.to_resolve(Instant::now()) {
        lookups.spawn(async move { (entry, resolve(&name).await.map_err(|e| format!("{e:#}"))) });
    }
    for (entry, result) in lookups.join_all().await {
        sources.resolved(entry, result, Instant::now());
    }
}

async fn poll_due(sources: &mut Sources) {
    let mut polls = JoinSet::new();
    for (entry, addr) in sources.due(Instant::now()) {
        polls.spawn(async move { (entry, addr, measure(addr).await) });
    }
    for (entry, addr, outcome) in polls.join_all().await {
        sources.record(entry, addr, outcome, Instant::now());
    }
}

fn sync_info(addr: SocketAddr, s: &Sample) -> SyncInfo {
    let delay = s.delay_ns as f64 / 1e9;
    let ref_id = match addr.ip() {
        IpAddr::V4(v4) => v4.octets(),
        IpAddr::V6(v6) => {
            let o = v6.octets();
            [o[0], o[1], o[2], o[3]]
        }
    };
    SyncInfo {
        source: addr.to_string(),
        stratum: s.stratum,
        ref_id,
        offset_ms: s.offset_ns as f64 / 1e6,
        delay_ms: delay * 1e3,
        root_delay: s.root_delay + delay,
        root_dispersion: s.root_dispersion + delay / 2.0,
        offset_ns: s.offset_ns,
        synced_at_ns: s.at_ns,
        synced_at: s.at,
    }
}
