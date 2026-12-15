//! Protections for the browser UI, whose login cookie or basic-auth credentials the browser
//! sends along with any request, including ones started by other sites.

use axum::extract::Request;
use axum::http::header::{CACHE_CONTROL, HOST, ORIGIN};
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

const SEC_FETCH_SITE: &str = "sec-fetch-site";

/// Rejects state-changing requests that another site's page started.
pub async fn same_origin(req: Request, next: Next) -> Response {
    if req.method().is_safe() || is_same_origin(&req) {
        next.run(req).await
    } else {
        (StatusCode::FORBIDDEN, "cross-site request refused").into_response()
    }
}

fn is_same_origin(req: &Request) -> bool {
    let header = |name| req.headers().get(name).and_then(|v| v.to_str().ok());
    if let Some(site) = header(SEC_FETCH_SITE) {
        return matches!(site, "same-origin" | "none");
    }
    match header(ORIGIN.as_str()) {
        // Tools such as curl send neither header.
        None => true,
        Some(origin) => {
            let origin_host = origin.split_once("://").map(|(_, host)| host);
            origin_host.is_some() && origin_host == header(HOST.as_str())
        }
    }
}

const HEADERS: [(&str, &str); 4] = [
    (
        "content-security-policy",
        "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; \
         form-action 'self'; base-uri 'none'; frame-ancestors 'none'; require-trusted-types-for 'script'",
    ),
    ("x-frame-options", "DENY"),
    ("x-content-type-options", "nosniff"),
    ("referrer-policy", "no-referrer"),
];

pub async fn security_headers(req: Request, next: Next) -> Response {
    let api = req.uri().path().starts_with("/api/");
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    for (name, value) in HEADERS {
        headers.insert(
            HeaderName::from_static(name),
            HeaderValue::from_static(value),
        );
    }
    if api {
        headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;

    fn post(headers: &[(&str, &str)]) -> Request {
        let mut req = Request::post("/api/filtering/refresh").header(HOST, "10.0.0.2:8067");
        for (name, value) in headers {
            req = req.header(*name, *value);
        }
        req.body(Body::empty()).unwrap()
    }

    #[test]
    fn only_requests_from_our_own_pages_may_change_things() {
        assert!(is_same_origin(&post(&[])));
        assert!(is_same_origin(&post(&[(SEC_FETCH_SITE, "same-origin")])));
        assert!(is_same_origin(&post(&[("origin", "http://10.0.0.2:8067")])));
        assert!(!is_same_origin(&post(&[(SEC_FETCH_SITE, "cross-site")])));
        assert!(!is_same_origin(&post(&[(SEC_FETCH_SITE, "same-site")])));
        assert!(!is_same_origin(&post(&[("origin", "http://evil.example")])));
        assert!(!is_same_origin(&post(&[("origin", "null")])));
    }
}
