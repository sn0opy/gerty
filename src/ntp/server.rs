use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{Context, Result};
use tokio::net::UdpSocket;
use tracing::info;

use super::clock::ClockState;
use super::limiter::{RateLimiter, Verdict};
use super::packet::{MODE_CLIENT, MODE_SERVER, Packet, Timestamp, short_from_secs};
use crate::state::AppState;

const PRECISION: i8 = -20;

pub async fn serve(state: Arc<AppState>, addr: SocketAddr) -> Result<()> {
    let socket = UdpSocket::bind(addr)
        .await
        .with_context(|| format!("binding NTP on udp/{addr}"))?;
    info!("NTP listening on udp/{addr}");
    let mut buf = [0u8; 512];
    let mut limiter = RateLimiter::default();
    loop {
        let (len, src) = socket.recv_from(&mut buf).await?;
        let received = state.clock.now_ns();
        let Some(req) = Packet::decode(&buf[..len]) else {
            continue;
        };
        if req.mode != MODE_CLIENT {
            continue;
        }
        let resp = match limiter.check(src.ip(), Instant::now()) {
            Verdict::Answer => respond(&state.clock, &req, received),
            Verdict::Kiss => rate_kiss(&req),
            Verdict::Drop => continue,
        };
        let _ = socket.send_to(&resp.encode(), src).await;
    }
}

pub fn respond(clock: &ClockState, req: &Packet, received_ns: i128) -> Packet {
    let mut resp = Packet {
        version: req.version.clamp(1, 4),
        mode: MODE_SERVER,
        poll: req.poll,
        precision: PRECISION,
        origin_ts: req.transmit_ts,
        receive_ts: Timestamp::from_unix_nanos(received_ns),
        ..Packet::default()
    };
    match clock.current() {
        Some(sync) => {
            resp.leap = 0;
            resp.stratum = sync.served_stratum();
            resp.root_delay = short_from_secs(sync.root_delay);
            resp.root_dispersion = short_from_secs(sync.dispersion_now());
            resp.ref_id = sync.ref_id;
            resp.ref_ts = Timestamp::from_unix_nanos(sync.synced_at_ns + sync.offset_ns);
        }
        None => {
            resp.leap = 3;
            resp.stratum = 16;
        }
    }
    resp.transmit_ts = Timestamp::from_unix_nanos(clock.now_ns());
    resp
}

/// RFC 5905 7.4: asks the client to poll less often, and tells it nothing about our time.
fn rate_kiss(req: &Packet) -> Packet {
    Packet {
        leap: 3,
        version: req.version.clamp(1, 4),
        mode: MODE_SERVER,
        stratum: 0,
        poll: req.poll,
        ref_id: *b"RATE",
        origin_ts: req.transmit_ts,
        ..Packet::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ntp::clock::SyncInfo;
    use crate::ntp::packet::system_unix_nanos;

    #[test]
    fn unsynchronised_until_first_sync() {
        let clock = ClockState::default();
        let req = Packet {
            version: 4,
            mode: MODE_CLIENT,
            transmit_ts: Timestamp(42),
            ..Packet::default()
        };
        let resp = respond(&clock, &req, system_unix_nanos());
        assert_eq!((resp.leap, resp.stratum), (3, 16));
        assert_eq!(resp.origin_ts, Timestamp(42));

        clock.set(SyncInfo {
            source: "192.0.2.1:123".into(),
            stratum: 3,
            ref_id: [192, 0, 2, 1],
            offset_ms: 5.0,
            delay_ms: 10.0,
            root_delay: 0.02,
            root_dispersion: 0.001,
            offset_ns: 5_000_000,
            synced_at_ns: system_unix_nanos(),
            synced_at: std::time::Instant::now(),
        });
        let resp = respond(&clock, &req, system_unix_nanos());
        assert_eq!((resp.leap, resp.stratum, resp.mode), (0, 4, MODE_SERVER));
        assert_eq!(resp.ref_id, [192, 0, 2, 1]);
    }
}
