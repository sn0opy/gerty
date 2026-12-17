mod common;

use std::net::Ipv4Addr;

use common::*;
use dhcproto::v4::{DhcpOption, Message, MessageType, OptionCode};
use dhcproto::{Decodable, Encodable};
use gerty::config::{Reservation, Servers};
use gerty::dhcp::handle;
use gerty::leases::LeaseState;
use ipnet::Ipv4Net;

#[test]
fn full_exchange_hands_out_distinct_addresses_with_options() {
    let state = setup();
    let offer = send(&state, &msg(mac(1), MessageType::Discover, UNSPEC, vec![])).unwrap();
    let bytes = offer.to_vec().unwrap();
    let offer = Message::from_bytes(&bytes).unwrap();
    assert_eq!(offer.yiaddr(), Ipv4Addr::new(192, 168, 1, 100));
    let opts = offer.opts();
    assert!(
        matches!(opts.get(OptionCode::ServerIdentifier), Some(DhcpOption::ServerIdentifier(ip)) if *ip == SERVER)
    );
    assert!(matches!(
        opts.get(OptionCode::AddressLeaseTime),
        Some(DhcpOption::AddressLeaseTime(3600))
    ));
    assert!(
        matches!(opts.get(OptionCode::Router), Some(DhcpOption::Router(r)) if r == &[Ipv4Addr::new(192, 168, 1, 1)])
    );
    assert!(
        matches!(opts.get(OptionCode::NtpServers), Some(DhcpOption::NtpServers(r)) if r == &[SERVER])
    );
    assert!(
        matches!(opts.get(OptionCode::DomainName), Some(DhcpOption::DomainName(d)) if d == "lan")
    );

    // A second client must not get the address that is on offer to the first.
    let other = send(&state, &msg(mac(2), MessageType::Discover, UNSPEC, vec![])).unwrap();
    assert_eq!(other.yiaddr(), Ipv4Addr::new(192, 168, 1, 101));

    let first = lease_ip(&state, mac(1), Some("laptop"));
    assert_eq!(first, Ipv4Addr::new(192, 168, 1, 100));
    let lease = state.leases.get(first).unwrap();
    assert_eq!(lease.state, LeaseState::Active);
    assert_eq!(lease.hostname.as_deref(), Some("laptop"));

    assert_eq!(lease_ip(&state, mac(1), None), first);
}

#[test]
fn reservation_wins_and_provides_hostname() {
    let state = setup();
    let reserved = [0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0x01];
    let offer = send(
        &state,
        &msg(reserved, MessageType::Discover, UNSPEC, vec![]),
    )
    .unwrap();
    assert_eq!(offer.yiaddr(), Ipv4Addr::new(192, 168, 1, 10));
    assert!(
        matches!(offer.opts().get(OptionCode::Hostname), Some(DhcpOption::Hostname(h)) if h == "nas")
    );

    // Nobody else may take the reserved address.
    let req = msg(
        mac(9),
        MessageType::Request,
        UNSPEC,
        vec![DhcpOption::RequestedIpAddress(Ipv4Addr::new(
            192, 168, 1, 10,
        ))],
    );
    assert_eq!(kind(&send(&state, &req).unwrap()), MessageType::Nak);
}

#[test]
fn new_reservation_moves_client_on_renewal() {
    let state = setup();
    let ip = lease_ip(&state, mac(3), None);
    let revision = state.config().shared.meta.revision;
    state
        .update_shared(|s| {
            s.dhcp.reservations.upsert(Reservation {
                mac: "02:00:00:00:00:03".parse().unwrap(),
                ip: Ipv4Addr::new(192, 168, 1, 20),
                hostname: Some("printer".into()),
                comment: None,
            });
            Ok(())
        })
        .unwrap();
    let renew = send(&state, &msg(mac(3), MessageType::Request, ip, vec![])).unwrap();
    assert_eq!(kind(&renew), MessageType::Nak);
    assert_eq!(
        lease_ip(&state, mac(3), None),
        Ipv4Addr::new(192, 168, 1, 20)
    );
    assert_eq!(state.config().shared.meta.revision, revision + 1);
}

#[test]
fn listed_servers_replace_the_cluster() {
    let state = setup();
    let listed = vec![Ipv4Addr::new(192, 168, 1, 53), Ipv4Addr::new(1, 1, 1, 1)];
    state
        .update_shared(|s| {
            let subnet = &mut s.dhcp.subnets[0];
            subnet.dns_servers = Servers::Listed(listed.clone());
            subnet.ntp_servers = Servers::default();
            Ok(())
        })
        .unwrap();
    let offer = send(&state, &msg(mac(5), MessageType::Discover, UNSPEC, vec![])).unwrap();
    let opts = offer.opts();
    assert!(
        matches!(opts.get(OptionCode::DomainNameServer), Some(DhcpOption::DomainNameServer(s)) if s == &listed)
    );
    assert!(
        matches!(opts.get(OptionCode::NtpServers), Some(DhcpOption::NtpServers(s)) if s == &[SERVER])
    );
}

#[test]
fn renew_release_and_foreign_server() {
    let state = setup();
    let ip = lease_ip(&state, mac(4), None);

    let renew = send(&state, &msg(mac(4), MessageType::Request, ip, vec![])).unwrap();
    assert_eq!(kind(&renew), MessageType::Ack);
    assert_eq!(renew.ciaddr(), ip);

    let stolen = msg(mac(5), MessageType::Request, ip, vec![]);
    assert_eq!(kind(&send(&state, &stolen).unwrap()), MessageType::Nak);

    let foreign = msg(
        mac(5),
        MessageType::Request,
        UNSPEC,
        vec![
            DhcpOption::ServerIdentifier(Ipv4Addr::new(192, 168, 1, 3)),
            DhcpOption::RequestedIpAddress(Ipv4Addr::new(192, 168, 1, 150)),
        ],
    );
    assert!(send(&state, &foreign).is_none());

    assert!(send(&state, &msg(mac(4), MessageType::Release, ip, vec![])).is_none());
    assert_eq!(state.leases.get(ip).unwrap().state, LeaseState::Released);

    // The released address is free for others again.
    let discover = msg(
        mac(5),
        MessageType::Discover,
        UNSPEC,
        vec![DhcpOption::RequestedIpAddress(ip)],
    );
    assert_eq!(send(&state, &discover).unwrap().yiaddr(), ip);
}

#[test]
fn declined_address_is_skipped() {
    let state = setup();
    let decline = |ip| {
        msg(
            mac(6),
            MessageType::Decline,
            UNSPEC,
            vec![DhcpOption::RequestedIpAddress(ip)],
        )
    };
    let unsolicited = Ipv4Addr::new(192, 168, 1, 150);
    assert!(send(&state, &decline(unsolicited)).is_none());
    assert!(state.leases.get(unsolicited).is_none());

    let offered = send(&state, &msg(mac(6), MessageType::Discover, UNSPEC, vec![]))
        .unwrap()
        .yiaddr();
    assert!(send(&state, &decline(offered)).is_none());
    let next = lease_ip(&state, mac(6), None);
    assert_ne!(next, offered);
    assert!(state.leases.get(offered).is_some());
}

#[test]
fn one_device_cannot_decline_the_whole_pool() {
    let state = setup();
    let mut held_back = 0;
    for _ in 0..10 {
        let ip = send(&state, &msg(mac(8), MessageType::Discover, UNSPEC, vec![]))
            .unwrap()
            .yiaddr();
        let decline = msg(
            mac(8),
            MessageType::Decline,
            UNSPEC,
            vec![DhcpOption::RequestedIpAddress(ip)],
        );
        assert!(send(&state, &decline).is_none());
        if state
            .leases
            .get(ip)
            .is_some_and(|l| l.state == LeaseState::Declined)
        {
            held_back += 1;
        }
    }
    assert_eq!(held_back, 4);
}

#[test]
fn relayed_nak_asks_the_relay_to_broadcast() {
    let state = setup();
    let mut req = msg(
        mac(9),
        MessageType::Request,
        UNSPEC,
        vec![DhcpOption::RequestedIpAddress(Ipv4Addr::new(10, 9, 9, 9))],
    );
    req.set_giaddr(Ipv4Addr::new(192, 168, 1, 254));
    let nak = send(&state, &req).unwrap();
    assert_eq!(kind(&nak), MessageType::Nak);
    assert!(nak.flags().broadcast());
}

#[test]
fn ignores_traffic_from_unknown_subnets() {
    let state = setup();
    let elsewhere = vec![Ipv4Net::new(Ipv4Addr::new(10, 9, 9, 1), 24).unwrap()];
    assert!(
        handle(
            &state,
            &elsewhere,
            &msg(mac(7), MessageType::Discover, UNSPEC, vec![])
        )
        .is_none()
    );
}

#[test]
fn retransmitted_discover_gets_the_same_offer() {
    let state = setup();
    let discover = msg(mac(10), MessageType::Discover, UNSPEC, vec![]);
    let first = send(&state, &discover).unwrap().yiaddr();
    let second = send(&state, &discover).unwrap().yiaddr();
    assert_eq!(first, second);
}

#[test]
fn exhausted_pool_recovers_after_release() {
    let state = setup();
    let pool_size = 100;
    let mut leased = Vec::new();
    for n in 0..pool_size {
        leased.push(lease_ip(&state, [0x02, 0, 0, 0, 1, n], None));
    }
    leased.sort();
    leased.dedup();
    assert_eq!(leased.len(), usize::from(pool_size));

    let latecomer = msg(mac(200), MessageType::Discover, UNSPEC, vec![]);
    assert!(send(&state, &latecomer).is_none());

    let freed = leased[42];
    let release = msg([0x02, 0, 0, 0, 1, 42], MessageType::Release, freed, vec![]);
    assert!(send(&state, &release).is_none());
    assert_eq!(send(&state, &latecomer).unwrap().yiaddr(), freed);
}

#[test]
fn hostnames_are_first_come_and_some_are_never_given_out() {
    let state = setup();
    let first = lease_ip(&state, mac(20), Some("printer"));
    let second = lease_ip(&state, mac(21), Some("printer"));
    let wpad = lease_ip(&state, mac(22), Some("wpad"));
    let node = lease_ip(&state, mac(23), Some("DHCP1.lan"));
    let hostname = |ip| state.leases.get(ip).unwrap().hostname;
    assert_eq!(hostname(first).as_deref(), Some("printer"));
    assert_eq!(hostname(second), None);
    assert_eq!(hostname(wpad), None);
    assert_eq!(hostname(node), None);
    assert_eq!(
        hostname(lease_ip(&state, mac(20), Some("printer"))).as_deref(),
        Some("printer")
    );
}

#[test]
fn one_device_cannot_drain_the_pool_with_made_up_client_ids() {
    let state = setup();
    let discover = |id: u8| {
        msg(
            mac(30),
            MessageType::Discover,
            UNSPEC,
            vec![DhcpOption::ClientIdentifier(vec![1, id])],
        )
    };
    let offers = (0..10)
        .filter(|&id| send(&state, &discover(id)).is_some())
        .count();
    assert_eq!(offers, 4);
}

#[test]
fn leased_devices_are_inventoried_and_counted() {
    let state = setup();
    let ip = lease_ip(&state, mac(1), Some("laptop"));
    lease_ip(&state, mac(1), Some("laptop"));

    let devices = state.inventory.list();
    assert_eq!(devices.len(), 1);
    assert_eq!(
        (devices[0].ip, devices[0].hostname.as_deref()),
        (ip, Some("laptop"))
    );

    let count = |kind| {
        state
            .dhcp
            .messages
            .get()
            .find(|(k, _)| *k == kind)
            .unwrap()
            .1
    };
    assert_eq!(count(MessageType::Discover), 2);
    assert_eq!(count(MessageType::Ack), 2);
}
