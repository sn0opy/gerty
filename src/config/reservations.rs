use std::collections::HashMap;
use std::net::Ipv4Addr;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::mac::MacAddr;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Reservation {
    pub mac: MacAddr,
    pub ip: Ipv4Addr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "super::omit_none::<String>")]
    pub hostname: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(schema_with = "super::omit_none::<String>")]
    pub comment: Option<String>,
}

/// Reservations sorted by IP, indexed by MAC, IP and hostname.
/// Serialized as a plain list.
#[derive(Clone, Debug, Default)]
pub struct Reservations {
    list: Vec<Reservation>,
    by_mac: HashMap<MacAddr, usize>,
    by_ip: HashMap<Ipv4Addr, usize>,
    by_hostname: HashMap<String, usize>,
}

impl Reservations {
    pub fn iter(&self) -> impl Iterator<Item = &Reservation> {
        self.list.iter()
    }

    pub fn by_mac(&self, mac: MacAddr) -> Option<&Reservation> {
        self.by_mac.get(&mac).map(|&i| &self.list[i])
    }

    pub fn by_ip(&self, ip: Ipv4Addr) -> Option<&Reservation> {
        self.by_ip.get(&ip).map(|&i| &self.list[i])
    }

    pub fn by_hostname(&self, hostname: &str) -> Option<&Reservation> {
        self.by_hostname.get(hostname).map(|&i| &self.list[i])
    }

    pub fn upsert(&mut self, reservation: Reservation) {
        self.list.retain(|r| r.mac != reservation.mac);
        self.list.push(reservation);
        self.reindex();
    }

    pub fn remove(&mut self, mac: MacAddr) -> bool {
        let before = self.list.len();
        self.list.retain(|r| r.mac != mac);
        self.reindex();
        self.list.len() != before
    }

    fn reindex(&mut self) {
        self.list.sort_by_key(|r| r.ip);
        self.by_mac = self
            .list
            .iter()
            .enumerate()
            .map(|(i, r)| (r.mac, i))
            .collect();
        self.by_ip = self
            .list
            .iter()
            .enumerate()
            .map(|(i, r)| (r.ip, i))
            .collect();
        self.by_hostname = self
            .list
            .iter()
            .enumerate()
            .filter_map(|(i, r)| Some((r.hostname.clone()?, i)))
            .collect();
    }
}

impl From<Vec<Reservation>> for Reservations {
    fn from(list: Vec<Reservation>) -> Self {
        let mut reservations = Self {
            list,
            ..Self::default()
        };
        reservations.reindex();
        reservations
    }
}

impl PartialEq for Reservations {
    fn eq(&self, other: &Self) -> bool {
        self.list == other.list
    }
}

impl Serialize for Reservations {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.list.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Reservations {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Vec::<Reservation>::deserialize(deserializer).map(Self::from)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reservation(mac: u8, ip: u8, hostname: &str) -> Reservation {
        Reservation {
            mac: MacAddr([0, 0, 0, 0, 0, mac]),
            ip: Ipv4Addr::new(10, 0, 0, ip),
            hostname: Some(hostname.into()),
            comment: None,
        }
    }

    #[test]
    fn indexes_follow_updates() {
        let mut r = Reservations::from(vec![reservation(1, 20, "b"), reservation(2, 10, "a")]);
        assert_eq!(r.iter().next().unwrap().ip, Ipv4Addr::new(10, 0, 0, 10));
        assert_eq!(r.by_hostname("b").unwrap().mac.0[5], 1);

        r.upsert(reservation(1, 30, "c"));
        assert!(r.by_ip(Ipv4Addr::new(10, 0, 0, 20)).is_none());
        assert!(r.by_hostname("b").is_none());
        assert_eq!(
            r.by_mac(MacAddr([0, 0, 0, 0, 0, 1])).unwrap().ip,
            Ipv4Addr::new(10, 0, 0, 30)
        );

        assert!(r.remove(MacAddr([0, 0, 0, 0, 0, 2])));
        assert!(!r.remove(MacAddr([0, 0, 0, 0, 0, 2])));
        assert_eq!(r.iter().count(), 1);
    }
}
