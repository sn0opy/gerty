use std::collections::BTreeMap;
use std::sync::Mutex;

use schemars::JsonSchema;
use serde::Serialize;

use crate::util::lock;

#[derive(Default)]
pub struct Problems(Mutex<BTreeMap<String, String>>);

#[derive(Serialize, JsonSchema)]
pub struct Problem {
    pub source: String,
    pub message: String,
}

impl Problems {
    pub fn set(&self, source: &str, message: String) {
        lock(&self.0).insert(source.to_string(), message);
    }

    pub fn clear(&self, source: &str) {
        lock(&self.0).remove(source);
    }

    pub fn list(&self) -> Vec<Problem> {
        lock(&self.0)
            .iter()
            .map(|(source, message)| Problem {
                source: source.clone(),
                message: message.clone(),
            })
            .collect()
    }
}
