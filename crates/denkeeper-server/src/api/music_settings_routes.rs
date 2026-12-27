//! Lidarr's `/api/v1/config/mediamanagement`, `/api/v1/config/ui`,
//! `/api/v1/config/host` and `/api/v1/config/metadataprovider` (D177):
//! the shared settings as Lidarr's resources, Lidarr's own fields
//! stored beside them, as Radarr's (D171).

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use denkeeper_api::ValidationFailure;
use denkeeper_db::client_settings;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::body::read_body;
use crate::api::movie_settings_routes::{
    Kind, Own, Section, Shape, radarr_view, save, split, view,
};

/// Sonarr's media management fields Lidarr's resource doesn't have.
const SONARR_MEDIA: &[&str] = &[
    "autoUnmonitorPreviouslyDownloadedEpisodes",
    "createEmptySeriesFolders",
    "episodeTitleRequired",
    "seasonPackUpgrade",
    "seasonPackUpgradeThreshold",
    "skipFreeSpaceCheckWhenGrabbing",
    "userRejectedExtensions",
];

const MEDIA: Shape = Shape {
    sonarr_only: SONARR_MEDIA,
    own: &[
        Own {
            name: "autoUnmonitorPreviouslyDownloadedTracks",
            stored: "autoUnmonitorPreviouslyDownloadedTracks",
            kind: Kind::Bool,
        },
        Own {
            name: "createEmptyArtistFolders",
            stored: "createEmptyArtistFolders",
            kind: Kind::Bool,
        },
        Own {
            name: "watchLibraryForChanges",
            stored: "watchLibraryForChanges",
            kind: Kind::On,
        },
        Own {
            name: "allowFingerprinting",
            stored: "allowFingerprinting",
            kind: Kind::Named(&["newFiles", "never", "allFiles"]),
        },
        // Lidarr's `FileDateType`; the shows' `fileDate` is Sonarr's.
        Own {
            name: "fileDate",
            stored: "musicFileDate",
            kind: Kind::Named(&["none", "albumReleaseDate"]),
        },
    ],
};

const UI: Shape = Shape {
    sonarr_only: &["headerColor", "timeZone"],
    own: &[
        Own {
            name: "expandAlbumByDefault",
            stored: "expandAlbumByDefault",
            kind: Kind::Bool,
        },
        Own {
            name: "expandSingleByDefault",
            stored: "expandSingleByDefault",
            kind: Kind::Bool,
        },
        Own {
            name: "expandEPByDefault",
            stored: "expandEPByDefault",
            kind: Kind::Bool,
        },
        Own {
            name: "expandBroadcastByDefault",
            stored: "expandBroadcastByDefault",
            kind: Kind::Bool,
        },
        Own {
            name: "expandOtherByDefault",
            stored: "expandOtherByDefault",
            kind: Kind::Bool,
        },
    ],
};

const HOST: Shape = Shape {
    sonarr_only: &[
        "allowedHosts",
        "oidcAuthority",
        "oidcClientId",
        "oidcClientSecret",
        "oidcScopes",
        "oidcUserIdentifier",
        "sslKeyPath",
        "trustedNetworks",
    ],
    own: &[Own {
        name: "trustCgnatIpAddresses",
        stored: "trustCgnatIpAddresses",
        kind: Kind::Bool,
    }],
};

/// Lidarr's `MetadataProviderConfigResource`, all its own, kept with the
/// media management settings. `metadataSource` (a SkyHook server in
/// Lidarr) is kept but not used: Denkeeper asks MusicBrainz itself.
const METADATA: Shape = Shape {
    sonarr_only: &[],
    own: &[
        Own {
            name: "metadataSource",
            stored: "musicMetadataSource",
            kind: Kind::Text,
        },
        Own {
            name: "writeAudioTags",
            stored: "writeAudioTags",
            kind: Kind::Named(&["no", "newFiles", "allFiles", "sync"]),
        },
        Own {
            name: "scrubAudioTags",
            stored: "scrubAudioTags",
            kind: Kind::Bool,
        },
        Own {
            name: "embedCoverArt",
            stored: "embedCoverArt",
            kind: Kind::On,
        },
    ],
};

pub async fn get_media(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_media_by_id(State(api), Path(1)).await
}

pub async fn get_media_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(view(&api, id, Section::Media, &MEDIA).await?))
}

/// 202 with the settings saved: the shared ones as the shows' route saves
/// them, then Lidarr's own.
pub async fn update_media(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    save(api, id, headers, body, Section::Media, &MEDIA).await
}

pub async fn get_ui(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_ui_by_id(State(api), Path(1)).await
}

pub async fn get_ui_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(view(&api, id, Section::Ui, &UI).await?))
}

/// 202 with the settings saved, as [`update_media`].
pub async fn update_ui(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    save(api, id, headers, body, Section::Ui, &UI).await
}

pub async fn get_host(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_host_by_id(State(api), Path(1)).await
}

pub async fn get_host_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    Ok(Json(view(&api, id, Section::Host, &HOST).await?))
}

/// 202 with the settings saved, as [`update_media`].
pub async fn update_host(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    save(api, id, headers, body, Section::Host, &HOST).await
}

pub async fn get_metadata_provider(State(api): State<ApiState>) -> Result<Json<Value>, ApiError> {
    get_metadata_provider_by_id(State(api), Path(1)).await
}

pub async fn get_metadata_provider_by_id(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let stored = client_settings::media_management_settings(&api.pool).await?;
    Ok(Json(radarr_view(json!({"id": id}), &stored, &METADATA)))
}

/// 202 with the settings saved; Lidarr's rule: a metadata source given
/// must be a well-formed absolute URL.
pub async fn update_metadata_provider(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    let sent: Value = read_body(&headers, &body, "metadata provider settings")?;
    let (_, own) = split(&sent, json!({}), &METADATA)?;
    if let Some(source) = own.get("musicMetadataSource").and_then(Value::as_str)
        && !source.trim().is_empty()
        && !is_valid_url(source)
    {
        return Err(ApiError::Validation(vec![ValidationFailure::rule(
            "MetadataSource",
            "UrlValidator",
            format!("Invalid Url: '{source}'"),
            json!(source),
        )]));
    }
    client_settings::save_media_management_settings(&api.pool, &Value::Object(own)).await?;
    let Json(saved) = get_metadata_provider_by_id(State(api), Path(id)).await?;
    Ok((StatusCode::ACCEPTED, Json(saved)).into_response())
}

/// Upstream's `IsValidUrl`: absolute, well formed, no surrounding spaces.
fn is_valid_url(text: &str) -> bool {
    text.trim() == text
        && url::Url::parse(text).is_ok_and(|parsed| parsed.has_host() || parsed.scheme() == "file")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lidarrs_fields_replace_sonarrs() {
        let shared = json!({"id": 1, "fileDate": "localAirDate", "recycleBin": "",
                            "episodeTitleRequired": "always"});
        let view = radarr_view(
            shared,
            &json!({"musicFileDate": "albumReleaseDate"}),
            &MEDIA,
        );
        assert_eq!(view["fileDate"], "albumReleaseDate");
        assert_eq!(view["watchLibraryForChanges"], true);
        assert_eq!(view["allowFingerprinting"], "newFiles");
        assert!(
            view.get("episodeTitleRequired").is_none(),
            "Sonarr's episode fields are left out of Lidarr's view: {view}"
        );

        let view = radarr_view(json!({"id": 1}), &json!({}), &METADATA);
        assert_eq!(
            view,
            json!({"id": 1, "metadataSource": "", "writeAudioTags": "no",
                   "scrubAudioTags": false, "embedCoverArt": true})
        );
        let (_, own) = split(
            &json!({"metadataSource": null, "WRITEAUDIOTAGS": "Sync"}),
            json!({}),
            &METADATA,
        )
        .unwrap();
        assert_eq!(
            Value::Object(own),
            json!({"musicMetadataSource": "", "writeAudioTags": "sync"})
        );
        assert!(
            is_valid_url("https://api.example.org/api/v0.4/"),
            "an https URL with a path is a valid metadata source"
        );
        assert!(!is_valid_url("not a url"), "words are no URL");
        assert!(
            !is_valid_url(" https://example.org"),
            "a URL with a leading space is refused"
        );
    }
}
