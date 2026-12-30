use aide::generate;
use aide::openapi::OpenApi;
use schemars::generate::{Contract, SchemaSettings};
use serde_json::Value;

use super::routes;

pub fn generate(contract: Contract) -> Value {
    generate::reset_context();
    generate::on_error(|err| panic!("OpenAPI generation failed: {err}"));
    generate::in_context(|ctx| {
        ctx.schema = SchemaSettings::draft2020_12()
            .with(|s| {
                s.contract = contract;
                s.definitions_path = "#/components/schemas/".into();
            })
            .into_generator();
    });
    let mut api = OpenApi::default();
    let _ = routes::docs().finish_api(&mut api);
    serde_json::to_value(api).unwrap()
}

/// `prefix` keeps input and output apart: serde can treat the same type differently in each.
pub fn collect(value: &mut Value, source: &Value, schemas: &mut Value, prefix: &str) {
    match value {
        Value::Object(object) => {
            if let Some(Value::String(reference)) = object.get_mut("$ref") {
                let name = reference.strip_prefix("#/components/schemas/").unwrap();
                let key = format!("{prefix}{name}");
                if schemas.get(&key).is_none() {
                    let mut schema = source.get(name).unwrap().clone();
                    schemas[&key] = Value::Null;
                    collect(&mut schema, source, schemas, prefix);
                    schemas[&key] = schema;
                }
                *reference = format!("#/components/schemas/{key}");
            }
            for child in object.values_mut() {
                collect(child, source, schemas, prefix);
            }
        }
        Value::Array(items) => {
            for child in items {
                collect(child, source, schemas, prefix);
            }
        }
        _ => {}
    }
}
