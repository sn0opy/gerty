use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, Request, State};
use axum::http::header::CONTENT_LENGTH;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::Semaphore;

use crate::ha::auth::{
    HDR_NODE, HDR_NONCE, HDR_PORT, HDR_SIG, HDR_TS, PeerKey, Signed, is_fresh, sign_response,
    verify,
};
use crate::ha::peer_url;
use crate::ha::protocol::MAX_BODY;
use crate::state::AppState;
use crate::util::now_secs;

/// Bodies are buffered before the signature can be checked; this bounds how many at once.
static BODY_READS: Semaphore = Semaphore::const_new(4);
const BODY_READ_WAIT: Duration = Duration::from_secs(5);
const BODY_READ_TIMEOUT: Duration = Duration::from_secs(30);

/// Verifies the HMAC signature of peer requests and remembers who called.
pub async fn peer(
    State(state): State<Arc<AppState>>,
    ConnectInfo(remote): ConnectInfo<SocketAddr>,
    req: Request,
    next: Next,
) -> Response {
    let Some(key) = state.peer_key.as_ref() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let (parts, body) = req.into_parts();
    let header = |name| header(&parts.headers, name);
    let fresh = header(HDR_TS)
        .parse()
        .is_ok_and(|ts| is_fresh(ts, now_secs()));
    if !fresh {
        return (
            StatusCode::UNAUTHORIZED,
            "timestamp too far off; check the clocks",
        )
            .into_response();
    }
    let declared: Option<usize> = header(CONTENT_LENGTH.as_str()).parse().ok();
    if declared.is_some_and(|len| len > MAX_BODY) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    let body = match read_body(&parts.method, body).await {
        Ok(body) => body,
        Err(status) => return status.into_response(),
    };
    let signed = Signed {
        method: parts.method.as_str(),
        path: parts.uri.path(),
        ts: header(HDR_TS),
        nonce: header(HDR_NONCE),
        node: header(HDR_NODE),
        port: header(HDR_PORT),
    };
    let request_sig = header(HDR_SIG).to_string();
    if !verify(key, &signed, &body, &request_sig) || !state.peer_replays.first_use(&request_sig) {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    if let Ok(port) = signed.port.parse() {
        state
            .ha
            .note_caller(peer_url(remote.ip(), port), signed.node);
    }
    let response = next.run(Request::from_parts(parts, Body::from(body))).await;
    sign_response_body(key, &request_sig, response).await
}

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// Heartbeats carry no body, so slow uploads from anyone on the LAN can't hold them up and
/// trigger a failover.
async fn read_body(method: &Method, body: Body) -> Result<Bytes, StatusCode> {
    if method == Method::GET {
        return read_capped(body, 0).await;
    }
    let Ok(Ok(_permit)) = tokio::time::timeout(BODY_READ_WAIT, BODY_READS.acquire()).await else {
        return Err(StatusCode::SERVICE_UNAVAILABLE);
    };
    read_capped(body, MAX_BODY).await
}

async fn read_capped(body: Body, max: usize) -> Result<Bytes, StatusCode> {
    match tokio::time::timeout(BODY_READ_TIMEOUT, axum::body::to_bytes(body, max)).await {
        Ok(Ok(body)) => Ok(body),
        Ok(Err(_)) => Err(StatusCode::PAYLOAD_TOO_LARGE),
        Err(_) => Err(StatusCode::REQUEST_TIMEOUT),
    }
}

async fn sign_response_body(key: &PeerKey, request_sig: &str, response: Response) -> Response {
    let (mut parts, body) = response.into_parts();
    let Ok(body) = axum::body::to_bytes(body, MAX_BODY).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let sig = sign_response(key, request_sig, &body);
    if let Ok(value) = HeaderValue::from_str(&sig) {
        parts.headers.insert(HDR_SIG, value);
    }
    Response::from_parts(parts, Body::from(body))
}
