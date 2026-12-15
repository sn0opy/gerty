mod common;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use gerty::ntp::packet::{MODE_SERVER, Packet, Timestamp, system_unix_nanos};
use gerty::ntp::source::{SourceState, SourceView};
use gerty::ntp::sync::sync_loop;
use gerty::state::AppState;
use tokio::net::UdpSocket;

#[derive(Clone, Copy)]
enum Behaviour {
    Offset(i128),
    Kiss(&'static [u8; 4]),
}

async fn fake_server(behaviour: Behaviour) -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buf = [0u8; 128];
        loop {
            let (len, src) = socket.recv_from(&mut buf).await.unwrap();
            let req = Packet::decode(&buf[..len]).unwrap();
            let mut resp = Packet {
                version: 4,
                mode: MODE_SERVER,
                origin_ts: req.transmit_ts,
                ..Packet::default()
            };
            match behaviour {
                Behaviour::Offset(offset_ns) => {
                    let now = Timestamp::from_unix_nanos(system_unix_nanos() + offset_ns);
                    resp.stratum = 1;
                    resp.ref_id = *b"GPS\0";
                    (resp.receive_ts, resp.transmit_ts) = (now, now);
                }
                Behaviour::Kiss(code) => resp.ref_id = *code,
            }
            socket.send_to(&resp.encode(), src).await.unwrap();
        }
    });
    addr
}

async fn wait_for(state: &AppState, done: impl Fn(&[SourceView]) -> bool) -> Vec<SourceView> {
    for _ in 0..100 {
        let views = state.ntp_sources.get();
        if done(&views) {
            return views;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("timed out; sources: {:#?}", state.ntp_sources.get());
}

fn state_of(views: &[SourceView], name: &str) -> Option<SourceState> {
    views.iter().find(|v| v.name == name).map(|v| v.state)
}

#[tokio::test]
async fn follows_agreeing_servers_and_respects_kiss_codes() {
    const MS: i128 = 1_000_000;
    let good = fake_server(Behaviour::Offset(0)).await.to_string();
    let close = fake_server(Behaviour::Offset(3 * MS)).await.to_string();
    let far = fake_server(Behaviour::Offset(60_000 * MS))
        .await
        .to_string();
    let busy = fake_server(Behaviour::Kiss(b"RATE")).await.to_string();
    let denied = fake_server(Behaviour::Kiss(b"DENY")).await.to_string();

    let state: Arc<AppState> = common::setup();
    state
        .update_shared(|shared| {
            shared.ntp.upstreams = vec![
                good.clone(),
                close.clone(),
                far.clone(),
                busy.clone(),
                denied.clone(),
            ];
            shared.ntp.pools = Vec::new();
            Ok(())
        })
        .unwrap();
    tokio::spawn(sync_loop(state.clone()));

    let views = wait_for(&state, |v| {
        v.iter().all(|s| s.state != SourceState::Pending) && state.clock.current().is_some()
    })
    .await;
    let in_use = state_of(&views, &good).unwrap();
    let other = state_of(&views, &close).unwrap();
    let mut pair = [in_use, other];
    pair.sort_by_key(|s| *s != SourceState::InUse);
    assert_eq!(pair, [SourceState::InUse, SourceState::Agrees]);
    assert_eq!(state_of(&views, &far), Some(SourceState::Disagrees));
    assert_eq!(state_of(&views, &busy), Some(SourceState::RateLimited));
    let refused = views.iter().find(|v| v.name == denied).unwrap();
    assert_eq!(
        (refused.state, refused.address.as_deref()),
        (SourceState::Refused, None)
    );
    let busy_view = views.iter().find(|v| v.name == busy).unwrap();
    assert_eq!(busy_view.poll_secs, Some(256));

    let synced = state.clock.current().unwrap();
    assert!(synced.offset_ms.abs() < 10.0, "{synced:?}");

    let added = fake_server(Behaviour::Offset(MS)).await.to_string();
    state
        .update_shared(|shared| {
            shared.ntp.upstreams.retain(|u| *u != denied);
            shared.ntp.upstreams.push(added.clone());
            Ok(())
        })
        .unwrap();
    let views = wait_for(&state, |v| {
        state_of(v, &added) == Some(SourceState::Agrees)
            || state_of(v, &added) == Some(SourceState::InUse)
    })
    .await;
    assert_eq!(state_of(&views, &denied), None);
    assert!(views.iter().find(|v| v.name == good).unwrap().polled >= 1);
}
