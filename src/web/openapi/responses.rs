use aide::generate::GenContext;
use aide::openapi::{Operation, Response};
use aide::operation::OperationOutput;
use serde_json::{Value, json};

use crate::web::error::ApiError;

impl OperationOutput for ApiError {
    type Inner = String;

    fn inferred_responses(
        ctx: &mut GenContext,
        op: &mut Operation,
    ) -> Vec<(Option<u16>, Response)> {
        vec![(Some(400), String::operation_response(ctx, op).unwrap())]
    }
}

pub fn errors() -> Value {
    let text = |description: &str| {
        json!({
            "description": description,
            "content": {"text/plain": {"schema": {"type": "string"}}}
        })
    };
    let mut errors = json!({
        "BadRequest": text("Invalid request or rejected change, including a stale revision."),
        "Unauthorized": text("Missing or incorrect credentials."),
        "Forbidden": text("Cross-site change refused."),
        "NotFound": text("No matching lease or device."),
        "TooLarge": text("Request body exceeds the size limit (2 MiB)."),
        "UnsupportedMediaType": text("Expected a JSON content type."),
        "InvalidJson": text("JSON does not match the request type."),
        "Locked": text("Too many failed logins."),
        "Busy": {"description": "Password verification is busy."}
    });
    errors["Locked"]["headers"]["Retry-After"] = json!({
        "description": "Seconds until the next login attempt.", "schema": {"type": "integer"}
    });
    errors
}

/// Middleware, extractor rejections and raw Responses aren't visible in typed returns.
pub fn document_http(method: &str, op: &mut Value) {
    let id = op["operationId"].as_str().unwrap().to_owned();
    let session = matches!(id.as_str(), "login" | "logout");
    if session {
        op["security"] = json!([]);
        op["responses"] = json!({"204": {
            "description": "Session cookie updated.",
            "headers": {"Set-Cookie": {"schema": {"type": "string"}, "description": "Sets or clears gerty_session (Secure, HttpOnly, SameSite=Lax)."}}
        }});
    } else {
        let success = &mut op["responses"]["200"];
        assert!(success.is_object(), "missing successful response for {id}");
        success["description"] = json!("Success");
    }
    let error = |name: &str| json!({"$ref": format!("#/components/responses/{name}")});
    if id != "logout" {
        op["responses"]["401"] = error("Unauthorized");
        op["responses"]["429"] = error("Locked");
        op["responses"]["503"] = error("Busy");
    }
    if method != "get" {
        op["responses"]["403"] = error("Forbidden");
    }
    if op["parameters"].is_array()
        || op["responses"]["400"].is_object()
        || op["requestBody"].is_object()
    {
        op["responses"]["400"] = error("BadRequest");
    }
    if matches!(
        id.as_str(),
        "releaseLease" | "reserveLease" | "removeDevice"
    ) {
        op["responses"]["404"] = error("NotFound");
    }
    if op["requestBody"].is_object() {
        op["responses"]["413"] = error("TooLarge");
        if op["requestBody"]["content"]["application/json"].is_object() {
            op["responses"]["415"] = error("UnsupportedMediaType");
            op["responses"]["422"] = error("InvalidJson");
        }
    }
    let toml = json!({"text/plain": {"schema": {"type": "string", "description": "UTF-8 shared configuration in TOML format."}}});
    match id.as_str() {
        "getConfig" => op["responses"]["200"]["content"] = toml,
        "replaceConfig" => op["requestBody"]["content"] = toml,
        _ => {}
    }
}
