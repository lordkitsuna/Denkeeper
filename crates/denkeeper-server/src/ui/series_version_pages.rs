//! A series' extra versions on its page (D186, 20e): listed with their
//! profile and files, added, changed and removed. Denkeeper's own: API
//! v5 shows only the main version, so these read and write the database
//! directly.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::library::{self, EpisodeVersionFile, SaveSeriesVersionError, SeriesVersionRow};

use crate::api::api_error::ApiError;
use crate::client_info::ClientInfo;
use crate::ui::delay_profile_pages::{field, posted};
use crate::ui::page_frame;
use crate::ui::series_index_page::format_bytes;
use crate::ui::ui_state::UiState;

/// A version as the series' page lists it.
pub(crate) struct SeriesVersionItem {
    pub(crate) id: i32,
    pub(crate) name: String,
    pub(crate) quality_profile_id: i32,
    pub(crate) quality_profile: String,
    pub(crate) monitored: bool,
    /// How many episode files it has.
    pub(crate) files: usize,
    /// Their size on disk.
    pub(crate) size: String,
}

/// The series' versions for its page, with their profiles' names and
/// their files' count and size.
pub(crate) fn version_items(
    versions: Vec<SeriesVersionRow>,
    files: &[EpisodeVersionFile],
    profiles: &[(i32, String)],
) -> Vec<SeriesVersionItem> {
    versions
        .into_iter()
        .map(|version| {
            let own: Vec<&EpisodeVersionFile> = files
                .iter()
                .filter(|file| file.version_id == version.id)
                .collect();
            SeriesVersionItem {
                files: own.len(),
                size: format_bytes(own.iter().map(|file| file.size).sum()),
                quality_profile: profiles
                    .iter()
                    .find(|(id, _)| *id == version.quality_profile_id)
                    .map(|(_, name)| name.clone())
                    .unwrap_or_default(),
                id: version.id,
                name: version.name,
                quality_profile_id: version.quality_profile_id,
                monitored: version.monitored,
            }
        })
        .collect()
}

/// The series' versions as its page lists them.
///
/// # Errors
/// The database's.
pub(crate) async fn versions_of(
    ui: &UiState,
    series_id: i32,
    profiles: &[(i32, String)],
) -> Result<Vec<SeriesVersionItem>, denkeeper_db::sqlx::Error> {
    let versions = library::series_versions(&ui.pool, Some(&[series_id])).await?;
    let files = library::episode_version_files(&ui.pool, series_id, None).await?;
    Ok(version_items(versions, &files, profiles))
}

fn back(ui: &UiState, slug: &str, notice: &str) -> Response {
    Redirect::to(&format!(
        "{}/series/{slug}?notice={notice}#versions",
        ui.url_base
    ))
    .into_response()
}

fn refused(error: &SaveSeriesVersionError) -> Response {
    match error {
        SaveSeriesVersionError::Database(error) => page_frame::server_error(error),
        SaveSeriesVersionError::Missing => StatusCode::NOT_FOUND.into_response(),
        other => (StatusCode::BAD_REQUEST, other.to_string()).into_response(),
    }
}

/// The form's name, profile and monitoring.
fn read_form(body: &Bytes) -> Option<(String, i32, bool)> {
    let posted = posted(body);
    let name = field(&posted, "name")?.trim().to_owned();
    let profile = field(&posted, "qualityProfileId")?.parse().ok()?;
    Some((name, profile, field(&posted, "monitored") == Some("on")))
}

async fn series_id(ui: &UiState, slug: &str) -> Result<i32, Response> {
    match library::series_id_by_slug(&ui.pool, slug).await {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(StatusCode::NOT_FOUND.into_response()),
        Err(error) => Err(page_frame::server_error(&error)),
    }
}

fn unnamed() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "Give the version a name and a profile.",
    )
        .into_response()
}

/// `POST /series/{slug}/versions`: adds a version (`name`,
/// `qualityProfileId`, `monitored`).
pub async fn add(State(ui): State<UiState>, Path(slug): Path<String>, body: Bytes) -> Response {
    let id = match series_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((name, profile, monitored)) = read_form(&body) else {
        return unnamed();
    };
    match library::add_series_version(&ui.pool, id, &name, profile, monitored).await {
        Ok(_) => back(&ui, &slug, "versionAdded"),
        Err(error) => refused(&error),
    }
}

/// `POST /series/{slug}/versions/{id}`: changes a version.
pub async fn update(
    State(ui): State<UiState>,
    Path((slug, version)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let id = match series_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((name, profile, monitored)) = read_form(&body) else {
        return unnamed();
    };
    match library::update_series_version(&ui.pool, id, version, &name, profile, monitored).await {
        Ok(()) => back(&ui, &slug, "versionSaved"),
        Err(error) => refused(&error),
    }
}

/// `POST /series/{slug}/versions/{id}/delete`: removes a version, its
/// files to the recycle bin first (left behind, files named for a
/// version that's gone could be taken as the main one's).
pub async fn delete(
    State(ui): State<UiState>,
    Path((slug, version)): Path<(String, i32)>,
) -> Response {
    let id = match series_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match library::series_version(&ui.pool, id, version).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    }
    match library::series_version_downloads_in_queue(&ui.pool, version).await {
        Ok(0) => {}
        Ok(_) => {
            return (
                StatusCode::BAD_REQUEST,
                "The version has downloads in the queue; remove them first.",
            )
                .into_response();
        }
        Err(error) => return page_frame::server_error(&error),
    }
    let files = match library::episode_version_files(&ui.pool, id, Some(version)).await {
        Ok(files) => files,
        Err(error) => return page_frame::server_error(&error),
    };
    match crate::import::episode_version_files::delete_version_files(&ui.pool, id, &files, "Manual")
        .await
    {
        Ok(()) => {}
        Err(ApiError::Conflict(message)) => {
            return (StatusCode::BAD_REQUEST, message).into_response();
        }
        Err(error) => return page_frame::server_error(&format!("{error:?}")),
    }
    match library::delete_series_version(&ui.pool, id, version).await {
        Ok(true) => back(&ui, &slug, "versionDeleted"),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /series/{slug}/versions/{id}/search`: the version's automatic
/// search of a season (`season`; `SeriesVersionsSearch`).
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, version)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let id = match series_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match library::series_version(&ui.pool, id, version).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    }
    let posted = posted(&body);
    let season: Option<i32> = field(&posted, "season").and_then(|season| season.parse().ok());
    let body = serde_json::json!({
        "name": "SeriesVersionsSearch",
        "versionIds": [version],
        "seasonNumber": season,
    });
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => back(&ui, &slug, "SeasonSearch"),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn items_count_each_versions_files() {
        let version = |id: i32, name: &str| SeriesVersionRow {
            id,
            series_id: 1,
            name: name.to_owned(),
            quality_profile_id: 4,
            monitored: id == 1,
            added: chrono::Utc::now(),
        };
        let file = |id: i32, version_id: i32| EpisodeVersionFile {
            id,
            version_id,
            series_id: 1,
            relative_path: format!("f{id}.mkv"),
            size: 1024,
            release_group: None,
            scene_name: None,
            original_file_path: None,
            indexer_flags: 0,
            indexer: None,
            quality: serde_json::json!({}),
            languages: serde_json::json!([]),
            episode_ids: vec![id],
        };
        let items = version_items(
            vec![version(1, "2160p"), version(2, "Dub")],
            &[file(1, 1), file(2, 1), file(3, 2)],
            &[(4, "Ultra-HD".to_owned())],
        );
        assert_eq!(items.len(), 2);
        assert_eq!((items[0].files, items[0].size.as_str()), (2, "2 KiB"));
        assert_eq!(items[0].quality_profile, "Ultra-HD");
        assert_eq!(items[1].files, 1);
        assert!(!items[1].monitored);
    }
}
