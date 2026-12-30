use schemars::generate::Contract;
use serde_json::{Value, json};

use super::responses::{document_http, errors};
use super::schemas::{collect, generate};

pub fn openapi() -> Value {
    let mut input = generate(Contract::Deserialize);
    let mut output = generate(Contract::Serialize);
    let mut paths = input["paths"].take();
    let mut schemas = json!({});
    for (path, methods) in paths.as_object_mut().unwrap() {
        for (method, op) in methods.as_object_mut().unwrap() {
            op.as_object_mut().unwrap().remove("responses");
            collect(op, &input["components"]["schemas"], &mut schemas, "Input");
            let mut responses = output["paths"][path][method]["responses"].take();
            collect(
                &mut responses,
                &output["components"]["schemas"],
                &mut schemas,
                "",
            );
            op["responses"] = responses;
            document_http(method, op);
        }
    }
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "Gerty admin API", "version": env!("CARGO_PKG_VERSION"),
            "description": "Use HTTPS (default port 8067). Browser writes must be same-origin. For revision-checked edits, send the revision from GET and reload after a stale revision error."
        },
        "paths": paths,
        "security": [{"basic": []}, {"session": []}],
        "components": {
            "schemas": schemas,
            "securitySchemes": {
                "basic": {"type": "http", "scheme": "basic"},
                "session": {"type": "apiKey", "in": "cookie", "name": "gerty_session"}
            },
            "responses": errors()
        }
    })
}
