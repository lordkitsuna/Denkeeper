//! JSON request bodies, read as upstream's model binder reads them.

use axum::body::Bytes;
use axum::http::HeaderMap;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::api::api_error::ApiError;
use crate::api::command_routes::is_json;

/// A JSON body read case-insensitively, as upstream's binder.
pub(crate) fn read_body<T: DeserializeOwned>(
    headers: &HeaderMap,
    body: &Bytes,
    what: &str,
) -> Result<T, ApiError> {
    if !is_json(headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let value = serde_json::from_slice::<Value>(body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    denkeeper_api::case_insensitive::from_value(value)
        .map_err(|error| ApiError::BadRequest(format!("Invalid {what}: {error}")))
}

/// Lays `sent`'s keys over `current`, ignoring case: a key `current` has
/// takes the value sent (null too), under `current`'s spelling; a key it
/// doesn't have is dropped, as the binder drops a property the resource
/// doesn't have.
pub(crate) fn lay_over(current: &mut Map<String, Value>, sent: &Map<String, Value>) {
    for (key, value) in sent {
        let known = current
            .keys()
            .find(|name| name.eq_ignore_ascii_case(key))
            .cloned();
        if let Some(name) = known {
            current.insert(name, value.clone());
        }
    }
}

/// A settings `PUT`'s body (`sent`, as [`read_body`] reads it into a
/// `Value`) laid over the current resource ([`lay_over`]) and read as `T`:
/// a field the client leaves out keeps its current value. Upstream's
/// binder gives a missing field its type's default, which
/// `SaveConfigDictionary` then stores unless it is null, so a partial body
/// there turns switches off and numbers to 0; here only what is sent
/// changes.
///
/// # Errors
/// 400 when `sent` isn't an object or the merged resource doesn't read
/// as `T`; 500 when `current` doesn't serialize.
pub(crate) fn laid_over<T: Serialize + DeserializeOwned>(
    current: &T,
    sent: &Value,
    what: &str,
) -> Result<T, ApiError> {
    let Value::Object(sent) = sent else {
        return Err(ApiError::BadRequest(format!(
            "Invalid {what}: not an object"
        )));
    };
    let merged = match serde_json::to_value(current) {
        Ok(Value::Object(mut fields)) => {
            lay_over(&mut fields, sent);
            Value::Object(fields)
        }
        Ok(_) => Value::Object(sent.clone()),
        Err(error) => return Err(ApiError::Internal(error.to_string())),
    };
    denkeeper_api::case_insensitive::from_value(merged)
        .map_err(|error| ApiError::BadRequest(format!("Invalid {what}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_api::UiSettingsResource;
    use serde_json::json;

    #[test]
    fn a_partial_body_keeps_what_it_leaves_out() {
        let current = UiSettingsResource {
            first_day_of_week: 1,
            show_relative_dates: false,
            theme: Some("dark".to_owned()),
            ..UiSettingsResource::default()
        };
        let sent = json!({"THEME": "light", "unknown": 5});
        let merged = laid_over(&current, &sent, "UI settings").expect("a resource");
        assert_eq!(
            merged,
            UiSettingsResource {
                theme: Some("light".to_owned()),
                ..current.clone()
            },
            "only the theme changes, sent in another case; the unknown key is dropped"
        );
        let cleared =
            laid_over(&current, &json!({"theme": null}), "UI settings").expect("a resource");
        assert_eq!(cleared.theme, None, "an explicit null is sent");
        assert!(
            laid_over(&current, &json!({"firstDayOfWeek": "x"}), "UI settings").is_err(),
            "a value of the wrong type is still refused"
        );
        assert!(
            laid_over(&current, &json!([1]), "UI settings").is_err(),
            "a body that isn't an object is refused"
        );
    }
}
