//! Radarr's `/api/v3/config/host`, `/api/v3/config/ui` and
//! `/api/v3/config/mediamanagement` (D171): the shows' settings, which
//! the libraries share, without Sonarr's own fields, and Radarr's own
//! fields stored beside them. Saving goes through the shows' routes, so
//! their rules apply; Radarr's own fields are saved after.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_db::client_settings;
use serde_json::{Map, Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::series_edit::read_body;
use crate::api::{general_settings_routes, media_management_routes, ui_settings_routes};

/// What a Radarr resource adds or leaves out.
struct Shape {
    /// Sonarr's fields Radarr's resource doesn't have.
    sonarr_only: &'static [&'static str],
    /// Radarr's own: its name, the stored key, the default and what it
    /// takes.
    own: &'static [Own],
}

struct Own {
    name: &'static str,
    stored: &'static str,
    kind: Kind,
}

enum Kind {
    Bool,
    Int(i64),
    /// One of the names, the first the default.
    Named(&'static [&'static str]),
}

impl Own {
    fn default_value(&self) -> Value {
        match self.kind {
            Kind::Bool => json!(false),
            Kind::Int(default) => json!(default),
            Kind::Named(names) => json!(names[0]),
        }
    }

    /// The value sent if it fits, else why not.
    fn read(&self, sent: &Value) -> Result<Value, ApiError> {
        let fits = match self.kind {
            Kind::Bool => sent.is_boolean(),
            Kind::Int(_) => sent.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
            Kind::Named(names) => sent
                .as_str()
                .is_some_and(|text| names.iter().any(|name| name.eq_ignore_ascii_case(text))),
        };
        if !fits {
            return Err(ApiError::BadRequest(format!(
                "Invalid {}: {sent}",
                self.name
            )));
        }
        Ok(match (&self.kind, sent.as_str()) {
            (Kind::Named(names), Some(text)) => json!(
                names
                    .iter()
                    .find(|name| name.eq_ignore_ascii_case(text))
                    .copied()
                    .unwrap_or(names[0])
            ),
            _ => sent.clone(),
        })
    }
}

const MEDIA: Shape = Shape {
    sonarr_only: &[
        "autoUnmonitorPreviouslyDownloadedEpisodes",
        "createEmptySeriesFolders",
        "episodeTitleRequired",
        "seasonPackUpgrade",
        "seasonPackUpgradeThreshold",
        "skipFreeSpaceCheckWhenGrabbing",
        "userRejectedExtensions",
    ],
    own: &[
        Own {
            name: "autoRenameFolders",
            stored: "autoRenameFolders",
            kind: Kind::Bool,
        },
        Own {
            name: "autoUnmonitorPreviouslyDownloadedMovies",
            stored: "autoUnmonitorPreviouslyDownloadedMovies",
            kind: Kind::Bool,
        },
        Own {
            name: "createEmptyMovieFolders",
            stored: "createEmptyMovieFolders",
            kind: Kind::Bool,
        },
        Own {
            name: "pathsDefaultStatic",
            stored: "pathsDefaultStatic",
            kind: Kind::Bool,
        },
        // Radarr's `FileDateType`; the shows' `fileDate` is Sonarr's.
        Own {
            name: "fileDate",
            stored: "movieFileDate",
            kind: Kind::Named(&["none", "cinemas", "release"]),
        },
    ],
};

const UI: Shape = Shape {
    sonarr_only: &["headerColor", "timeZone"],
    own: &[
        // Radarr's `Language.English`.
        Own {
            name: "movieInfoLanguage",
            stored: "movieInfoLanguage",
            kind: Kind::Int(1),
        },
        Own {
            name: "movieRuntimeFormat",
            stored: "movieRuntimeFormat",
            kind: Kind::Named(&["hoursMinutes", "minutes"]),
        },
    ],
};

const HOST: Shape = Shape {
    sonarr_only: &[],
    own: &[Own {
        name: "trustCgnatIpAddresses",
        stored: "trustCgnatIpAddresses",
        kind: Kind::Bool,
    }],
};

/// The shows' resource as Radarr's: Sonarr's own fields out, Radarr's in
/// (stored, else Radarr's defaults).
fn radarr_view(shared: Value, stored: &Value, shape: &Shape) -> Value {
    let mut view = match shared {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    for name in shape.sonarr_only {
        view.remove(*name);
    }
    for own in shape.own {
        let value = stored
            .get(own.stored)
            .filter(|value| !value.is_null())
            .cloned()
            .unwrap_or_else(|| own.default_value());
        view.insert(own.name.to_owned(), value);
    }
    Value::Object(view)
}

/// Splits a sent resource: the shows' current resource with the shared
/// fields sent laid over it, and Radarr's own fields to store.
fn split(
    sent: &Value,
    mut shared: Value,
    shape: &Shape,
) -> Result<(Value, Map<String, Value>), ApiError> {
    let Value::Object(fields) = sent else {
        return Err(ApiError::BadRequest(
            "Invalid settings: not an object".to_owned(),
        ));
    };
    let mut own = Map::new();
    let Value::Object(current) = &mut shared else {
        return Ok((shared, own));
    };
    for (key, value) in fields {
        if let Some(field) = shape
            .own
            .iter()
            .find(|own| own.name.eq_ignore_ascii_case(key))
        {
            own.insert(field.stored.to_owned(), field.read(value)?);
            continue;
        }
        if shape
            .sonarr_only
            .iter()
            .any(|name| name.eq_ignore_ascii_case(key))
        {
            continue;
        }
        let known = current
            .keys()
            .find(|name| name.eq_ignore_ascii_case(key))
            .cloned();
        if let Some(name) = known {
            current.insert(name, value.clone());
        }
    }
    Ok((shared, own))
}

fn to_value<T: serde::Serialize>(resource: &T) -> Value {
    serde_json::to_value(resource).unwrap_or_default()
}

fn json_body(value: &Value) -> Bytes {
    Bytes::from(serde_json::to_vec(value).unwrap_or_default())
}

pub async fn get_media(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_media_by_id(State(api), Path(1)).await
}

pub async fn get_media_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let Json(shared) = media_management_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let stored = client_settings::media_management_settings(&api.pool).await?;
    Ok(Json(radarr_view(to_value(&shared), &stored, &MEDIA)))
}

/// 202 with the settings saved: the shared ones as the shows' route saves
/// them, then Radarr's own.
pub async fn update_media(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "media management settings")?;
    let Json(current) = media_management_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let (shared, own) = split(&sent, to_value(&current), &MEDIA)?;
    media_management_routes::update(State(api.clone()), Path(id), headers, json_body(&shared))
        .await?;
    client_settings::save_media_management_settings(&api.pool, &Value::Object(own)).await?;
    let Json(saved) = get_media_by_id(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)).into_response())
}

pub async fn get_ui(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_ui_by_id(State(api), Path(1)).await
}

pub async fn get_ui_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let Json(shared) = ui_settings_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let stored = client_settings::ui_settings(&api.pool).await?;
    Ok(Json(radarr_view(to_value(&shared), &stored, &UI)))
}

/// 202 with the settings saved, as [`update_media`].
pub async fn update_ui(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "UI settings")?;
    let Json(current) = ui_settings_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let (shared, own) = split(&sent, to_value(&current), &UI)?;
    ui_settings_routes::update(State(api.clone()), Path(id), headers, json_body(&shared)).await?;
    client_settings::save_ui_settings(&api.pool, &Value::Object(own)).await?;
    let Json(saved) = get_ui_by_id(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)).into_response())
}

pub async fn get_host(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_host_by_id(State(api), Path(1)).await
}

pub async fn get_host_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let Json(shared) = general_settings_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let stored = client_settings::general_settings(&api.pool).await?;
    Ok(Json(radarr_view(to_value(&shared), &stored, &HOST)))
}

/// 202 with the settings saved, as [`update_media`].
pub async fn update_host(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "host settings")?;
    let Json(current) = general_settings_routes::get_by_id(State(api.clone()), Path(id)).await?;
    let (shared, own) = split(&sent, to_value(&current), &HOST)?;
    general_settings_routes::update(State(api.clone()), Path(id), headers, json_body(&shared))
        .await?;
    client_settings::save_general_settings(&api.pool, &Value::Object(own)).await?;
    let Json(saved) = get_host_by_id(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radarrs_fields_replace_sonarrs() {
        let shared = json!({"id": 1, "fileDate": "localAirDate", "recycleBin": "",
                            "episodeTitleRequired": "always"});
        let stored = json!({"fileDate": "localAirDate", "movieFileDate": "cinemas"});
        let view = radarr_view(shared, &stored, &MEDIA);
        assert_eq!(view["fileDate"], "cinemas");
        assert_eq!(view["autoRenameFolders"], false);
        assert!(view.get("episodeTitleRequired").is_none());

        let sent = json!({"FILEDATE": "Release", "recycleBin": "/bin",
                          "episodeTitleRequired": "never", "unknown": 1});
        let (shared, own) = split(
            &sent,
            json!({"fileDate": "localAirDate", "recycleBin": "", "episodeTitleRequired": "always"}),
            &MEDIA,
        )
        .unwrap();
        assert_eq!(
            shared,
            json!({"fileDate": "localAirDate", "recycleBin": "/bin", "episodeTitleRequired": "always"}),
            "the shows' own fields and fileDate stay"
        );
        assert_eq!(Value::Object(own), json!({"movieFileDate": "release"}));
        assert!(split(&json!({"movieRuntimeFormat": "days"}), json!({}), &UI).is_err());
    }
}
