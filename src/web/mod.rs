mod api;
mod assets;
mod auth;
mod browser;
mod clients;
mod error;
mod listener;
mod metrics;
mod openapi;
mod peer;

use std::net::SocketAddr;
use std::sync::Arc;

use anyhow::{Context, Result};
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::middleware::{from_fn, from_fn_with_state};
use axum::routing::{get, post};
use axum::serve::ListenerExt;
use tokio::net::TcpListener;
use tokio_rustls::rustls::ServerConfig;
use tracing::info;

use crate::ha::protocol::{CONFIG_PATH, LEASES_PATH, MAX_BODY, REMOVED_DEVICES_PATH, STATUS_PATH};
use crate::state::AppState;

pub use auth::SessionKey;

/// Pages of the UI; each serves the same document, which opens the page named by its path.
pub const PAGES: [&str; 10] = [
    "/",
    "/dns",
    "/filters",
    "/leases",
    "/devices",
    "/reservations",
    "/notifications",
    "/cluster",
    "/settings",
    "/time",
];

pub const METRICS_PATH: &str = "/metrics";

pub async fn serve(state: Arc<AppState>, tls: Arc<ServerConfig>) -> Result<()> {
    let addr = state.config().node.web_listen;
    let listener = TcpListener::bind(addr)
        .await
        .with_context(|| format!("binding web UI on {addr}"))?;
    info!("web UI listening on https://{addr}");
    let (secure, plain) = listener::split(listener, tls)?;
    let app = router(state).into_make_service_with_connect_info::<SocketAddr>();
    tokio::try_join!(
        // `ConnectInfo` only works through axum's own listener types, such as `TapIo`.
        axum::serve(secure.tap_io(|_| {}), app).into_future(),
        axum::serve(plain, listener::redirect_to_https()).into_future(),
    )?;
    Ok(())
}

fn router(state: Arc<AppState>) -> Router {
    admin_routes(state.clone())
        .merge(metrics_routes(state.clone()))
        .merge(public_routes())
        .merge(peer_routes(state.clone()))
        .layer(from_fn(browser::security_headers))
        .with_state(state)
}

fn admin_routes(state: Arc<AppState>) -> Router<Arc<AppState>> {
    PAGES
        .into_iter()
        .fold(Router::new(), |router, page| {
            router.route(page, get(assets::index))
        })
        .merge(openapi::admin())
        .route_layer(from_fn_with_state(state, auth::admin))
        .route_layer(from_fn(browser::same_origin))
}

fn metrics_routes(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(METRICS_PATH, get(metrics::metrics))
        .route_layer(from_fn_with_state(state, auth::metrics))
}

/// The login page and everything it needs.
fn public_routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/login", get(auth::login::page))
        .merge(openapi::sessions())
        .route("/js/{name}", get(assets::script))
        .route("/style.css", get(assets::stylesheet))
        .route("/favicon.svg", get(assets::favicon))
        .route("/icons/{file}", get(assets::icon))
        .route_layer(from_fn(browser::same_origin))
}

fn peer_routes(state: Arc<AppState>) -> Router<Arc<AppState>> {
    Router::new()
        .route(STATUS_PATH, get(peer::status))
        .route(LEASES_PATH, get(peer::leases).post(peer::receive_leases))
        .route(REMOVED_DEVICES_PATH, post(peer::receive_removed_devices))
        .route(CONFIG_PATH, get(peer::config).post(peer::receive_config))
        .route_layer(from_fn_with_state(state, auth::peer))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}
