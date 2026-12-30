use std::collections::BTreeSet;
use std::net::SocketAddr;
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::{ConnectInfo, MatchedPath, Request};
use axum::http::HeaderMap;
use axum::http::header::{CONTENT_TYPE, COOKIE, RETRY_AFTER, SET_COOKIE};
use axum::middleware::{Next, from_fn};
use axum::response::Response;
use serde_json::{Value, json};
use tower::ServiceExt;

use crate::state::AppState;
use crate::web::openapi::spec::openapi;
use crate::web::router;

async fn capture_path(path: MatchedPath, request: Request, next: Next) -> Response {
    let mut response = next.run(request).await;
    response.extensions_mut().insert(path);
    response
}

pub struct Client {
    app: Router,
    pub spec: Value,
    pub seen: BTreeSet<String>,
    pub headers: HeaderMap,
}

impl Client {
    pub fn new(state: Arc<AppState>) -> Self {
        Self {
            app: router(state).layer(from_fn(capture_path)),
            spec: openapi(),
            seen: BTreeSet::new(),
            headers: HeaderMap::new(),
        }
    }

    fn validate(&self, schema: &Value, body: &Value) {
        let mut schema = schema.clone();
        assert!(schema.is_object(), "missing schema for {body}");
        schema["components"] = self.spec["components"].clone();
        let validator = jsonschema::options()
            .should_validate_formats(true)
            .build(&schema)
            .unwrap();
        if let Err(err) = validator.validate(body) {
            panic!("{}: {err}", err.instance_path());
        }
    }

    pub async fn get(&mut self, uri: &str) -> Value {
        self.call("GET", uri, None, 200).await
    }

    pub async fn call(
        &mut self,
        method: &str,
        uri: &str,
        body: Option<Value>,
        status: u16,
    ) -> Value {
        let mut request = Request::builder()
            .method(method)
            .uri(uri)
            .extension(ConnectInfo("192.0.2.1:1234".parse::<SocketAddr>().unwrap()));
        request.headers_mut().unwrap().extend(self.headers.clone());
        let data = match &body {
            Some(Value::String(text)) => {
                request = request.header(CONTENT_TYPE, "text/plain");
                Body::from(text.clone())
            }
            Some(json) => {
                request = request.header(CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = self
            .app
            .clone()
            .oneshot(request.body(data).unwrap())
            .await
            .unwrap();
        let (parts, data) = response.into_parts();
        let bytes = to_bytes(data, 2 * 1024 * 1024).await.unwrap();
        assert_eq!(parts.status, status, "{method} {uri}: {bytes:?}");
        let path = parts.extensions.get::<MatchedPath>().unwrap().as_str();
        let op = &self.spec["paths"][path][method.to_ascii_lowercase()];
        if parts.status.is_success() {
            self.seen
                .insert(op["operationId"].as_str().unwrap().to_owned());
        }
        if let Some(body) = body {
            let mime = if body.is_string() {
                "text/plain"
            } else {
                "application/json"
            };
            let schema = &op["requestBody"]["content"][mime]["schema"];
            if status == 422 {
                assert!(!jsonschema::is_valid(
                    &json!({"components":self.spec["components"], "allOf":[schema]}),
                    &body
                ));
            } else {
                self.validate(schema, &body);
            }
        }
        let mut expected = &op["responses"][status.to_string()];
        if let Some(reference) = expected["$ref"].as_str() {
            expected = self.spec.pointer(&reference[1..]).unwrap();
        }
        assert!(
            expected.is_object(),
            "undocumented {status} for {method} {path}"
        );
        if status == 204 {
            assert!(bytes.is_empty() && expected.get("content").is_none());
            assert!(expected["headers"]["Set-Cookie"].is_object());
            let cookie = parts.headers[SET_COOKIE]
                .to_str()
                .unwrap()
                .split(';')
                .next()
                .unwrap();
            assert!(cookie.starts_with("gerty_session="));
            self.headers.insert(COOKIE, cookie.parse().unwrap());
            return Value::Null;
        }
        if status == 429 {
            assert!(expected["headers"]["Retry-After"].is_object());
            assert!(
                parts.headers[RETRY_AFTER]
                    .to_str()
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
                    > 0
            );
        }
        let mime = parts.headers[CONTENT_TYPE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap();
        let body = match mime {
            "application/json" => serde_json::from_slice(&bytes).unwrap(),
            "text/plain" => Value::String(String::from_utf8(bytes.to_vec()).unwrap()),
            _ => panic!("unexpected content type {mime}"),
        };
        self.validate(&expected["content"][mime]["schema"], &body);
        body
    }
}
