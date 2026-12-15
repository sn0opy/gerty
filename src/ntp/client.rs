use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use tokio::net::lookup_host;
use tokio::time::{sleep, timeout};

use super::packet::{
    MODE_CLIENT, MODE_SERVER, Packet, Timestamp, short_to_secs, system_unix_nanos,
};
use super::source::{Outcome, Sample};
use crate::util::connected_udp;

const SAMPLES_PER_POLL: usize = 3;
const REPLY_TIMEOUT: Duration = Duration::from_secs(3);
const LOOKUP_TIMEOUT: Duration = Duration::from_secs(10);
/// chrony's default `maxdistance`: beyond it a server cannot vouch for its time.
const MAX_ROOT_DISTANCE_SECS: f64 = 3.0;

enum Reply {
    Sample(Sample),
    Kiss([u8; 4]),
}

/// Takes a few samples and keeps the one with the lowest round-trip delay.
pub async fn measure(addr: SocketAddr) -> Outcome {
    let mut best: Option<Sample> = None;
    let mut last_err = None;
    for i in 0..SAMPLES_PER_POLL {
        if i > 0 {
            sleep(Duration::from_millis(500)).await;
        }
        match query(addr).await {
            Ok(Reply::Kiss(code)) => return Outcome::Kiss(code),
            Ok(Reply::Sample(s)) if best.as_ref().is_none_or(|b| s.delay_ns < b.delay_ns) => {
                best = Some(s)
            }
            Ok(Reply::Sample(_)) => {}
            Err(e) => last_err = Some(e),
        }
    }
    match (best, last_err) {
        (Some(s), _) => Outcome::Sample(s),
        (None, Some(e)) => Outcome::Failed(format!("{e:#}")),
        (None, None) => Outcome::Failed("no samples".into()),
    }
}

/// All addresses of `host` (IPv4 first), which may carry a `:port`.
pub async fn resolve(host: &str) -> Result<Vec<SocketAddr>> {
    if let Ok(addr) = host.parse::<SocketAddr>() {
        return Ok(vec![addr]);
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, 123)]);
    }
    let (name, port) = match host.rsplit_once(':') {
        Some((name, port)) => (name, port.parse::<u16>().context("invalid port")?),
        None => (host, 123),
    };
    let mut addrs: Vec<SocketAddr> = timeout(LOOKUP_TIMEOUT, lookup_host((name, port)))
        .await
        .context("timeout")??
        .collect();
    addrs.sort_by_key(|a| !a.is_ipv4());
    addrs.dedup();
    Ok(addrs)
}

async fn query(addr: SocketAddr) -> Result<Reply> {
    let socket = connected_udp(addr).await?;

    // A random transmit timestamp reveals nothing about our clock and is what an off-path
    // attacker would have to guess to get a forged answer accepted.
    let request = Packet {
        version: 4,
        mode: MODE_CLIENT,
        transmit_ts: Timestamp(rand::random()),
        ..Packet::default()
    };
    let t1 = system_unix_nanos();
    socket.send(&request.encode()).await?;

    let mut buf = [0u8; 128];
    let len = timeout(REPLY_TIMEOUT, socket.recv(&mut buf))
        .await
        .context("timeout")??;
    let t4 = system_unix_nanos();
    let at = Instant::now();
    let resp = Packet::decode(&buf[..len]).context("short packet")?;

    ensure!(resp.mode == MODE_SERVER, "unexpected mode {}", resp.mode);
    ensure!(
        resp.origin_ts == request.transmit_ts,
        "origin timestamp mismatch"
    );
    if resp.stratum == 0 {
        return Ok(Reply::Kiss(resp.ref_id));
    }
    ensure!(
        resp.stratum <= 15,
        "server unsynchronised (stratum {})",
        resp.stratum
    );
    ensure!(resp.leap != 3, "server clock not synchronised");
    ensure!(
        resp.receive_ts.0 != 0 && resp.transmit_ts.0 != 0,
        "empty timestamps"
    );
    let root_distance = short_to_secs(resp.root_delay) / 2.0 + short_to_secs(resp.root_dispersion);
    ensure!(
        root_distance <= MAX_ROOT_DISTANCE_SECS,
        "too far from a reference clock (root distance {root_distance:.3} s)"
    );

    let t2 = resp.receive_ts.to_unix_nanos(t1);
    let t3 = resp.transmit_ts.to_unix_nanos(t4);
    Ok(Reply::Sample(Sample {
        offset_ns: ((t2 - t1) + (t3 - t4)) / 2,
        delay_ns: ((t4 - t1) - (t3 - t2)).max(0),
        stratum: resp.stratum,
        root_delay: short_to_secs(resp.root_delay),
        root_dispersion: short_to_secs(resp.root_dispersion),
        at_ns: t4,
        at,
    }))
}
