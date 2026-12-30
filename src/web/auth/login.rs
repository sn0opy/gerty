use std::net::SocketAddr;
use std::sync::Arc;

use axum::Json;
use axum::extract::{ConnectInfo, State};
use axum::http::header::SET_COOKIE;
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use schemars::JsonSchema;
use serde::Deserialize;

use super::credentials::authenticate;
use super::session;
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::assets;

#[derive(Deserialize, JsonSchema)]
pub struct Login {
    user: String,
    password: String,
}

pub async fn page(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    let admin = &state.config().shared.admin;
    if state
        .sessions
        .verify_request(admin, &headers, now_secs())
        .is_some()
    {
        return Redirect::to("/").into_response();
    }
    assets::login_page().into_response()
}

pub async fn login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    Json(login): Json<Login>,
) -> Response {
    let config = state.config();
    let admin = &config.shared.admin;
    if let Err(response) = authenticate(
        &state,
        admin.clone(),
        remote.ip(),
        &login.user,
        &login.password,
    )
    .await
    {
        return response;
    }
    let token = state.sessions.issue(admin, now_secs());
    (
        StatusCode::NO_CONTENT,
        [(SET_COOKIE, session::set_cookie(&token))],
    )
        .into_response()
}

pub async fn logout() -> Response {
    (
        StatusCode::NO_CONTENT,
        [(SET_COOKIE, session::clear_cookie())],
    )
        .into_response()
}
