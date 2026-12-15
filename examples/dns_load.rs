//! UDP DNS load generator.
//!
//! cargo run --release --example dns_load -- <server> <names-file> [seconds] [workers]
//!
//! Each worker keeps one query in flight on its own socket.

use std::net::SocketAddr;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use hickory_proto::op::{Message, Query};
use hickory_proto::rr::{Name, RecordType};
use tokio::net::UdpSocket;

const TIMEOUT: Duration = Duration::from_millis(500);

#[derive(Default)]
struct Totals {
    answered: AtomicU64,
    lost: AtomicU64,
}

fn query(id: u16, name: &str) -> Vec<u8> {
    let mut msg = Message::query();
    msg.metadata.id = id;
    msg.metadata.recursion_desired = true;
    msg.add_query(Query::query(
        Name::from_str(name).expect("valid name"),
        RecordType::A,
    ));
    msg.to_vec().expect("encodable query")
}

async fn worker(
    server: SocketAddr,
    queries: Arc<Vec<Vec<u8>>>,
    offset: usize,
    until: Instant,
    totals: Arc<Totals>,
) -> Vec<u32> {
    let socket = UdpSocket::bind("127.0.0.1:0").await.expect("bind");
    socket.connect(server).await.expect("connect");
    let mut latencies = Vec::new();
    let mut buf = [0u8; 1500];
    let mut i = offset;
    while Instant::now() < until {
        let packet = &queries[i % queries.len()];
        i += 1;
        let sent = Instant::now();
        socket.send(packet).await.expect("send");
        match tokio::time::timeout(TIMEOUT, socket.recv(&mut buf)).await {
            Ok(Ok(_)) => {
                latencies.push(u32::try_from(sent.elapsed().as_micros()).unwrap_or(u32::MAX));
                totals.answered.fetch_add(1, Ordering::Relaxed);
            }
            _ => {
                totals.lost.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
    latencies
}

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    assert!(
        args.len() >= 2,
        "usage: dns_load <server> <names-file> [seconds] [workers]"
    );
    let server: SocketAddr = args[0].parse().expect("server address");
    let seconds: u64 = args.get(2).map_or(10, |s| s.parse().expect("seconds"));
    let workers: usize = args.get(3).map_or(64, |s| s.parse().expect("workers"));

    let names = std::fs::read_to_string(&args[1]).expect("readable names file");
    let queries: Arc<Vec<Vec<u8>>> = Arc::new(
        names
            .lines()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .enumerate()
            .map(|(i, n)| query(i as u16, n))
            .collect(),
    );
    assert!(!queries.is_empty(), "names file is empty");

    let totals = Arc::new(Totals::default());
    let started = Instant::now();
    let until = started + Duration::from_secs(seconds);
    let tasks: Vec<_> = (0..workers)
        .map(|w| {
            let offset = w * queries.len() / workers;
            tokio::spawn(worker(
                server,
                queries.clone(),
                offset,
                until,
                totals.clone(),
            ))
        })
        .collect();

    let mut latencies = Vec::new();
    for task in tasks {
        latencies.extend(task.await.expect("worker"));
    }
    let elapsed = started.elapsed().as_secs_f64();
    latencies.sort_unstable();
    let percentile = |p: f64| {
        latencies
            .get(((latencies.len() as f64 * p) as usize).min(latencies.len().saturating_sub(1)))
            .copied()
            .unwrap_or(0)
    };

    let answered = totals.answered.load(Ordering::Relaxed);
    println!("workers:  {workers}, {} distinct names", queries.len());
    println!(
        "answered: {answered} in {elapsed:.1}s = {:.0} q/s",
        answered as f64 / elapsed
    );
    println!("lost:     {}", totals.lost.load(Ordering::Relaxed));
    println!(
        "latency:  p50 {} µs, p99 {} µs, max {} µs",
        percentile(0.5),
        percentile(0.99),
        latencies.last().copied().unwrap_or(0)
    );
}
