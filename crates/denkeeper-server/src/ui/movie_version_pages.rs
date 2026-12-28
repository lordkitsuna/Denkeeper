//! A movie's extra versions on its page (D186): listed with their
//! profile and file, added, changed and removed. Denkeeper's own: the
//! Radarr API shows only the main version, so these read and write the
//! database directly.

use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use denkeeper_db::movies::{
    self, MovieVersionDeletion, MovieVersionFile, MovieVersionRow, SaveMovieVersionError,
};
use denkeeper_parser::movie_quality::MovieQuality;

use crate::client_info::ClientInfo;
use crate::import::movie_file_deletion::{self, DeleteMovieFileError};
use crate::import::movie_rename::rename_version_file;
use crate::ui::form::{field, posted};
use crate::ui::format::format_bytes;
use crate::ui::movie_pages::movie_by_slug;
use crate::ui::page_frame;
use crate::ui::ui_state::UiState;

/// A version as the movie's page lists it.
pub(crate) struct VersionRow {
    pub(crate) id: i32,
    pub(crate) name: String,
    pub(crate) quality_profile_id: i32,
    pub(crate) quality_profile: String,
    pub(crate) monitored: bool,
    /// The file's name, quality and size; `None` while it has none.
    pub(crate) file: Option<(String, String, String)>,
}

/// The movie's versions for its page, with their profiles' names and
/// their files (`quality_titles`: Radarr's quality id to its name).
pub(crate) fn version_rows(
    versions: Vec<MovieVersionRow>,
    files: &[MovieVersionFile],
    profiles: &[(i32, String)],
    quality_titles: &[(i32, String)],
) -> Vec<VersionRow> {
    let named = |list: &[(i32, String)], id: i32| {
        list.iter()
            .find(|(known, _)| *known == id)
            .map(|(_, name)| name.clone())
            .unwrap_or_default()
    };
    versions
        .into_iter()
        .map(|version| VersionRow {
            file: files
                .iter()
                .find(|file| file.version_id == version.id)
                .map(|found| {
                    (
                        found.file.relative_path.clone(),
                        named(quality_titles, found.file.quality_id),
                        format_bytes(found.file.size),
                    )
                }),
            quality_profile: named(profiles, version.quality_profile_id),
            id: version.id,
            name: version.name,
            quality_profile_id: version.quality_profile_id,
            monitored: version.monitored,
        })
        .collect()
}

/// The movie's versions as its page lists them.
///
/// # Errors
/// The database's.
pub(crate) async fn versions_of(
    ui: &UiState,
    movie_id: i32,
    profiles: &[(i32, String)],
) -> Result<Vec<VersionRow>, denkeeper_db::sqlx::Error> {
    let versions = movies::movie_versions(&ui.pool, Some(&[movie_id])).await?;
    let files = movies::movie_version_files(&ui.pool, &[movie_id]).await?;
    let quality_titles: Vec<(i32, String)> = movies::movie_quality_definitions(&ui.pool)
        .await?
        .into_iter()
        .map(|definition| (definition.quality, definition.title))
        .collect();
    Ok(version_rows(versions, &files, profiles, &quality_titles))
}

fn back(ui: &UiState, slug: &str, notice: &str) -> Response {
    Redirect::to(&format!("{}/movies/{slug}?notice={notice}", ui.url_base)).into_response()
}

fn refused(error: &SaveMovieVersionError) -> Response {
    match error {
        SaveMovieVersionError::Database(error) => page_frame::server_error(error),
        SaveMovieVersionError::Missing => StatusCode::NOT_FOUND.into_response(),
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

async fn movie_id(ui: &UiState, slug: &str) -> Result<i32, Response> {
    match movie_by_slug(ui, slug).await {
        Ok(Some((movie, _))) => Ok(movie.id),
        Ok(None) => Err(StatusCode::NOT_FOUND.into_response()),
        Err(error) => Err(page_frame::server_error(&error)),
    }
}

/// `POST /movies/{slug}/versions`: adds a version (`name`,
/// `qualityProfileId`, `monitored`).
pub async fn add(State(ui): State<UiState>, Path(slug): Path<String>, body: Bytes) -> Response {
    let id = match movie_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((name, profile, monitored)) = read_form(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "Give the version a name and a profile.",
        )
            .into_response();
    };
    match quality_named(&ui, &name).await {
        Ok(false) => {}
        Ok(true) => return quality_refused(),
        Err(error) => return page_frame::server_error(&error),
    }
    match movies::add_movie_version(&ui.pool, id, &name, profile, monitored).await {
        Ok(_) => back(&ui, &slug, "versionAdded"),
        Err(error) => refused(&error),
    }
}

/// The name is a quality's title or name, ignoring case: a main file
/// named by a format ending in ` - {Quality Title}` would end with it
/// and be taken for the version's, as a series version's (D192).
async fn quality_named(ui: &UiState, name: &str) -> Result<bool, denkeeper_db::sqlx::Error> {
    let titles: Vec<String> = movies::movie_quality_definitions(&ui.pool)
        .await?
        .into_iter()
        .map(|definition| definition.title)
        .collect();
    let mut endings: Vec<&str> = titles.iter().map(String::as_str).collect();
    endings.extend(MovieQuality::ALL.iter().map(|quality| quality.name));
    Ok(denkeeper_organizer::versions::clashes_with(name, &endings))
}

fn quality_refused() -> Response {
    (
        StatusCode::BAD_REQUEST,
        "A version can't be named as a quality: main files ending in one would read as its.",
    )
        .into_response()
}

/// `POST /movies/{slug}/versions/{id}`: changes a version. A new name
/// renames its file's ending with it (D192).
pub async fn update(
    State(ui): State<UiState>,
    Path((slug, version)): Path<(String, i32)>,
    body: Bytes,
) -> Response {
    let id = match movie_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    let Some((name, profile, monitored)) = read_form(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            "Give the version a name and a profile.",
        )
            .into_response();
    };
    let old_name = match movies::movie_version(&ui.pool, id, version).await {
        Ok(Some(old)) => old.name,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    if !old_name.eq_ignore_ascii_case(&name) {
        match quality_named(&ui, &name).await {
            Ok(false) => {}
            Ok(true) => return quality_refused(),
            Err(error) => return page_frame::server_error(&error),
        }
    }
    if let Err(error) =
        movies::update_movie_version(&ui.pool, id, version, &name, profile, monitored).await
    {
        return refused(&error);
    }
    if old_name != name {
        match rename_version_file(&ui.pool, id, version, &old_name, &name).await {
            Ok(Ok(())) => {}
            Ok(Err(problem)) => {
                return (
                    StatusCode::CONFLICT,
                    format!("The version was saved, but its file wasn't renamed: {problem}"),
                )
                    .into_response();
            }
            Err(error) => return page_frame::server_error(&error),
        }
    }
    back(&ui, &slug, "versionSaved")
}

/// `POST /movies/{slug}/versions/{id}/delete`: removes a version.
pub async fn delete(
    State(ui): State<UiState>,
    Path((slug, version)): Path<(String, i32)>,
) -> Response {
    let id = match movie_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    // A download in the queue would lose where it goes (D186).
    match movies::version_downloads_in_queue(&ui.pool, version).await {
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
    // Dry run (D178): the file's deletion is only planned, so the version
    // stays with it (D192).
    if crate::dry_run::active() {
        let had_file = match delete_version_file(&ui, id, version).await {
            Ok(had_file) => had_file,
            Err(response) => return response,
        };
        if had_file {
            return (
                StatusCode::BAD_REQUEST,
                "Dry run mode: the version's file is only planned to go, so the version stays.",
            )
                .into_response();
        }
    }
    // Counted again with the version locked: a grab may have linked a
    // download since the check above (D192). Its file goes to the recycle
    // bin once the version is gone (left behind, a file named for a
    // version that's gone could be taken as the main one), never before,
    // which would leave a version kept for its download without its file.
    let deleted = movie_file_deletion::delete_version_with_file(&ui.pool, id, version);
    match deleted.await {
        Ok(MovieVersionDeletion::Deleted) => back(&ui, &slug, "versionDeleted"),
        Ok(MovieVersionDeletion::NotFound) => StatusCode::NOT_FOUND.into_response(),
        Ok(MovieVersionDeletion::InQueue) => (
            StatusCode::BAD_REQUEST,
            "The version has downloads in the queue; remove them first.",
        )
            .into_response(),
        Err(DeleteMovieFileError::RootFolder(message)) => {
            (StatusCode::BAD_REQUEST, message).into_response()
        }
        Err(error) => page_frame::server_error(&format!("{error:?}")),
    }
}

/// Deletes the version's file, if it has one, to the recycle bin (only
/// planned in dry run mode); true when it had one.
async fn delete_version_file(ui: &UiState, movie_id: i32, version: i32) -> Result<bool, Response> {
    let files = movies::movie_version_files(&ui.pool, &[movie_id])
        .await
        .map_err(|error| page_frame::server_error(&error))?;
    let Some(found) = files.into_iter().find(|found| found.version_id == version) else {
        return Ok(false);
    };
    match movie_file_deletion::delete_files_of(&ui.pool, &[found.file], Some(version)).await {
        Ok(()) => Ok(true),
        Err(DeleteMovieFileError::RootFolder(message)) => {
            Err((StatusCode::BAD_REQUEST, message).into_response())
        }
        Err(error) => Err(page_frame::server_error(&format!("{error:?}"))),
    }
}

/// `POST /movies/{slug}/versions/{id}/file/delete`: the version's file
/// to the recycle bin, its record gone.
pub async fn delete_file(
    State(ui): State<UiState>,
    Path((slug, version)): Path<(String, i32)>,
) -> Response {
    let id = match movie_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match movies::movie_version(&ui.pool, id, version).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    }
    match delete_version_file(&ui, id, version).await {
        Ok(_) => back(&ui, &slug, "fileDeleted"),
        Err(response) => response,
    }
}

/// `POST /movies/{slug}/versions/{id}/search`: the version's automatic
/// search (`MovieVersionsSearch`).
pub async fn search(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((slug, version)): Path<(String, i32)>,
) -> Response {
    let id = match movie_id(&ui, &slug).await {
        Ok(id) => id,
        Err(response) => return response,
    };
    match movies::movie_version(&ui.pool, id, version).await {
        Ok(Some(_)) => {}
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    }
    let body =
        serde_json::json!({"name": command_names::MOVIE_VERSIONS_SEARCH, "versionIds": [version]});
    match ui
        .api()
        .send(Method::POST, "/api/v3/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => back(&ui, &slug, command_names::MOVIES_SEARCH),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use denkeeper_db::movies::MovieFileRow;

    use super::*;

    #[test]
    fn rows_name_profiles_and_files() {
        let version = |id, name: &str| MovieVersionRow {
            id,
            movie_id: 1,
            name: name.to_owned(),
            quality_profile_id: 5,
            monitored: true,
            added: Utc::now(),
        };
        let file = MovieVersionFile {
            version_id: 2,
            file: MovieFileRow {
                id: 9,
                movie_id: 1,
                relative_path: "Possible Heist (2021) - 2160p.mkv".to_owned(),
                size: 2048,
                date_added: Utc::now(),
                scene_name: None,
                release_group: None,
                edition: None,
                original_file_path: None,
                indexer_flags: 0,
                indexer: None,
                quality_id: 19,
                revision_version: 1,
                revision_real: 0,
                revision_is_repack: false,
                languages: Vec::new(),
                media_info: None,
            },
        };
        let rows = version_rows(
            vec![version(2, "2160p"), version(3, "Remux")],
            &[file],
            &[(5, "Ultra-HD".to_owned())],
            &[(19, "Bluray-2160p".to_owned())],
        );
        assert_eq!(rows[0].quality_profile, "Ultra-HD");
        assert_eq!(
            rows[0].file,
            Some((
                "Possible Heist (2021) - 2160p.mkv".to_owned(),
                "Bluray-2160p".to_owned(),
                "2 KiB".to_owned()
            ))
        );
        assert_eq!(rows[1].file, None);
    }
}
