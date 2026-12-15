use std::net::Ipv4Addr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::{Deserialize, Serialize};

use super::Revision;
use super::reservations::save_reservation;
use crate::config::Reservation;
use crate::leases::Lease;
use crate::state::AppState;
use crate::util::{is_valid_hostname, now_secs};
use crate::web::error::{ApiError, ApiResult};

#[derive(Serialize)]
pub struct LeaseList {
    now: u64,
    leases: Vec<Lease>,
}

#[derive(Serialize)]
pub struct Released {
    released: Ipv4Addr,
}

#[derive(Deserialize)]
pub struct ListQuery {
    #[serde(default)]
    all: bool,
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Query(query): Query<ListQuery>,
) -> Json<LeaseList> {
    let now = now_secs();
    let leases = state
        .leases
        .read()
        .iter()
        .filter(|l| query.all || l.is_active(now))
        .cloned()
        .collect();
    Json(LeaseList { now, leases })
}

pub async fn release(
    State(state): State<Arc<AppState>>,
    Path(ip): Path<Ipv4Addr>,
) -> ApiResult<Json<Released>> {
    let lease = find(&state, ip)?;
    state.commit_lease(lease.released(now_secs()));
    Ok(Json(Released { released: ip }))
}

pub async fn reserve(
    State(state): State<Arc<AppState>>,
    Path(ip): Path<Ipv4Addr>,
) -> ApiResult<Json<Revision>> {
    let lease = find(&state, ip)?;
    save_reservation(
        &state,
        Reservation {
            mac: lease.mac,
            ip,
            hostname: lease.hostname.filter(|h| is_valid_hostname(h)),
            comment: None,
        },
    )
    .await
}

fn find(state: &AppState, ip: Ipv4Addr) -> ApiResult<Lease> {
    state
        .leases
        .get(ip)
        .ok_or_else(|| ApiError::not_found(format!("no lease for {ip}")))
}
