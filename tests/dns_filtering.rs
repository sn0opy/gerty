mod common;

use std::net::{IpAddr, Ipv4Addr};

use common::dns::{ask_from, ask_name_from, first_a};
use common::*;
use gerty::config::{BlockingMode, Rewrite};
use gerty::dns::filter::ListRules;
use gerty::state::AppState;
use hickory_proto::op::{Message, ResponseCode};
use hickory_proto::rr::{Label, Name, RData, RecordType};

const LAN_CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 168, 1, 50));
const INTERNET_CLIENT: IpAddr = IpAddr::V4(Ipv4Addr::new(203, 0, 113, 9));

fn filtered_state() -> std::sync::Arc<AppState> {
    let state = setup();
    state
        .update_shared(|shared| {
            shared.dns.upstreams = vec!["127.0.0.1".parse().unwrap()];
            let f = &mut shared.filtering;
            f.allowlist = vec!["good.ads.example".into()];
            f.blocklist = vec!["*.tracker.example".into()];
            f.rewrites = vec![
                rewrite("*.home.example", "192.168.1.20"),
                rewrite("printer.home.example", "192.168.1.21"),
                rewrite("alias.home.example", "nas.lan"),
                rewrite("v6.home.example", "fd00::1"),
            ];
            Ok(())
        })
        .unwrap();
    let (rules, _) = ListRules::compile(
        [("test-list".to_string(), "||ads.example^\n".as_bytes())],
        0,
    );
    state.filter.install_lists(rules, Vec::new());
    state
}

fn rewrite(domain: &str, answer: &str) -> Rewrite {
    Rewrite {
        domain: domain.into(),
        answer: answer.into(),
    }
}

async fn ask(state: &AppState, name: &str, qtype: RecordType) -> Message {
    ask_from(state, LAN_CLIENT, name, qtype).await
}

#[tokio::test]
async fn blocks_listed_domains_with_null_ip() {
    let state = filtered_state();
    let resp = ask(&state, "x.ads.example.", RecordType::A).await;
    assert_eq!(first_a(&resp), Some(Ipv4Addr::UNSPECIFIED));
    assert_eq!(resp.answers[0].ttl, 10);
    let resp = ask(&state, "a.tracker.example.", RecordType::AAAA).await;
    assert!(matches!(&resp.answers[0].data, RData::AAAA(a) if a.0.is_unspecified()));
}

#[tokio::test]
async fn blocked_ttl_applies_to_answers_and_negative_caching() {
    let state = filtered_state();
    state
        .update_shared(|s| {
            s.filtering.blocked_ttl = 300;
            Ok(())
        })
        .unwrap();
    let resp = ask(&state, "x.ads.example.", RecordType::A).await;
    assert_eq!(resp.answers[0].ttl, 300);

    let resp = ask(&state, "x.ads.example.", RecordType::TXT).await;
    assert_eq!(resp.metadata.response_code, ResponseCode::NoError);
    assert!(resp.answers.is_empty());
    assert!(matches!(&resp.authorities[0].data, RData::SOA(soa) if soa.minimum == 300));
    assert_eq!(resp.authorities[0].ttl, 300);
}

#[tokio::test]
async fn odd_labels_do_not_slip_past_the_lists() {
    let state = filtered_state();
    for first in ["-x", "*", "a b", "X\\Y"] {
        let labels =
            [first, "ADS", "example"].map(|l| Label::from_raw_bytes(l.as_bytes()).unwrap());
        let name = Name::from_labels(labels).unwrap();
        let resp = ask_name_from(&state, LAN_CLIENT, name, RecordType::A).await;
        assert_eq!(first_a(&resp), Some(Ipv4Addr::UNSPECIFIED), "{first}");
    }
}

#[tokio::test]
async fn allowlist_overrides_lists() {
    let state = filtered_state();
    let resp = ask(&state, "good.ads.example.", RecordType::A).await;
    assert_ne!(first_a(&resp), Some(Ipv4Addr::UNSPECIFIED));
}

#[tokio::test]
async fn nxdomain_mode_and_pause() {
    let state = filtered_state();
    state
        .update_shared(|s| {
            s.filtering.blocking_mode = BlockingMode::NxDomain;
            Ok(())
        })
        .unwrap();
    let resp = ask(&state, "ads.example.", RecordType::A).await;
    assert_eq!(resp.metadata.response_code, ResponseCode::NXDomain);

    state
        .update_shared(|s| {
            s.filtering.paused_until = Some(u64::MAX);
            Ok(())
        })
        .unwrap();
    let resp = ask(&state, "ads.example.", RecordType::A).await;
    assert_ne!(resp.metadata.response_code, ResponseCode::NXDomain);
}

#[tokio::test]
async fn wildcard_and_exact_rewrites() {
    let state = filtered_state();
    let resp = ask(&state, "anything.home.example.", RecordType::A).await;
    assert_eq!(first_a(&resp), Some(Ipv4Addr::new(192, 168, 1, 20)));
    let resp = ask(&state, "printer.home.example.", RecordType::A).await;
    assert_eq!(first_a(&resp), Some(Ipv4Addr::new(192, 168, 1, 21)));

    let resp = ask(&state, "v6.home.example.", RecordType::A).await;
    assert_eq!(resp.metadata.response_code, ResponseCode::NoError);
    assert!(resp.answers.is_empty(), "rewritten name has no A record");
}

#[tokio::test]
async fn cname_rewrite_resolves_local_target() {
    let state = filtered_state();
    let resp = ask(&state, "alias.home.example.", RecordType::A).await;
    assert!(matches!(&resp.answers[0].data, RData::CNAME(c) if c.0.to_ascii() == "nas.lan."));
    assert_eq!(first_a(&resp), Some(Ipv4Addr::new(192, 168, 1, 10)));
}

#[tokio::test]
async fn internet_clients_get_neither_rewrites_nor_recursion() {
    let state = filtered_state();
    let resp = ask_from(
        &state,
        INTERNET_CLIENT,
        "anything.home.example.",
        RecordType::A,
    )
    .await;
    assert_eq!(resp.metadata.response_code, ResponseCode::Refused);
}

#[tokio::test]
async fn records_stats() {
    let state = filtered_state();
    ask(&state, "x.ads.example.", RecordType::A).await;
    ask(&state, "x.ads.example.", RecordType::A).await;
    ask(&state, "nas.lan.", RecordType::A).await;
    let summary = state.dns_stats.summary(5);
    assert_eq!(summary.counts.total, 3);
    assert_eq!(summary.counts.blocked, 2);
    assert_eq!(summary.counts.local, 1);
    assert_eq!(summary.top_blocked[0], ("x.ads.example".to_string(), 2));
    assert_eq!(summary.top_clients[0], (LAN_CLIENT, 3));
}
