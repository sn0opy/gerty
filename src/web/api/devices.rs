use std::collections::HashSet;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use schemars::JsonSchema;
use serde::Serialize;

use crate::inventory::{Device, VendorStatus};
use crate::mac::MacAddr;
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::error::{ApiError, ApiResult};

#[derive(Serialize, JsonSchema)]
pub struct DeviceList {
    now: u64,
    devices: Vec<DeviceView>,
    vendors: VendorStatus,
}

#[derive(Serialize, JsonSchema)]
struct DeviceView {
    #[serde(flatten)]
    device: Device,
    vendor: Option<String>,
    /// A made-up address, as phones use per network; it says nothing about the vendor.
    private: bool,
    online: bool,
    reserved: bool,
}

#[derive(Serialize, JsonSchema)]
pub struct Removed {
    removed: MacAddr,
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

pub async fn remove(
    State(state): State<Arc<AppState>>,
    Path(super::MacPath { mac }): Path<super::MacPath>,
) -> ApiResult<Json<Removed>> {
    let mac: MacAddr = mac.parse().map_err(ApiError::bad_request)?;
    if !state.inventory.contains(mac) {
        return Err(ApiError::not_found(format!("no device {mac}")));
    }
    state.remove_device(mac)?;
    Ok(Json(Removed { removed: mac }))
}
