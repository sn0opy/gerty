use std::net::SocketAddr;
use std::sync::Arc;

use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::{AUTHORIZATION, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;

use super::credentials::authenticate;
use super::session::{self, LIFETIME_SECS};
use crate::state::AppState;
use crate::util::now_secs;
use crate::web::{METRICS_PATH, PAGES};

/// The login cookie for the UI, or HTTP basic auth for scripts.
pub async fn admin(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let config = state.config();
    let admin = &config.shared.admin;
    let now = now_secs();
    if let Some(left) = state.sessions.verify_request(admin, req.headers(), now) {
        let renewal = (left < LIFETIME_SECS / 2)
            .then(|| session::set_cookie(&state.sessions.issue(admin, now)));
        let mut response = next.run(req).await;
        if let Some(cookie) = renewal.and_then(|c| HeaderValue::from_str(&c).ok()) {
            response.headers_mut().append(SET_COOKIE, cookie);
        }
        return response;
    }
    let Some((user, password)) = basic_credentials(req.headers()) else {
        return login_required(&req);
    };
    match authenticate(&state, admin.clone(), remote.ip(), &user, &password).await {
        Ok(()) => next.run(req).await,
        Err(response) => response,
    }
}

/// Pages send the browser to the login form, which returns there afterwards; the API and the
/// metrics answer without a basic-auth challenge, so browsers don't pop up their own login dialog.
fn login_required(req: &Request) -> Response {
    match req.uri().path() {
        path if path.starts_with("/api/") || path == METRICS_PATH => {
            (StatusCode::UNAUTHORIZED, "login required").into_response()
        }
        path if path != "/" && PAGES.contains(&path) => {
            Redirect::to(&format!("/login?next={path}")).into_response()
        }
        _ => Redirect::to("/login").into_response(),
    }
}

fn basic_credentials(headers: &HeaderMap) -> Option<(String, String)> {
    let decoded = headers
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Basic ")?;
    let decoded = String::from_utf8(BASE64.decode(decoded.trim()).ok()?).ok()?;
    let (user, password) = decoded.split_once(':')?;
    Some((user.to_owned(), password.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::header::LOCATION;

    fn location(path: &str) -> Option<String> {
        let req = Request::get(path).body(Body::empty()).unwrap();
        let response = login_required(&req);
        let location = response.headers().get(LOCATION)?;
        Some(location.to_str().unwrap().to_owned())
    }

    #[test]
    fn only_known_pages_are_passed_on_to_the_login() {
        assert_eq!(location("/dns").as_deref(), Some("/login?next=/dns"));
        assert_eq!(location("/").as_deref(), Some("/login"));
        assert_eq!(location("//evil.example").as_deref(), Some("/login"));
        assert_eq!(location("/dns/x").as_deref(), Some("/login"));
        assert_eq!(location("/api/status"), None);
        assert_eq!(location("/metrics"), None);
    }
}
