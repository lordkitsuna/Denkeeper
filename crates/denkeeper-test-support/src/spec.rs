//! A vendored OpenAPI spec as the API suites check responses against it
//! (D208): parsed and converted to JSON Schema once per test binary, and
//! each response's validator compiled the first time a test needs it.
//! Each suite keeps its own `static SPEC: LazyLock<Spec>`, built from its
//! spec and patches.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use axum::http::StatusCode;
use serde_json::{Map, Value, json};

/// Which documented response a status is checked against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Statuses {
    /// Its own: a status the spec doesn't list fails the check.
    AsDocumented,
    /// Its own, but `Created` (201) and `Accepted` (202) fall back to the
    /// 200 response when the spec lists neither: Lidarr's spec lists only
    /// 200 where its controllers answer those.
    CreatedAndAcceptedAs200,
}

/// One spec, prepared; see the module docs.
pub struct Spec {
    document: Value,
    /// The spec's `components` as JSON Schema, with the patches
    /// [`Spec::new`] made; every validator's `$ref`s point into them.
    components: Value,
    statuses: Statuses,
    /// Compiled validators, by what they check (`method path status` for
    /// a response).
    validators: Mutex<HashMap<String, Arc<jsonschema::Validator>>>,
}

impl Spec {
    /// Parses `document`, converts its components to JSON Schema, lets
    /// `Command` carry more than its base properties (real command bodies
    /// carry the command's own arguments, which upstream's specs leave
    /// out), then hands the components to `patch` for the suite's own
    /// changes.
    ///
    /// # Panics
    ///
    /// When `document` isn't JSON.
    pub fn new(document: &str, statuses: Statuses, patch: impl FnOnce(&mut Value)) -> Self {
        let document: Value = serde_json::from_str(document).expect("the vendored spec is JSON");
        let mut components = document["components"].clone();
        to_json_schema(&mut components);
        components["schemas"]["Command"]["additionalProperties"] = Value::Bool(true);
        patch(&mut components);
        Self {
            document,
            components,
            statuses,
            validators: Mutex::default(),
        }
    }

    /// The spec as vendored.
    pub fn document(&self) -> &Value {
        &self.document
    }

    pub fn has_operation(&self, method: &str, path: &str) -> bool {
        self.document["paths"][path][method].is_object()
    }

    /// Checks `body` against the spec's JSON schema for this response
    /// (see [`Statuses`] for which one).
    ///
    /// # Panics
    ///
    /// When the spec has no such response, says it has no body and `body`
    /// isn't null, or `body` breaks the schema: the message says how.
    pub fn check(&self, method: &str, path: &str, status: StatusCode, body: &Value) {
        let responses = &self.document["paths"][path][method]["responses"];
        let documented = match self.statuses {
            Statuses::CreatedAndAcceptedAs200
                if !responses[status.as_str()].is_object()
                    && matches!(status, StatusCode::CREATED | StatusCode::ACCEPTED) =>
            {
                "200"
            }
            Statuses::AsDocumented | Statuses::CreatedAndAcceptedAs200 => status.as_str(),
        };
        let response = &responses[documented];
        assert!(
            response.is_object(),
            "spec has no {status} response for {method} {path}"
        );
        let Some(schema) = response["content"]["application/json"]["schema"].as_object() else {
            assert!(
                body.is_null(),
                "{method} {path} {status}: spec says no body, got {body}"
            );
            return;
        };
        let validator = self.validator(&format!("{method} {path} {documented}"), schema);
        let errors: Vec<String> = validator
            .iter_errors(body)
            .map(|error| format!("{error} at {}", error.instance_path()))
            .collect();
        assert!(
            errors.is_empty(),
            "{method} {path} {status} breaks the spec:\n{}\nbody: {body}",
            errors.join("\n")
        );
    }

    /// The validator for `schema`, its `$ref`s resolved against the
    /// prepared components; compiled on the first call with `key`, and
    /// the same one returned for that key afterwards. The lock isn't held
    /// while compiling: two tests may both compile one, and the first
    /// kept wins.
    ///
    /// # Panics
    ///
    /// When `schema` doesn't compile, or a test panicked while holding
    /// the cache.
    pub fn validator(&self, key: &str, schema: &Map<String, Value>) -> Arc<jsonschema::Validator> {
        let cached = self
            .validators
            .lock()
            .expect("the validator cache")
            .get(key)
            .cloned();
        if let Some(validator) = cached {
            return validator;
        }
        let mut root = schema.clone();
        root.insert("components".to_owned(), self.components.clone());
        let mut root = Value::Object(root);
        to_json_schema(&mut root);
        let compiled =
            Arc::new(jsonschema::draft202012::new(&root).expect("the spec's schema compiles"));
        let mut validators = self.validators.lock().expect("the validator cache");
        Arc::clone(validators.entry(key.to_owned()).or_insert(compiled))
    }
}

/// OpenAPI 3.0 `nullable: true` → JSON Schema's `null` type, everywhere.
pub fn to_json_schema(value: &mut Value) {
    match value {
        Value::Object(object) => {
            for child in object.values_mut() {
                to_json_schema(child);
            }
            if object.remove("nullable") != Some(Value::Bool(true)) {
                return;
            }
            if let Some(Value::String(kind)) = object.get("type").cloned() {
                object.insert("type".to_owned(), json!([kind, "null"]));
            } else {
                let inner = Value::Object(std::mem::take(object));
                let mut either = Map::new();
                either.insert("anyOf".to_owned(), json!([inner, {"type": "null"}]));
                *object = either;
            }
        }
        Value::Array(items) => {
            for item in items {
                to_json_schema(item);
            }
        }
        _ => {}
    }
}
