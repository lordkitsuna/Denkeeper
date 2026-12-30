//! Sonarr's v3 answers carry only the fields v3 declares (D230): most of
//! the v3 spec's resources allow no others, and a v5 answer has fields
//! v3 hasn't (statistics, streams, ids). [`prune`] drops what the
//! response's v3 schema doesn't name, read from the vendored spec once.

use std::sync::LazyLock;

use axum::http::{Method, StatusCode};
use serde_json::{Map, Value};

/// The vendored v3 spec, parsed on first use; `Null` if it doesn't
/// parse (a build fault the spec tests catch), when nothing is pruned.
static SPEC: LazyLock<Value> =
    LazyLock::new(|| serde_json::from_str(denkeeper_api::OPENAPI_SONARR_V3).unwrap_or(Value::Null));

/// Drops from `body`, the answer to `method route` (`route` the template
/// under `/api/v3`), what its v3 schema leaves out, at any depth. The
/// schema is the one for `status`, else the operation's first success.
pub fn prune(method: &Method, route: &str, status: StatusCode, body: &mut Value) {
    let spec: &Value = &SPEC;
    let operation = &spec["paths"][format!("/api/v3{route}")][method.as_str().to_lowercase()];
    let Some(responses) = operation["responses"].as_object() else {
        return;
    };
    let response = responses.get(status.as_str()).or_else(|| {
        responses
            .iter()
            .find(|(code, _)| code.starts_with('2'))
            .map(|(_, response)| response)
    });
    if let Some(schema) =
        response.map(|response| &response["content"]["application/json"]["schema"])
    {
        prune_value(spec, schema, body);
    }
}

/// `schema` with its `$ref` followed, if it has one.
fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> &'a Value {
    match schema["$ref"]
        .as_str()
        .and_then(|reference| reference.strip_prefix("#/components/schemas/"))
    {
        Some(name) => &spec["components"]["schemas"][name],
        None => schema,
    }
}

fn prune_value(spec: &Value, schema: &Value, value: &mut Value) {
    let schema = resolve(spec, schema);
    match value {
        Value::Array(items) => {
            for item in items {
                prune_value(spec, &schema["items"], item);
            }
        }
        Value::Object(object) => prune_object(spec, schema, object),
        _ => {}
    }
}

/// A closed schema (`additionalProperties: false`) keeps only its
/// properties; every property kept is pruned by its own schema.
fn prune_object(spec: &Value, schema: &Value, object: &mut Map<String, Value>) {
    let Some(properties) = schema["properties"].as_object() else {
        return;
    };
    if schema["additionalProperties"] == Value::Bool(false) {
        object.retain(|key, _| properties.contains_key(key));
    }
    for (key, value) in object.iter_mut() {
        if let Some(property) = properties.get(key) {
            prune_value(spec, property, value);
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn fields_v3_has_not_are_dropped_at_any_depth() {
        let mut folders = json!([{"id": 1, "path": "/tv", "isEmpty": true,
                                  "unmappedFolders": [{"name": "A", "path": "/tv/A", "relativePath": "A", "extra": 1}]}]);
        prune(&Method::GET, "/rootfolder", StatusCode::OK, &mut folders);
        assert_eq!(
            folders,
            json!([{"id": 1, "path": "/tv",
                    "unmappedFolders": [{"name": "A", "path": "/tv/A", "relativePath": "A"}]}]),
            "v5's isEmpty and the unknown field are gone"
        );
    }

    #[test]
    fn an_operation_the_spec_lacks_is_left_alone() {
        let mut body = json!({"anything": 1});
        prune(&Method::GET, "/nowhere", StatusCode::OK, &mut body);
        assert_eq!(body, json!({"anything": 1}), "no schema, nothing dropped");
    }
}
