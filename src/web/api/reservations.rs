use std::sync::Arc;

use anyhow::ensure;
use axum::Json;
use axum::extract::{Path, State};

use super::{Revision, commit};
use crate::config::Reservation;
use crate::mac::MacAddr;
use crate::state::AppState;
use crate::web::error::{ApiError, ApiResult};

pub async fn list(State(state): State<Arc<AppState>>) -> Json<Vec<Reservation>> {
    Json(
        state
            .config()
            .shared
            .dhcp
            .reservations
            .iter()
            .cloned()
            .collect(),
    )
}

pub async fn upsert(
    State(state): State<Arc<AppState>>,
    Json(mut reservation): Json<Reservation>,
) -> ApiResult<Json<Revision>> {
    reservation.hostname = reservation
        .hostname
        .map(|h| h.trim().to_ascii_lowercase())
        .filter(|h| !h.is_empty());
    reservation.comment = reservation
        .comment
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    save_reservation(&state, reservation).await
}

pub async fn remove(
    State(state): State<Arc<AppState>>,
    Path(super::MacPath { mac }): Path<super::MacPath>,
) -> ApiResult<Json<Revision>> {
    let mac: MacAddr = mac.parse().map_err(ApiError::bad_request)?;
    commit(&state, move |shared| {
        ensure!(
            shared.dhcp.reservations.remove(mac),
            "no reservation for {mac}"
        );
        Ok(())
    })
    .await
}

pub async fn save_reservation(
    state: &Arc<AppState>,
    reservation: Reservation,
) -> ApiResult<Json<Revision>> {
    commit(state, move |shared| {
        shared.dhcp.reservations.upsert(reservation);
        Ok(())
    })
    .await
}
