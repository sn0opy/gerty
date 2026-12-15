use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::AUTHORIZATION;
use axum::http::{HeaderMap, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::admin::admin;
use super::credentials::authenticate_token;
use crate::state::AppState;

/// The metrics token for scrapers, or the admin login for a look in the browser.
pub async fn metrics(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let config = state.config();
    let metrics = &config.shared.metrics;
    if !metrics.enabled {
        return (StatusCode::NOT_FOUND, "metrics are disabled").into_response();
    }
    let Some(token) = bearer_token(req.headers()) else {
        return admin(State(state), ConnectInfo(remote), req, next).await;
    };
    match authenticate_token(&state, remote.ip(), metrics.accepts(token)) {
        Ok(()) => next.run(req).await,
        Err(response) => response,
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::HeaderValue;

    #[test]
    fn reads_bearer_tokens_only() {
        let headers = |value: &'static str| {
            let mut headers = HeaderMap::new();
            headers.insert(AUTHORIZATION, HeaderValue::from_static(value));
            headers
        };
        assert_eq!(bearer_token(&headers("Bearer abc")), Some("abc"));
        assert_eq!(bearer_token(&headers("bearer  abc ")), Some("abc"));
        assert_eq!(bearer_token(&headers("Basic YWRtaW46eA==")), None);
        assert_eq!(bearer_token(&HeaderMap::new()), None);
    }
}
