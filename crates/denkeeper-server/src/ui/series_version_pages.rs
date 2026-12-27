//! A series' extra versions on its page (D186, 20e): listed with their
//! profile and files, added, changed and removed. Denkeeper's own: API
//! v5 shows only the main version, so these read and write the database
//! directly.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use denkeeper_db::library::{
    self, EpisodeVersionFile, SaveSeriesVersionError, SeriesVersionDeletion, SeriesVersionRow,
};
use denkeeper_parser::quality::Quality;

use crate::client_info::ClientInfo;
use crate::import::episode_version_files::DeleteVersionFileError;
use crate::ui::form::{field, posted};
use crate::ui::format::format_bytes;
use crate::ui::page_frame;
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
    match quality_named(&ui, &name).await {
        Ok(false) => {}
        Ok(true) => return quality_refused(),
        Err(error) => return page_frame::server_error(&error),
    }
    match library::add_series_version(&ui.pool, id, &name, profile, monitored).await {
        Ok(_) => back(&ui, &slug, "versionAdded"),
        Err(error) => refused(&error),
    }
}

/// The name is a quality's title or name, ignoring case: a main file
/// named by a format ending in ` - {Quality Title}` would end with it
/// and be taken for the version's (D192).
async fn quality_named(ui: &UiState, name: &str) -> Result<bool, denkeeper_db::sqlx::Error> {
    let titles = crate::naming_inputs::quality_titles(&ui.pool).await?;
    let mut endings: Vec<&str> = titles.values().map(String::as_str).collect();
    endings.extend(Quality::ALL.iter().map(|quality| quality.name));
    Ok(denkeeper_organizer::versions::clashes_with(name, &endings))
}

fn quality_refused() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "A version can't be named as a quality: main files ending in one would read as its.",
    )
        .into_response()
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
    let before = match library::series_version(&ui.pool, id, version).await {
        Ok(Some(before)) => before,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let renamed = before.name != name;
    if !before.name.eq_ignore_ascii_case(&name) {
        match quality_named(&ui, &name).await {
            Ok(false) => {}
            Ok(true) => return quality_refused(),
            Err(error) => return page_frame::server_error(&error),
        }
    }
    if let Err(error) =
        library::update_series_version(&ui.pool, id, version, &name, profile, monitored).await
    {
        return refused(&error);
    }
    // Its files take the new ending: left with the old one, no version
    // would end them (D192).
    if renamed {
        let files = crate::import::episode_version_files::rename_version_files(
            &ui.pool,
            id,
            version,
            &before.name,
            &name,
        );
        if let Err(error) = files.await {
            return page_frame::server_error(&error);
        }
    }
    back(&ui, &slug, "versionSaved")
}

/// `POST /series/{slug}/versions/{id}/delete`: removes a version, then
/// its files to the recycle bin (left behind, files named for a version
/// that's gone could be taken as the main one's). Never the files first:
/// a grab linking a download in between keeps the version, which would
/// then be left without them.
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
    // Checked again under the delete's lock; this spares the files.
    match library::series_version_downloads_in_queue(&ui.pool, version).await {
        Ok(0) => {}
        Ok(_) => return in_queue(),
        Err(error) => return page_frame::server_error(&error),
    }
    // Dry run (D178): the files' deletes are planned and their records
    // stay, so the version stays too; without it, its files would read
    // as the main version's at the next scan (D192).
    if crate::dry_run::active() {
        let files = match library::episode_version_files(&ui.pool, id, Some(version)).await {
            Ok(files) => files,
            Err(error) => return page_frame::server_error(&error),
        };
        let planned = crate::import::episode_version_files::delete_version_files(
            &ui.pool, id, &files, "Manual",
        );
        return match planned.await {
            Ok(()) => (StatusCode::CONFLICT, crate::dry_run::NOT_DONE).into_response(),
            Err(DeleteVersionFileError::RootFolder(message)) => {
                (StatusCode::BAD_REQUEST, message).into_response()
            }
            Err(error) => page_frame::server_error(&format!("{error:?}")),
        };
    }
    match crate::import::episode_version_files::delete_version(&ui.pool, id, version).await {
        Ok(SeriesVersionDeletion::Deleted) => back(&ui, &slug, "versionDeleted"),
        Ok(SeriesVersionDeletion::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Ok(SeriesVersionDeletion::DownloadsInQueue) => in_queue(),
        Err(DeleteVersionFileError::RootFolder(message)) => {
            (StatusCode::BAD_REQUEST, message).into_response()
        }
        Err(error) => page_frame::server_error(&format!("{error:?}")),
    }
}

/// A version with downloads in the queue isn't removed: deleting its
/// link would make them the main version's.
fn in_queue() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "The version has downloads in the queue; remove them first.",
    )
        .into_response()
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
        "name": command_names::SERIES_VERSIONS_SEARCH,
        "versionIds": [version],
        "seasonNumber": season,
    });
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => back(&ui, &slug, command_names::SEASON_SEARCH),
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
            date_added: chrono::Utc::now(),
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
        assert!(!items[1].monitored, "the unmonitored version shows so");
    }
}
