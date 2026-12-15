use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::State;
use serde::Serialize;

use crate::inventory::{Device, VendorStatus};
use crate::mac::MacAddr;
use crate::state::AppState;
use crate::util::now_secs;

#[derive(Serialize)]
pub struct DeviceList {
    now: u64,
    devices: Vec<DeviceView>,
    vendors: VendorStatus,
}

#[derive(Serialize)]
struct DeviceView {
    #[serde(flatten)]
    device: Device,
    vendor: Option<String>,
    /// A made-up address, as phones use per network; it says nothing about the vendor.
    private: bool,
    online: bool,
    reserved: bool,
}

pub async fn list(State(state): State<Arc<AppState>>) -> Json<DeviceList> {
    let now = now_secs();
    let config = state.config();
    let online: HashSet<MacAddr> = state
        .leases
        .read()
        .iter()
        .filter(|l| l.is_active(now))
        .map(|l| l.mac)
        .collect();
    let vendors = state.inventory.vendors.table();
    let devices = state
        .inventory
        .list()
        .into_iter()
        .map(|device| DeviceView {
            vendor: vendors.lookup(device.mac).map(String::from),
            private: device.mac.is_local(),
            online: online.contains(&device.mac),
            reserved: config.shared.dhcp.reservations.by_mac(device.mac).is_some(),
            device,
        })
        .collect();
    Json(DeviceList {
        now,
        devices,
        vendors: state.inventory.vendors.status(),
    })
}
