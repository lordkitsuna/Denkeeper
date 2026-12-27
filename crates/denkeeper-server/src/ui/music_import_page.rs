//! Music > Manual Import (Lidarr's `InteractiveImport` modal; D177): a
//! folder's or a download's audio with its decisions, each row's album,
//! quality and group editable; Recheck matches the files to the chosen
//! album's tracks again, Import queues `ManualImport`. Over
//! `/api/v1/manualimport`.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::commands::command_names;
use denkeeper_profiles::music_profiles::music_default_definitions;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/music/import";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportQuery {
    folder: Option<String>,
    download_id: Option<String>,
}

/// One file's row; `index` names its form fields.
#[derive(Debug, Default, Clone)]
struct ImportRow {
    index: usize,
    path: String,
    name: String,
    download_id: String,
    size: String,
    checked: bool,
    album_id: i64,
    /// The album the release and tracks were found in; a row whose album
    /// changed since needs a Recheck.
    checked_album: i64,
    release_id: i64,
    /// Comma-separated.
    track_ids: String,
    tracks: String,
    quality_id: i64,
    revision_version: i64,
    revision_real: i64,
    release_group: String,
    rejections: Vec<String>,
}

struct Choice {
    value: i64,
    label: String,
}

/// An artist's albums, for one `<optgroup>`.
struct ArtistAlbums {
    artist: String,
    albums: Vec<Choice>,
}

#[derive(Template)]
#[template(path = "music_manual_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    folder: String,
    download_id: String,
    error: Option<String>,
    rows: Vec<ImportRow>,
    albums: Vec<ArtistAlbums>,
    qualities: Vec<Choice>,
    mode: String,
    /// The folder asked for isn't there, so the page says so rather than
    /// that it holds no files.
    folder_missing: bool,
}

fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

fn row_of(index: usize, item: &Value) -> ImportRow {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let rejections: Vec<String> = item["rejections"]
        .as_array()
        .map(|rejections| {
            rejections
                .iter()
                .filter_map(|rejection| rejection["reason"].as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let tracks = item["tracks"].as_array().cloned().unwrap_or_default();
    let album_id = item["album"]["id"].as_i64().unwrap_or_default();
    ImportRow {
        index,
        path: text("path"),
        name: text("name"),
        download_id: text("downloadId"),
        size: format_bytes(item["size"].as_i64().unwrap_or_default()),
        checked: rejections.is_empty() && album_id > 0 && !tracks.is_empty(),
        album_id,
        checked_album: album_id,
        release_id: item["albumReleaseId"].as_i64().unwrap_or_default(),
        track_ids: tracks
            .iter()
            .filter_map(|track| track["id"].as_i64())
            .map(|id| id.to_string())
            .collect::<Vec<_>>()
            .join(","),
        tracks: tracks
            .iter()
            .map(|track| {
                format!(
                    "{}. {}",
                    track["absoluteTrackNumber"].as_i64().unwrap_or_default(),
                    track["title"].as_str().unwrap_or_default()
                )
            })
            .collect::<Vec<_>>()
            .join(", "),
        quality_id: item["quality"]["quality"]["id"]
            .as_i64()
            .unwrap_or_default(),
        revision_version: item["quality"]["revision"]["version"].as_i64().unwrap_or(1),
        revision_real: item["quality"]["revision"]["real"]
            .as_i64()
            .unwrap_or_default(),
        release_group: text("releaseGroup"),
        rejections,
    }
}

/// The library's albums by artist, and each album's artist.
async fn library_albums(ui: &UiState) -> Result<(Vec<ArtistAlbums>, HashMap<i64, i64>), Response> {
    let artists: Vec<Value> = ui
        .api()
        .get("/api/v1/artist")
        .await
        .map_err(|error| page_frame::server_error(&error))?;
    let albums: Vec<Value> = ui
        .api()
        .get("/api/v1/album")
        .await
        .map_err(|error| page_frame::server_error(&error))?;
    let mut owners = HashMap::new();
    let mut grouped: Vec<ArtistAlbums> = Vec::new();
    let mut artists: Vec<&Value> = artists.iter().collect();
    artists.sort_by_key(|artist| {
        artist["sortName"]
            .as_str()
            .or(artist["artistName"].as_str())
            .unwrap_or_default()
            .to_lowercase()
    });
    for artist in artists {
        let artist_id = artist["id"].as_i64().unwrap_or_default();
        let mut choices: Vec<(String, Choice)> = albums
            .iter()
            .filter(|album| album["artistId"].as_i64() == Some(artist_id))
            .map(|album| {
                let id = album["id"].as_i64().unwrap_or_default();
                owners.insert(id, artist_id);
                let date = album["releaseDate"].as_str().unwrap_or_default().to_owned();
                let year = date.get(..4).unwrap_or_default().to_owned();
                let title = album["title"].as_str().unwrap_or_default();
                let label = if year.is_empty() {
                    title.to_owned()
                } else {
                    format!("{title} ({year})")
                };
                (date, Choice { value: id, label })
            })
            .collect();
        if choices.is_empty() {
            continue;
        }
        choices.sort_by(|a, b| a.0.cmp(&b.0));
        grouped.push(ArtistAlbums {
            artist: artist["artistName"].as_str().unwrap_or_default().to_owned(),
            albums: choices.into_iter().map(|(_, choice)| choice).collect(),
        });
    }
    Ok((grouped, owners))
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    query: &ImportQuery,
    rows: Vec<ImportRow>,
    error: Option<String>,
    mode: &str,
) -> Response {
    let albums = match library_albums(ui).await {
        Ok((albums, _)) => albums,
        Err(response) => return response,
    };
    let qualities = music_default_definitions()
        .iter()
        .map(|definition| Choice {
            value: i64::from(definition.quality.id),
            label: definition.quality.name.to_owned(),
        })
        .collect();
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Manual Import", PATH),
        here: format!("{}{PATH}", ui.url_base),
        folder: query.folder.clone().unwrap_or_default(),
        download_id: query.download_id.clone().unwrap_or_default(),
        folder_missing: crate::ui::manual_import_page::folder_missing(
            query.folder.as_deref().unwrap_or_default(),
        )
        .await,
        error,
        rows,
        albums,
        qualities,
        mode: mode.to_owned(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /music/import`: the folder form, and with `folder` or
/// `downloadId`, its files (the album's library files aren't listed).
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    let path = match (
        query.download_id.as_deref().filter(|id| !id.is_empty()),
        query
            .folder
            .as_deref()
            .filter(|folder| !folder.trim().is_empty()),
    ) {
        (Some(id), _) => Some(format!(
            "/api/v1/manualimport?downloadId={}&replaceExistingFiles=false",
            encode(id)
        )),
        (None, Some(folder)) => Some(format!(
            "/api/v1/manualimport?folder={}&replaceExistingFiles=false",
            encode(folder.trim())
        )),
        (None, None) => None,
    };
    let items: Vec<Value> = match path {
        Some(path) => match ui.api().get(&path).await {
            Ok(items) => items,
            Err(error) => return page_frame::server_error(&error),
        },
        None => Vec::new(),
    };
    let rows = items
        .iter()
        .filter(|item| item["additionalFile"] != true)
        .enumerate()
        .map(|(index, item)| row_of(index, item))
        .collect();
    render(&ui, &viewer, &query, rows, None, "auto").await
}

fn posted_rows(fields: &[(String, String)]) -> Vec<ImportRow> {
    let mut rows: HashMap<usize, ImportRow> = HashMap::new();
    for (name, value) in fields {
        let Some((field, index)) = name.rsplit_once('_') else {
            continue;
        };
        let Ok(index) = index.parse::<usize>() else {
            continue;
        };
        let row = rows.entry(index).or_default();
        row.index = index;
        let number = || value.trim().parse::<i64>().unwrap_or_default();
        match field {
            "path" => row.path = value.clone(),
            "name" => row.name = value.clone(),
            "downloadId" => row.download_id = value.clone(),
            "import" => row.checked = true,
            "album" => row.album_id = number(),
            "checkedAlbum" => row.checked_album = number(),
            "release" => row.release_id = number(),
            "trackIds" => row.track_ids = value.clone(),
            "tracks" => row.tracks = value.clone(),
            "quality" => row.quality_id = number(),
            "revisionVersion" => row.revision_version = number(),
            "revisionReal" => row.revision_real = number(),
            "releaseGroup" => row.release_group = value.trim().to_owned(),
            _ => {}
        }
    }
    let mut indexed: Vec<(usize, ImportRow)> = rows.into_iter().collect();
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, row)| row).collect()
}

fn quality_of(row: &ImportRow) -> Value {
    json!({
        "quality": {"id": row.quality_id},
        "revision": {"version": row.revision_version.max(1), "real": row.revision_real},
    })
}

fn track_ids(row: &ImportRow) -> Vec<i64> {
    row.track_ids
        .split(',')
        .filter_map(|id| id.trim().parse().ok())
        .collect()
}

/// `POST /music/import`: Recheck matches the rows to their albums again;
/// Import queues `ManualImport` with the checked rows, the album's files
/// kept unless a new file holds their tracks.
pub async fn submit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(fields): Form<Vec<(String, String)>>,
) -> Response {
    let value = |name: &str| {
        fields
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.clone())
    };
    let query = ImportQuery {
        folder: value("folder"),
        download_id: value("downloadId"),
    };
    let mode = match value("importMode").as_deref() {
        Some("move") => "move",
        Some("copy") => "copy",
        _ => "auto",
    };
    let rows = posted_rows(&fields);
    let owners = match library_albums(&ui).await {
        Ok((_, owners)) => owners,
        Err(response) => return response,
    };
    let artist_of = |row: &ImportRow| owners.get(&row.album_id).copied();
    if value("action").as_deref() == Some("import") {
        let picked: Vec<&ImportRow> = rows.iter().filter(|row| row.checked).collect();
        let unmatched: Vec<&str> = picked
            .iter()
            .filter(|row| {
                artist_of(row).is_none()
                    || row.album_id != row.checked_album
                    || track_ids(row).is_empty()
            })
            .map(|row| row.name.as_str())
            .collect();
        let error = if picked.is_empty() {
            Some("Pick at least one file to import.".to_owned())
        } else if !unmatched.is_empty() {
            Some(format!(
                "Choose an album and Recheck for: {}",
                unmatched.join(", ")
            ))
        } else {
            None
        };
        if let Some(error) = error {
            return render(&ui, &viewer, &query, rows, Some(error), mode).await;
        }
        let files: Vec<Value> = picked
            .iter()
            .map(|row| {
                json!({
                    "path": row.path,
                    "artistId": artist_of(row),
                    "albumId": row.album_id,
                    "albumReleaseId": row.release_id,
                    "trackIds": track_ids(row),
                    "quality": quality_of(row),
                    "releaseGroup": row.release_group,
                    "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
                })
            })
            .collect();
        let body = json!({"name": command_names::MANUAL_IMPORT, "files": files, "importMode": mode,
                          "replaceExistingFiles": false});
        return match ui
            .api()
            .send(Method::POST, "/api/v1/command", Some(&body), Some(&client))
            .await
        {
            Ok(_) => Redirect::to(&format!("{}/system/tasks?queued=ManualImport", ui.url_base))
                .into_response(),
            Err(error) => render(&ui, &viewer, &query, rows, Some(error.summary()), mode).await,
        };
    }
    // Recheck: rows with an album, matched to it again.
    let items: Vec<Value> = rows
        .iter()
        .filter_map(|row| {
            let artist = artist_of(row)?;
            let release = if row.album_id == row.checked_album {
                row.release_id
            } else {
                0
            };
            Some(json!({
                "path": row.path,
                "artistId": artist,
                "albumId": row.album_id,
                "albumReleaseId": release,
                "quality": quality_of(row),
                "releaseGroup": (!row.release_group.is_empty()).then_some(&row.release_group),
                "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
                "replaceExistingFiles": false,
            }))
        })
        .collect();
    let rechecked: Vec<Value> = if items.is_empty() {
        Vec::new()
    } else {
        match ui
            .api()
            .send(
                Method::POST,
                "/api/v1/manualimport",
                Some(&json!(items)),
                Some(&client),
            )
            .await
        {
            Ok(Value::Array(items)) => items,
            Ok(_) => Vec::new(),
            Err(error) => {
                return render(&ui, &viewer, &query, rows, Some(error.summary()), mode).await;
            }
        }
    };
    // Each row by its path; rows without an album stay as posted.
    let out = rows
        .iter()
        .map(|row| {
            let found = rechecked
                .iter()
                .find(|item| item["path"] == row.path.as_str() && item["additionalFile"] != true);
            match found {
                Some(item) if artist_of(row).is_some() => {
                    let mut fresh = row_of(row.index, item);
                    fresh.name.clone_from(&row.name);
                    fresh.size.clone_from(&row.size);
                    fresh.checked = row.checked || fresh.checked;
                    fresh
                }
                _ => ImportRow {
                    checked: false,
                    rejections: vec!["Unknown Album".to_owned()],
                    ..row.clone()
                },
            }
        })
        .collect();
    render(&ui, &viewer, &query, out, None, mode).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_back_by_index() {
        let fields: Vec<(String, String)> = [
            ("folder", "/downloads/x"),
            ("path_1", "/downloads/x/02.flac"),
            ("album_1", "7"),
            ("checkedAlbum_1", "7"),
            ("trackIds_1", "3, 4"),
            ("path_0", "/downloads/x/01.flac"),
            ("import_0", "on"),
            ("quality_0", "6"),
        ]
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
        let rows = posted_rows(&fields);
        assert_eq!(rows.len(), 2);
        assert!(
            rows[0].checked && !rows[1].checked,
            "only the row whose box was ticked is checked"
        );
        assert_eq!((rows[0].quality_id, rows[1].album_id), (6, 7));
        assert_eq!(track_ids(&rows[1]), [3, 4]);
    }
}
