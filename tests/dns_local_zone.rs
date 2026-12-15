mod common;

use std::net::Ipv4Addr;

use common::*;
use gerty::dns::zone;
use gerty::state::AppState;
use hickory_proto::op::{Message, Query, ResponseCode};
use hickory_proto::rr::{Name, RData, RecordType};

fn ask(state: &AppState, name: &str, qtype: RecordType) -> Option<Message> {
    let mut query = Message::query();
    query.add_query(Query::query(Name::from_ascii(name).unwrap(), qtype));
    zone::answer(&state.config(), &state.leases.read(), &query)
}

fn reverse_name(ip: Ipv4Addr) -> String {
    let [a, b, c, d] = ip.octets();
    format!("{d}.{c}.{b}.{a}.in-addr.arpa.")
}

#[test]
fn answers_a_and_ptr_for_leased_hostnames() {
    let state = setup();
    let ip = lease_ip(&state, mac(8), Some("Desk Top"));

    let resp = ask(&state, "desk-top.lan.", RecordType::A).unwrap();
    assert!(matches!(&resp.answers[0].data, RData::A(a) if a.0 == ip));

    let resp = ask(&state, &reverse_name(ip), RecordType::PTR).unwrap();
    assert!(matches!(&resp.answers[0].data, RData::PTR(p) if p.0.to_ascii() == "desk-top.lan."));
}

#[test]
fn answers_ptr_for_reservations() {
    let state = setup();
    let resp = ask(&state, "10.1.168.192.in-addr.arpa.", RecordType::PTR).unwrap();
    assert!(matches!(&resp.answers[0].data, RData::PTR(p) if p.0.to_ascii() == "nas.lan."));

    let resp = ask(&state, "nas.lan.", RecordType::AAAA).unwrap();
    assert!(resp.answers.is_empty());
    assert_eq!(resp.metadata.response_code, ResponseCode::NoError);
}

#[test]
fn unknown_local_names_are_nxdomain_and_foreign_names_are_not_ours() {
    let state = setup();
    let resp = ask(&state, "nope.lan.", RecordType::A).unwrap();
    assert_eq!(resp.metadata.response_code, ResponseCode::NXDomain);
    assert!(ask(&state, "example.com.", RecordType::A).is_none());
}

#[test]
fn released_leases_disappear_from_dns() {
    let state = setup();
    let ip = lease_ip(&state, mac(9), Some("gone"));
    let release = msg(mac(9), dhcproto::v4::MessageType::Release, ip, vec![]);
    assert!(send(&state, &release).is_none());
    let resp = ask(&state, "gone.lan.", RecordType::A).unwrap();
    assert_eq!(resp.metadata.response_code, ResponseCode::NXDomain);
}
