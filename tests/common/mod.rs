#![allow(dead_code)]

pub mod dns;

use std::net::Ipv4Addr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use dhcproto::v4::{DhcpOption, Message, MessageType};
use dhcproto::{Decodable, Encodable};
use gerty::config::{Config, EXAMPLE};
use gerty::dhcp::handle;
use gerty::state::AppState;
use ipnet::Ipv4Net;

static COUNTER: AtomicUsize = AtomicUsize::new(0);
pub const SERVER: Ipv4Addr = Ipv4Addr::new(192, 168, 1, 2);
pub const UNSPEC: Ipv4Addr = Ipv4Addr::UNSPECIFIED;

pub fn setup() -> Arc<AppState> {
    let dir = std::env::temp_dir().join(format!(
        "gerty-test-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut config: Config = toml::from_str(EXAMPLE).unwrap();
    config.node.state_dir = dir.clone();
    AppState::new(dir.join("config.toml"), config).unwrap().0
}

pub fn iface() -> Vec<Ipv4Net> {
    vec![Ipv4Net::new(SERVER, 24).unwrap()]
}

pub fn mac(n: u8) -> [u8; 6] {
    [0x02, 0, 0, 0, 0, n]
}

/// Builds a client message and runs it through the wire format, like the real server does.
pub fn msg(chaddr: [u8; 6], t: MessageType, ciaddr: Ipv4Addr, opts: Vec<DhcpOption>) -> Message {
    let mut m = Message::new(ciaddr, UNSPEC, UNSPEC, UNSPEC, &chaddr);
    m.opts_mut().insert(DhcpOption::MessageType(t));
    for o in opts {
        m.opts_mut().insert(o);
    }
    Message::from_bytes(&m.to_vec().unwrap()).unwrap()
}

pub fn kind(m: &Message) -> MessageType {
    m.opts().msg_type().unwrap()
}

pub fn send(state: &AppState, m: &Message) -> Option<Message> {
    handle(state, &iface(), m)
}

/// Runs DISCOVER/OFFER/REQUEST/ACK and returns the leased address.
pub fn lease_ip(state: &AppState, chaddr: [u8; 6], hostname: Option<&str>) -> Ipv4Addr {
    let mut opts = Vec::new();
    if let Some(h) = hostname {
        opts.push(DhcpOption::Hostname(h.into()));
    }
    let offer = send(
        state,
        &msg(chaddr, MessageType::Discover, UNSPEC, opts.clone()),
    )
    .unwrap();
    assert_eq!(kind(&offer), MessageType::Offer);
    opts.push(DhcpOption::ServerIdentifier(SERVER));
    opts.push(DhcpOption::RequestedIpAddress(offer.yiaddr()));
    let ack = send(state, &msg(chaddr, MessageType::Request, UNSPEC, opts)).unwrap();
    assert_eq!(kind(&ack), MessageType::Ack);
    assert_eq!(ack.yiaddr(), offer.yiaddr());
    ack.yiaddr()
}
