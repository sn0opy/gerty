mod common;

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use common::dns::{ask_from, first_a};
use common::setup;
use gerty::config::{Forward, Upstream, UpstreamStrategy};
use gerty::state::AppState;
use hickory_proto::op::{Message, MessageType};
use hickory_proto::rr::rdata::A;
use hickory_proto::rr::{RData, Record, RecordType};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};
use tokio::sync::mpsc;

const CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
const ANSWER: Ipv4Addr = Ipv4Addr::new(192, 0, 2, 7);

fn reply_to(query: &[u8], truncated: bool) -> Vec<u8> {
    let query = Message::from_vec(query).unwrap();
    let mut resp = query.clone();
    resp.metadata.message_type = MessageType::Response;
    resp.metadata.recursion_available = true;
    if truncated {
        resp.metadata.truncation = true;
    } else {
        resp.answers.push(Record::from_rdata(
            query.queries[0].name.clone(),
            300,
            RData::A(A(ANSWER)),
        ));
    }
    resp.to_vec().unwrap()
}

struct FakeUdp {
    addr: SocketAddr,
    queries: Arc<AtomicUsize>,
}

async fn fake_udp(delay: Duration, truncated: bool) -> FakeUdp {
    let socket = Arc::new(UdpSocket::bind("127.0.0.1:0").await.unwrap());
    let addr = socket.local_addr().unwrap();
    let queries = Arc::new(AtomicUsize::new(0));
    let counter = queries.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 1500];
        loop {
            let (len, peer) = socket.recv_from(&mut buf).await.unwrap();
            counter.fetch_add(1, Ordering::Relaxed);
            let resp = reply_to(&buf[..len], truncated);
            let socket = socket.clone();
            tokio::spawn(async move {
                tokio::time::sleep(delay).await;
                socket.send_to(&resp, peer).await.unwrap();
            });
        }
    });
    FakeUdp { addr, queries }
}

/// Answers pipelined queries in reverse order of arrival, in batches of `batch`.
async fn fake_tcp(listener: TcpListener, batch: usize) -> Arc<AtomicUsize> {
    let connections = Arc::new(AtomicUsize::new(0));
    let counter = connections.clone();
    tokio::spawn(async move {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            counter.fetch_add(1, Ordering::Relaxed);
            let (mut reader, mut writer) = stream.into_split();
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<u8>>();
            tokio::spawn(async move {
                while let Ok(len) = reader.read_u16().await {
                    let mut query = vec![0u8; usize::from(len)];
                    reader.read_exact(&mut query).await.unwrap();
                    tx.send(query).unwrap();
                }
            });
            tokio::spawn(async move {
                let mut held = Vec::new();
                while let Some(query) = rx.recv().await {
                    held.push(query);
                    if held.len() < batch {
                        continue;
                    }
                    for query in held.drain(..).rev() {
                        let resp = reply_to(&query, false);
                        writer.write_u16(resp.len() as u16).await.unwrap();
                        writer.write_all(&resp).await.unwrap();
                    }
                }
            });
        }
    });
    connections
}

fn use_upstreams(state: &AppState, upstreams: Vec<Upstream>, cache_mib: u32) {
    state
        .update_shared(|shared| {
            shared.dns.upstreams = upstreams;
            shared.dns.cache_size_mib = cache_mib;
            Ok(())
        })
        .unwrap();
}

fn use_strategy(state: &AppState, upstreams: &[&FakeUdp], strategy: UpstreamStrategy) {
    state
        .update_shared(|shared| {
            shared.dns.upstreams = upstreams.iter().map(|u| Upstream::Udp(u.addr)).collect();
            shared.dns.upstream_strategy = strategy;
            shared.dns.cache_size_mib = 0;
            Ok(())
        })
        .unwrap();
}

async fn ask(state: &AppState, name: &str) -> Message {
    ask_from(state, CLIENT, name, RecordType::A).await
}

#[tokio::test]
async fn repeated_queries_come_from_the_cache() {
    let state = setup();
    let upstream = fake_udp(Duration::ZERO, false).await;
    use_upstreams(&state, vec![Upstream::Udp(upstream.addr)], 4);

    assert_eq!(first_a(&ask(&state, "cached.example").await), Some(ANSWER));
    let again = ask(&state, "CACHED.example").await;
    assert_eq!(first_a(&again), Some(ANSWER));
    assert_eq!(again.queries[0].name.to_ascii(), "CACHED.example.");
    assert!(again.edns.is_none());
    assert!(again.answers[0].ttl <= 300);
    assert_eq!(upstream.queries.load(Ordering::Relaxed), 1);

    let counts = state.dns_stats.summary(5).counts;
    assert_eq!((counts.forwarded, counts.cached), (1, 1));
    assert_eq!(state.forwarder.cache_status().entries, 1);
}

#[tokio::test]
async fn cache_can_be_disabled_and_is_flushed_on_upstream_change() {
    let state = setup();
    let first = fake_udp(Duration::ZERO, false).await;
    use_upstreams(&state, vec![Upstream::Udp(first.addr)], 4);
    ask(&state, "a.example").await;
    assert_eq!(state.forwarder.cache_status().entries, 1);

    let second = fake_udp(Duration::ZERO, false).await;
    use_upstreams(&state, vec![Upstream::Udp(second.addr)], 0);
    assert_eq!(state.forwarder.cache_status().entries, 0);
    ask(&state, "a.example").await;
    ask(&state, "a.example").await;
    assert_eq!(second.queries.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn truncated_udp_answers_are_retried_over_tcp() {
    let state = setup();
    let upstream = fake_udp(Duration::ZERO, true).await;
    let listener = TcpListener::bind(upstream.addr).await.unwrap();
    fake_tcp(listener, 1).await;
    use_upstreams(&state, vec![Upstream::Udp(upstream.addr)], 4);

    let resp = ask(&state, "big.example").await;
    assert!(!resp.metadata.truncation);
    assert_eq!(first_a(&resp), Some(ANSWER));
}

#[tokio::test]
async fn tcp_upstream_pipelines_on_one_connection() {
    let state = setup();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let connections = fake_tcp(listener, 5).await;
    use_upstreams(&state, vec![Upstream::Tcp(addr)], 0);

    let tasks: Vec<_> = (0..5)
        .map(|i| {
            let state = state.clone();
            tokio::spawn(async move {
                let name = format!("p{i}.example");
                (ask(&state, &name).await, name)
            })
        })
        .collect();
    for task in tasks {
        let (resp, name) = task.await.unwrap();
        assert_eq!(resp.queries[0].name.to_ascii(), format!("{name}."));
        assert_eq!(first_a(&resp), Some(ANSWER));
    }
    assert_eq!(connections.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn dead_upstreams_are_skipped_and_the_fastest_preferred() {
    let state = setup();
    let dead = UdpSocket::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap();
    let slow = fake_udp(Duration::from_millis(40), false).await;
    let fast = fake_udp(Duration::ZERO, false).await;
    use_upstreams(
        &state,
        vec![
            Upstream::Udp(dead),
            Upstream::Udp(slow.addr),
            Upstream::Udp(fast.addr),
        ],
        0,
    );

    for i in 0..40 {
        assert_eq!(
            first_a(&ask(&state, &format!("n{i}.example")).await),
            Some(ANSWER)
        );
    }
    let (slow_queries, fast_queries) = (
        slow.queries.load(Ordering::Relaxed),
        fast.queries.load(Ordering::Relaxed),
    );
    assert!(
        fast_queries >= 35,
        "fast {fast_queries}, slow {slow_queries}"
    );

    let status = state.forwarder.upstream_status();
    assert!(!status[0].healthy);
    assert!(status[2].preferred);
    assert!(status[2].avg_ms.unwrap() < status[1].avg_ms.unwrap());
}

#[tokio::test]
async fn round_robin_spreads_queries_evenly() {
    let state = setup();
    let upstreams = [
        fake_udp(Duration::ZERO, false).await,
        fake_udp(Duration::ZERO, false).await,
        fake_udp(Duration::ZERO, false).await,
    ];
    use_strategy(&state, &upstreams.each_ref(), UpstreamStrategy::RoundRobin);
    for i in 0..30 {
        assert_eq!(
            first_a(&ask(&state, &format!("r{i}.example")).await),
            Some(ANSWER)
        );
    }
    for upstream in &upstreams {
        assert_eq!(upstream.queries.load(Ordering::Relaxed), 10);
    }
    assert!(
        state
            .forwarder
            .upstream_status()
            .iter()
            .all(|s| !s.preferred)
    );
}

#[tokio::test]
async fn parallel_takes_the_first_answer() {
    let state = setup();
    let dead = FakeUdp {
        addr: UdpSocket::bind("127.0.0.1:0")
            .await
            .unwrap()
            .local_addr()
            .unwrap(),
        queries: Arc::default(),
    };
    let slow = fake_udp(Duration::from_millis(500), false).await;
    let fast = fake_udp(Duration::ZERO, false).await;
    use_strategy(&state, &[&dead, &slow, &fast], UpstreamStrategy::Parallel);

    let started = std::time::Instant::now();
    assert_eq!(first_a(&ask(&state, "race.example").await), Some(ANSWER));
    assert!(started.elapsed() < Duration::from_millis(400));
    assert_eq!(slow.queries.load(Ordering::Relaxed), 1);
    assert_eq!(fast.queries.load(Ordering::Relaxed), 1);

    // The losers still finish: the slow one is measured, the dead one counted as failed.
    tokio::time::sleep(Duration::from_millis(2300)).await;
    let status = state.forwarder.upstream_status();
    assert_eq!(status[0].failed, 1);
    assert_eq!(status[1].answered, 1);

    state
        .update_shared(|shared| {
            shared.dns.upstream_strategy = UpstreamStrategy::InOrder;
            Ok(())
        })
        .unwrap();
    assert_eq!(state.forwarder.upstream_status()[1].answered, 1);
}

#[tokio::test]
async fn forwarded_domains_use_their_own_upstreams() {
    let state = setup();
    let default = fake_udp(Duration::ZERO, false).await;
    let router = fake_udp(Duration::ZERO, false).await;
    let nested = fake_udp(Duration::ZERO, false).await;
    state
        .update_shared(|shared| {
            shared.dns.upstreams = vec![Upstream::Udp(default.addr)];
            shared.dns.forwards = vec![
                Forward {
                    domain: "fritz.box".into(),
                    upstreams: vec![Upstream::Udp(router.addr)],
                },
                Forward {
                    domain: "guest.fritz.box".into(),
                    upstreams: vec![Upstream::Udp(nested.addr)],
                },
            ];
            Ok(())
        })
        .unwrap();

    for name in [
        "foobar.FRITZ.box",
        "fritz.box",
        "a.guest.fritz.box",
        "notfritz.box",
    ] {
        assert_eq!(first_a(&ask(&state, name).await), Some(ANSWER), "{name}");
    }
    let count = |u: &FakeUdp| u.queries.load(Ordering::Relaxed);
    assert_eq!((count(&router), count(&nested), count(&default)), (2, 1, 1));

    let status = state.forwarder.upstream_status();
    let domains: Vec<_> = status.iter().map(|s| s.domain.as_deref()).collect();
    assert_eq!(domains, [None, Some("guest.fritz.box"), Some("fritz.box")]);
}
