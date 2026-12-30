mod vendors;

use std::collections::BTreeMap;
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::Duration;

use anyhow::{Context, Result};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use tokio::sync::Notify;
use tracing::warn;

pub use vendors::{VendorStatus, Vendors, update_loop};

use crate::leases::{Lease, LeaseState, LeaseTable};
use crate::mac::MacAddr;
use crate::util::{atomic_write, read, write};

const DEVICES_FILE: &str = "devices.json";
const BROKEN_FILE: &str = "devices.json.broken";
/// Additions and removals are saved soon, so a restart doesn't undo them.
const SAVE_DELAY: Duration = Duration::from_secs(30);
/// Renewals only move `last_seen`; that can wait, which spares SD cards.
const LAZY_SAVE_DELAY: Duration = Duration::from_secs(15 * 60);
const RETRY_DELAY: Duration = Duration::from_secs(60);
/// Bounds memory and the file when a host on the network keeps inventing MAC addresses.
const MAX_DEVICES: usize = 10_000;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Device {
    pub mac: MacAddr,
    pub first_seen: u64,
    pub last_seen: u64,
    pub ip: Ipv4Addr,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(with = "String")]
    pub hostname: Option<String>,
}

/// Devices learned from local and replicated leases alike, until they are removed.
pub struct Inventory {
    path: PathBuf,
    devices: RwLock<BTreeMap<MacAddr, Device>>,
    changed: Notify,
    save_soon: Notify,
    pub vendors: Vendors,
}

impl Inventory {
    /// Without a saved inventory, the devices behind the known leases are not new. A broken
    /// file is set aside rather than keeping gerty from starting.
    pub fn open(state_dir: &Path, leases: &LeaseTable) -> Self {
        let path = state_dir.join(DEVICES_FILE);
        let devices = match load(&path) {
            Ok(Some(devices)) => devices,
            Ok(None) => from_leases(leases),
            Err(e) => {
                let aside = state_dir.join(BROKEN_FILE);
                warn!("{e:#}; moving it to {} and starting over", aside.display());
                let _ = std::fs::rename(&path, aside);
                from_leases(leases)
            }
        };
        Self {
            path,
            devices: RwLock::new(devices),
            changed: Notify::new(),
            save_soon: Notify::new(),
            vendors: Vendors::open(state_dir),
        }
    }

    /// Returns the device if this lease is the first one seen for it.
    pub fn observe(&self, lease: &Lease) -> Option<Device> {
        if lease.state != LeaseState::Active {
            return None;
        }
        let new = see(&mut write(&self.devices), lease);
        self.changed.notify_one();
        if new.is_some() {
            self.save_soon.notify_one();
        }
        new
    }

    pub fn contains(&self, mac: MacAddr) -> bool {
        read(&self.devices).contains_key(&mac)
    }

    pub fn remove(&self, mac: MacAddr) -> bool {
        let removed = write(&self.devices).remove(&mac).is_some();
        if removed {
            self.changed.notify_one();
            self.save_soon.notify_one();
        }
        removed
    }

    pub fn list(&self) -> Vec<Device> {
        read(&self.devices).values().cloned().collect()
    }

    pub fn len(&self) -> usize {
        read(&self.devices).len()
    }

    pub fn is_empty(&self) -> bool {
        read(&self.devices).is_empty()
    }

    pub fn save(&self) -> Result<()> {
        let json = serde_json::to_vec(&self.list())?;
        atomic_write(&self.path, &json).with_context(|| format!("writing {}", self.path.display()))
    }

    pub async fn persist_loop(&self) -> Result<()> {
        loop {
            self.changed.notified().await;
            tokio::select! {
                () = self.save_soon.notified() => tokio::time::sleep(SAVE_DELAY).await,
                () = tokio::time::sleep(LAZY_SAVE_DELAY) => {}
            }
            if let Err(e) = tokio::task::block_in_place(|| self.save()) {
                warn!("failed to save devices: {e:#}");
                self.changed.notify_one();
                tokio::time::sleep(RETRY_DELAY).await;
            }
        }
    }
}

fn load(path: &Path) -> Result<Option<BTreeMap<MacAddr, Device>>> {
    let json = match std::fs::read(path) {
        Ok(json) => json,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let devices: Vec<Device> =
        serde_json::from_slice(&json).with_context(|| format!("parsing {}", path.display()))?;
    Ok(Some(devices.into_iter().map(|d| (d.mac, d)).collect()))
}

fn from_leases(leases: &LeaseTable) -> BTreeMap<MacAddr, Device> {
    let mut devices = BTreeMap::new();
    for lease in leases.iter() {
        see(&mut devices, lease);
    }
    devices
}

fn evict_oldest(devices: &mut BTreeMap<MacAddr, Device>) {
    let oldest = devices.values().min_by_key(|d| d.last_seen).map(|d| d.mac);
    if let Some(mac) = oldest {
        devices.remove(&mac);
    }
}

fn see(devices: &mut BTreeMap<MacAddr, Device>, lease: &Lease) -> Option<Device> {
    let seen = lease.updated_at_ms / 1000;
    match devices.get_mut(&lease.mac) {
        Some(device) => {
            device.first_seen = device.first_seen.min(seen);
            if seen >= device.last_seen {
                device.last_seen = seen;
                device.ip = lease.ip;
                device.hostname = lease.hostname.clone().or(device.hostname.take());
            }
            None
        }
        None => {
            if devices.len() >= MAX_DEVICES {
                evict_oldest(devices);
            }
            let device = Device {
                mac: lease.mac,
                first_seen: seen,
                last_seen: seen,
                ip: lease.ip,
                hostname: lease.hostname.clone(),
            };
            devices.insert(lease.mac, device.clone());
            Some(device)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("gerty-inventory-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn lease(mac: u8, ip: u8, hostname: Option<&str>, at_secs: u64) -> Lease {
        Lease {
            ip: Ipv4Addr::new(10, 0, 0, ip),
            mac: MacAddr([0, 0, 0, 0, 0, mac]),
            client_id: None,
            hostname: hostname.map(String::from),
            state: LeaseState::Active,
            expires_at: at_secs + 3600,
            updated_at_ms: at_secs * 1000,
            updated_by: "a".into(),
        }
    }

    #[test]
    fn devices_are_new_once_and_follow_their_latest_lease() {
        let dir = temp_dir("observe");
        let inventory = Inventory::open(&dir, &LeaseTable::default());
        assert!(inventory.observe(&lease(1, 5, Some("pc"), 100)).is_some());
        assert!(inventory.observe(&lease(1, 6, None, 200)).is_none());
        assert!(inventory.observe(&lease(1, 7, Some("old"), 50)).is_none());
        let device = &inventory.list()[0];
        assert_eq!((device.first_seen, device.last_seen), (50, 200));
        assert_eq!(device.ip, Ipv4Addr::new(10, 0, 0, 6));
        assert_eq!(device.hostname.as_deref(), Some("pc"));

        assert!(
            inventory
                .observe(&lease(2, 8, None, 300).released(300))
                .is_none()
        );
        assert_eq!(inventory.len(), 1);

        inventory.save().unwrap();
        let reopened = Inventory::open(&dir, &LeaseTable::default());
        assert_eq!(reopened.list(), inventory.list());

        std::fs::write(dir.join(DEVICES_FILE), "{ not json").unwrap();
        assert_eq!(Inventory::open(&dir, &LeaseTable::default()).len(), 0);
        assert!(dir.join(BROKEN_FILE).exists());
    }

    #[test]
    fn removed_devices_stay_away_until_their_next_lease() {
        let dir = temp_dir("remove");
        let inventory = Inventory::open(&dir, &LeaseTable::default());
        let device = lease(1, 5, None, 100);
        inventory.observe(&device);
        assert!(inventory.remove(device.mac));
        assert!(!inventory.remove(device.mac));

        inventory.save().unwrap();
        let reopened = Inventory::open(&dir, &LeaseTable::default());
        assert!(reopened.is_empty());
        assert!(reopened.observe(&lease(1, 5, None, 200)).is_some());
    }

    #[test]
    fn the_device_seen_longest_ago_makes_room() {
        let mut devices = BTreeMap::new();
        for i in 0..MAX_DEVICES as u64 {
            let mac = MacAddr::from_slice(&(i + 1).to_be_bytes()[2..]).unwrap();
            let device = Device {
                mac,
                first_seen: 0,
                last_seen: 1000 + i,
                ip: Ipv4Addr::new(10, 0, 0, 1),
                hostname: None,
            };
            devices.insert(mac, device);
        }
        let oldest = MacAddr::from_slice(&1u64.to_be_bytes()[2..]).unwrap();
        let newcomer = Lease {
            mac: MacAddr([0xaa, 0, 0, 0, 0, 1]),
            ..lease(1, 5, None, 5000)
        };
        assert!(see(&mut devices, &newcomer).is_some());
        assert_eq!(devices.len(), MAX_DEVICES);
        assert!(!devices.contains_key(&oldest));
    }
}
