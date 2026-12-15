use std::net::{IpAddr, Ipv4Addr};

use ipnet::Ipv4Net;

use crate::config::EventKind;
use crate::inventory::Device;
use crate::mac::MacAddr;

pub struct Notice {
    pub kind: EventKind,
    /// Notices with the same key are not repeated for a while.
    pub key: String,
    pub title: String,
    pub body: String,
}

impl Notice {
    pub fn new_device(device: &Device, vendor: Option<&str>) -> Self {
        let name = device
            .hostname
            .as_deref()
            .unwrap_or("A device without a hostname");
        let vendor = match (vendor, device.mac.is_local()) {
            (Some(vendor), _) => format!(" ({vendor})"),
            (None, true) => " (private address)".into(),
            (None, false) => String::new(),
        };
        Self {
            kind: EventKind::NewDevice,
            key: format!("device {}", device.mac),
            title: "New device".into(),
            body: format!("{name} got {}.\nMAC {}{vendor}", device.ip, device.mac),
        }
    }

    pub fn serving(serving: bool) -> Self {
        let (title, body) = if serving {
            (
                "Took over DHCP",
                "No primary answers, so this node now serves DHCP.",
            )
        } else {
            ("Standing by", "Another node serves DHCP again.")
        };
        Self {
            kind: EventKind::Failover,
            key: format!("serving {serving}"),
            title: title.into(),
            body: body.into(),
        }
    }

    pub fn peer(name: &str, url: &str, error: Option<&str>) -> Self {
        let (title, body) = match error {
            Some(error) => (
                format!("Peer {name} unreachable"),
                format!("{url}: {error}"),
            ),
            None => (
                format!("Peer {name} is back"),
                format!("{url} answers again."),
            ),
        };
        Self {
            kind: EventKind::Peer,
            key: format!("peer {url} {}", error.is_none()),
            title,
            body,
        }
    }

    pub fn pool_exhausted(subnet: Ipv4Net) -> Self {
        Self {
            kind: EventKind::PoolExhausted,
            key: format!("pool {subnet}"),
            title: "DHCP pool full".into(),
            body: format!("No free address left in {subnet}; new devices get none."),
        }
    }

    pub fn address_conflict(ip: Ipv4Addr, mac: MacAddr) -> Self {
        Self {
            kind: EventKind::AddressConflict,
            key: format!("conflict {ip}"),
            title: "Address conflict".into(),
            body: format!(
                "{mac} reports that another host already uses {ip}. The address is held back for an hour."
            ),
        }
    }

    pub fn login_blocked(ip: IpAddr) -> Self {
        Self {
            kind: EventKind::LoginBlocked,
            key: format!("login {ip}"),
            title: "Failed logins".into(),
            body: format!("{ip} entered wrong passwords repeatedly and is locked out for a while."),
        }
    }
}
