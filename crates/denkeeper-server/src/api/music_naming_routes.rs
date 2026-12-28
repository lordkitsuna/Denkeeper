//! Lidarr's `/api/v1/config/naming` (its `NamingConfigController`; D177):
//! the music naming settings and their examples.

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use chrono::Datelike;
use denkeeper_api::ValidationFailure;
use denkeeper_db::music;
use denkeeper_organizer::ColonReplacement;
use denkeeper_organizer::track_file_name_builder::{
    MusicNamingConfig, artist_folder_sample, basic_naming, is_valid_artist_folder_format,
    is_valid_track_format, track_sample,
};
use serde_json::{Value, json};

use crate::api::album_routes::without_nulls;
use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::{lay_over, read_body};
use crate::api::query::Query;

/// The settings' one id.
const NAMING_ID: i32 = 1;

/// Lidarr's `NamingConfigResource` with its `BasicNamingConfig` (filled
/// only by a season and episode pattern; D177); nulls left out.
fn resource(config: &MusicNamingConfig) -> Value {
    let basic = basic_naming(config);
    without_nulls(json!({
        "id": NAMING_ID,
        "renameTracks": config.rename_tracks,
        "replaceIllegalCharacters": config.replace_illegal_characters,
        "colonReplacementFormat": config.colon_replacement.number(),
        "standardTrackFormat": config.standard_track_format,
        "multiDiscTrackFormat": config.multi_disc_track_format,
        "artistFolderFormat": config.artist_folder_format,
        "includeArtistName": basic.include_artist_name,
        "includeAlbumTitle": basic.include_album_title,
        "includeQuality": basic.include_quality,
        "replaceSpaces": basic.replace_spaces,
        "separator": basic.separator,
    }))
}

/// The colon replacement from its number (a number or numeric text);
/// nothing is `Delete`, .NET's default. `None` outside 0 to 4.
fn colon_of(value: Option<&Value>) -> Option<ColonReplacement> {
    let number = match value {
        None | Some(Value::Null) => 0,
        Some(Value::Number(number)) => number.as_i64()?,
        Some(Value::String(text)) => text.trim().parse().ok()?,
        Some(_) => return None,
    };
    if (0..=4).contains(&number) {
        ColonReplacement::from_number(number)
    } else {
        None
    }
}

/// The settings from a resource; fields are read case-insensitively.
fn model(value: &Value) -> Result<MusicNamingConfig, ApiError> {
    let field = |name: &str| {
        value.as_object().and_then(|object| {
            object
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, value)| value)
        })
    };
    let flag = |name: &str| field(name).and_then(Value::as_bool).unwrap_or(false);
    let text = |name: &str| {
        field(name)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let colon_value = field("colonReplacementFormat");
    let colon = colon_of(colon_value).ok_or_else(|| {
        ApiError::BadRequest(format!(
            "Invalid colonReplacementFormat: {}",
            colon_value.unwrap_or(&Value::Null)
        ))
    })?;
    Ok(MusicNamingConfig {
        rename_tracks: flag("renameTracks"),
        replace_illegal_characters: flag("replaceIllegalCharacters"),
        colon_replacement: colon,
        standard_track_format: text("standardTrackFormat"),
        multi_disc_track_format: text("multiDiscTrackFormat"),
        artist_folder_format: text("artistFolderFormat"),
    })
}

/// Lidarr's `ValidTrackFormat` (both track formats) and
/// `ValidArtistFolderFormat` rules, each property's chain in its order.
pub(crate) fn failures(config: &MusicNamingConfig) -> Vec<ValidationFailure> {
    let mut failures = Vec::new();
    let properties = [
        (
            "StandardTrackFormat",
            "Standard Track Format",
            &config.standard_track_format,
        ),
        (
            "MultiDiscTrackFormat",
            "Multi Disc Track Format",
            &config.multi_disc_track_format,
        ),
        (
            "ArtistFolderFormat",
            "Artist Folder Format",
            &config.artist_folder_format,
        ),
    ];
    for (property, label, value) in properties {
        if value.trim().is_empty() {
            failures.push(ValidationFailure::rule(
                property,
                "NotEmptyValidator",
                format!("'{label}' must not be empty."),
                json!(value),
            ));
        }
        // .NET's invalid path characters on Linux: only NUL.
        if value.contains('\0') {
            failures.push(ValidationFailure::rule(
                property,
                "IllegalCharactersValidator",
                "Contains illegal characters: \0".to_owned(),
                json!(value),
            ));
        }
        if property == "ArtistFolderFormat" {
            if !is_valid_artist_folder_format(value) {
                failures.push(ValidationFailure::rule(
                    property,
                    "RegularExpressionValidator",
                    "Must contain Artist name".to_owned(),
                    json!(value),
                ));
            }
        } else if !is_valid_track_format(value) {
            failures.push(ValidationFailure::rule(
                property,
                "ValidStandardTrackFormatValidator",
                "Must contain Track Title and Track numbers OR Original Title".to_owned(),
                json!(value),
            ));
        }
    }
    failures
}

pub async fn get(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    Ok(Json(resource(
        &music::music_naming_config(&api.pool).await?,
    )))
}

/// Any id answers with the one row, as Lidarr.
pub async fn get_by_id(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    get(State(api)).await
}

/// 202 with the settings saved, the fields sent laid over the stored ones
/// (a field left out keeps its value; D212). Lidarr's
/// `ValidateFormatResult` checks nothing for tracks.
pub async fn update(
    State(api): State<ApiState>,
    Path(_id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "naming config")?;
    let Value::Object(sent) = sent else {
        return Err(ApiError::BadRequest(
            "Invalid naming config: not an object".to_owned(),
        ));
    };
    let mut request = resource(&music::music_naming_config(&api.pool).await?);
    if let Value::Object(fields) = &mut request {
        lay_over(fields, &sent);
    }
    let config = model(&request)?;
    let failures = failures(&config);
    if !failures.is_empty() {
        return Err(ApiError::Validation(failures));
    }
    music::save_music_naming_config(&api.pool, &config).await?;
    Ok((StatusCode::ACCEPTED, Json(resource(&config))).into_response())
}

/// The examples for the settings in the query, or the saved ones when it
/// names no id (as Lidarr). The samples' album is released this year.
pub async fn examples(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Value>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let config = if query.int("id")?.unwrap_or(0) == 0 {
        music::music_naming_config(&api.pool).await?
    } else {
        let mut value = json!({
            "renameTracks": query.bool("renameTracks", false)?,
            "replaceIllegalCharacters": query.bool("replaceIllegalCharacters", false)?,
            "standardTrackFormat": query.text("standardTrackFormat"),
            "multiDiscTrackFormat": query.text("multiDiscTrackFormat"),
            "artistFolderFormat": query.text("artistFolderFormat"),
        });
        if let Some(colon) = query.text("colonReplacementFormat") {
            value["colonReplacementFormat"] = json!(colon);
        }
        model(&value)?
    };
    let year = chrono::Local::now().year();
    Ok(Json(without_nulls(json!({
        "singleTrackExample": track_sample(&config, false, year),
        "multiDiscTrackExample": track_sample(&config, true, year),
        "artistFolderExample": (!config.artist_folder_format.trim().is_empty())
            .then(|| artist_folder_sample(&config)),
    }))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colons_read_numbers() {
        assert_eq!(colon_of(Some(&json!(4))), Some(ColonReplacement::Smart));
        assert_eq!(colon_of(Some(&json!("1"))), Some(ColonReplacement::Dash));
        assert_eq!(colon_of(None), Some(ColonReplacement::Delete));
        assert_eq!(colon_of(Some(&json!(5))), None);
        assert_eq!(colon_of(Some(&json!("smart"))), None);
    }

    #[test]
    fn the_defaults_pass_and_empty_formats_fail_each_rule() {
        assert!(
            failures(&MusicNamingConfig::default()).is_empty(),
            "the default naming passes every rule"
        );
        let empty = MusicNamingConfig {
            standard_track_format: String::new(),
            multi_disc_track_format: String::new(),
            artist_folder_format: String::new(),
            ..MusicNamingConfig::default()
        };
        let codes: Vec<(String, String)> = failures(&empty)
            .into_iter()
            .map(|failure| (failure.property_name, failure.error_code))
            .collect();
        assert_eq!(
            codes,
            [
                ("StandardTrackFormat", "NotEmptyValidator"),
                ("StandardTrackFormat", "ValidStandardTrackFormatValidator"),
                ("MultiDiscTrackFormat", "NotEmptyValidator"),
                ("MultiDiscTrackFormat", "ValidStandardTrackFormatValidator"),
                ("ArtistFolderFormat", "NotEmptyValidator"),
                ("ArtistFolderFormat", "RegularExpressionValidator"),
            ]
            .map(|(property, code)| (property.to_owned(), code.to_owned()))
        );
    }
}
