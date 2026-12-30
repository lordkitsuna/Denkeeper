//! Movies > Manual Import (Radarr's `InteractiveImport` modal; D152): a
//! folder's, a download's or a movie's files with their decisions, each
//! row's movie, quality, language and group editable, checked again with
//! Recheck and imported with the `ManualImport` command. Over
//! `/api/v3/manualimport` (D151).

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::commands::command_names;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_profiles::movie_profiles::movie_default_definitions;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/movies/import";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportQuery {
    folder: Option<String>,
    download_id: Option<String>,
    movie_id: Option<i32>,
}

/// One file's row; `index` names its form fields.
struct ImportRow {
    index: usize,
    path: String,
    relative_path: String,
    folder_name: String,
    download_id: String,
    size: String,
    checked: bool,
    movie_id: i64,
    quality_id: i64,
    revision_version: i64,
    revision_real: i64,
    language_id: i64,
    release_group: String,
    /// The listing's `indexerFlags` (the grab's), posted back so the
    /// import keeps them.
    indexer_flags: i64,
    rejections: Vec<String>,
}

struct Choice {
    value: i64,
    label: String,
}

#[derive(Template)]
#[template(path = "movie_manual_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    folder: String,
    download_id: String,
    movie_id: i32,
    error: Option<String>,
    rows: Vec<ImportRow>,
    movies: Vec<Choice>,
    qualities: Vec<Choice>,
    languages: Vec<Choice>,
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
    ImportRow {
        index,
        path: text("path"),
        relative_path: text("relativePath"),
        folder_name: text("folderName"),
        download_id: text("downloadId"),
        size: format_bytes(item["size"].as_i64().unwrap_or_default()),
        // A movie's own file is there already: not picked.
        checked: rejections.is_empty()
            && item["movie"]["id"].is_i64()
            && !item["movieFileId"].is_i64(),
        movie_id: item["movie"]["id"].as_i64().unwrap_or_default(),
        quality_id: item["quality"]["quality"]["id"]
            .as_i64()
            .unwrap_or_default(),
        revision_version: item["quality"]["revision"]["version"].as_i64().unwrap_or(1),
        revision_real: item["quality"]["revision"]["real"]
            .as_i64()
            .unwrap_or_default(),
        language_id: item["languages"][0]["id"].as_i64().unwrap_or_default(),
        release_group: text("releaseGroup"),
        indexer_flags: item["indexerFlags"].as_i64().unwrap_or_default(),
        rejections,
    }
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    query: &ImportQuery,
    rows: Vec<ImportRow>,
    error: Option<String>,
    mode: &str,
) -> Response {
    // The rows, not the API's resources: only names are shown, and a
    // resource reads every file with its scoring (the audit's P1).
    let movies = match denkeeper_db::movies::movies(&ui.pool).await {
        Ok(movies) => movies,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut movies: Vec<Choice> = movies
        .iter()
        .map(|movie| Choice {
            value: i64::from(movie.id),
            label: format!("{} ({})", movie.title, movie.year),
        })
        .collect();
    movies.sort_by_key(|choice| choice.label.to_lowercase());
    let qualities = movie_default_definitions()
        .iter()
        .map(|definition| Choice {
            value: i64::from(definition.quality.id),
            label: definition.quality.name.to_owned(),
        })
        .collect();
    let mut languages: Vec<MovieLanguage> = MovieLanguage::ALL
        .iter()
        .copied()
        .filter(|language| language.id >= 0)
        .collect();
    languages.sort_by_key(|language| (language.id > 0, language.name.to_lowercase()));
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Manual Import", PATH),
        here: format!("{}{PATH}", ui.url_base),
        folder: query.folder.clone().unwrap_or_default(),
        download_id: query.download_id.clone().unwrap_or_default(),
        movie_id: query.movie_id.unwrap_or_default(),
        folder_missing: crate::ui::manual_import_page::folder_missing(
            query.folder.as_deref().unwrap_or_default(),
        )
        .await,
        error,
        rows,
        movies,
        qualities,
        languages: languages
            .into_iter()
            .map(|language| Choice {
                value: i64::from(language.id),
                label: language.name.to_owned(),
            })
            .collect(),
        mode: mode.to_owned(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /movies/import`: the folder form, and with `folder`, `downloadId`
/// or `movieId`, its files.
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
        query.movie_id.filter(|id| *id > 0),
    ) {
        (Some(id), _, _) => Some(format!("/api/v3/manualimport?downloadId={}", encode(id))),
        (None, Some(folder), _) => Some(format!(
            "/api/v3/manualimport?folder={}&filterExistingFiles=true",
            encode(folder.trim())
        )),
        (None, None, Some(movie_id)) => Some(format!("/api/v3/manualimport?movieId={movie_id}")),
        (None, None, None) => None,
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
        .enumerate()
        .map(|(index, item)| row_of(index, item))
        .collect();
    render(&ui, &viewer, &query, rows, None, "auto").await
}

/// A posted row, read back from its indexed fields.
#[derive(Debug, Default, Clone)]
struct PostedRow {
    path: String,
    relative_path: String,
    /// The size as the listing showed it: Recheck's answer has none.
    size: String,
    folder_name: String,
    download_id: String,
    checked: bool,
    movie_id: i64,
    quality_id: i64,
    revision_version: i64,
    revision_real: i64,
    language_id: i64,
    release_group: String,
    indexer_flags: i64,
}

fn posted_rows(fields: &[(String, String)]) -> Vec<PostedRow> {
    let mut rows: HashMap<usize, PostedRow> = HashMap::new();
    for (name, value) in fields {
        let Some((field, index)) = name.rsplit_once('_') else {
            continue;
        };
        let Ok(index) = index.parse::<usize>() else {
            continue;
        };
        let row = rows.entry(index).or_default();
        let number = || value.trim().parse::<i64>().unwrap_or_default();
        match field {
            "path" => row.path = value.clone(),
            "relativePath" => row.relative_path = value.clone(),
            "size" => row.size = value.clone(),
            "folderName" => row.folder_name = value.clone(),
            "downloadId" => row.download_id = value.clone(),
            "import" => row.checked = true,
            "movie" => row.movie_id = number(),
            "quality" => row.quality_id = number(),
            "revisionVersion" => row.revision_version = number(),
            "revisionReal" => row.revision_real = number(),
            "language" => row.language_id = number(),
            "releaseGroup" => row.release_group = value.trim().to_owned(),
            "indexerFlags" => row.indexer_flags = number(),
            _ => {}
        }
    }
    let mut indexed: Vec<(usize, PostedRow)> = rows.into_iter().collect();
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, row)| row).collect()
}

fn quality_of(row: &PostedRow) -> Value {
    json!({
        "quality": {"id": row.quality_id},
        "revision": {"version": row.revision_version.max(1), "real": row.revision_real},
    })
}

/// `POST /movies/import`: Recheck judges the rows again with what was
/// changed; Import queues `ManualImport` with the checked rows.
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
        movie_id: value("movieId").and_then(|id| id.parse().ok()),
    };
    let mode = match value("importMode").as_deref() {
        Some("move") => "move",
        Some("copy") => "copy",
        _ => "auto",
    };
    let rows = posted_rows(&fields);
    let shown = |error: Option<String>| {
        let rows: Vec<ImportRow> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| ImportRow {
                index,
                path: row.path.clone(),
                relative_path: row.relative_path.clone(),
                folder_name: row.folder_name.clone(),
                download_id: row.download_id.clone(),
                size: row.size.clone(),
                checked: row.checked,
                movie_id: row.movie_id,
                quality_id: row.quality_id,
                revision_version: row.revision_version,
                revision_real: row.revision_real,
                language_id: row.language_id,
                release_group: row.release_group.clone(),
                indexer_flags: row.indexer_flags,
                rejections: Vec::new(),
            })
            .collect();
        (rows, error)
    };
    if value("action").as_deref() == Some("import") {
        let picked: Vec<&PostedRow> = rows.iter().filter(|row| row.checked).collect();
        let missing: Vec<&str> = picked
            .iter()
            .filter(|row| row.movie_id <= 0)
            .map(|row| row.relative_path.as_str())
            .collect();
        let error = if picked.is_empty() {
            Some("Pick at least one file to import.".to_owned())
        } else if !missing.is_empty() {
            Some(format!("Choose a movie for: {}", missing.join(", ")))
        } else {
            None
        };
        if let Some(error) = error {
            let (rows, error) = shown(Some(error));
            return render(&ui, &viewer, &query, rows, error, mode).await;
        }
        let files: Vec<Value> = picked
            .iter()
            .map(|row| {
                json!({
                    "path": row.path,
                    "folderName": row.folder_name,
                    "movieId": row.movie_id,
                    "quality": quality_of(row),
                    "languages": [{"id": row.language_id}],
                    "releaseGroup": row.release_group,
                    "indexerFlags": row.indexer_flags,
                    "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
                })
            })
            .collect();
        let body =
            json!({"name": command_names::MANUAL_IMPORT, "files": files, "importMode": mode});
        return match ui
            .api()
            .send(Method::POST, "/api/v3/command", Some(&body), Some(&client))
            .await
        {
            Ok(_) => Redirect::to(&format!("{}/system/tasks?queued=ManualImport", ui.url_base))
                .into_response(),
            Err(error) => {
                let (rows, error) = shown(Some(error.summary()));
                render(&ui, &viewer, &query, rows, error, mode).await
            }
        };
    }
    // Recheck: rows with a movie, judged again.
    let items: Vec<Value> = rows
        .iter()
        .filter(|row| row.movie_id > 0)
        .map(|row| {
            json!({
                "path": row.path,
                "movieId": row.movie_id,
                "quality": quality_of(row),
                "languages": [{"id": row.language_id}],
                "releaseGroup": (!row.release_group.is_empty()).then_some(&row.release_group),
                "indexerFlags": row.indexer_flags,
                "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
            })
        })
        .collect();
    let rechecked: Vec<Value> = if items.is_empty() {
        Vec::new()
    } else {
        match ui
            .api()
            .send(
                Method::POST,
                "/api/v3/manualimport",
                Some(&json!(items)),
                Some(&client),
            )
            .await
        {
            Ok(Value::Array(items)) => items,
            Ok(_) => Vec::new(),
            Err(error) => {
                let (rows, error) = shown(Some(error.summary()));
                return render(&ui, &viewer, &query, rows, error, mode).await;
            }
        }
    };
    // Rows without a movie stay as posted, still unknown.
    let mut rechecked = rechecked.into_iter();
    let (posted, _) = shown(None);
    let mut out = Vec::with_capacity(rows.len());
    for ((index, row), mut kept) in rows.iter().enumerate().zip(posted) {
        if row.movie_id > 0
            && let Some(item) = rechecked.next()
        {
            let mut fresh = row_of(index, &item);
            fresh.relative_path.clone_from(&row.relative_path);
            fresh.folder_name.clone_from(&row.folder_name);
            // Radarr's and Sonarr's reprocess answers carry no size.
            fresh.size.clone_from(&row.size);
            fresh.checked = row.checked || fresh.rejections.is_empty();
            out.push(fresh);
        } else {
            kept.checked = false;
            kept.rejections = vec!["Unknown Movie".to_owned()];
            out.push(kept);
        }
    }
    render(&ui, &viewer, &query, out, None, mode).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_read_back_by_index() {
        let fields = vec![
            ("path_1".to_owned(), "/b.mkv".to_owned()),
            ("path_0".to_owned(), "/a.mkv".to_owned()),
            ("import_0".to_owned(), "on".to_owned()),
            ("movie_0".to_owned(), "7".to_owned()),
            ("quality_0".to_owned(), "7".to_owned()),
            ("folder".to_owned(), "/downloads".to_owned()),
        ];
        let rows = posted_rows(&fields);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, "/a.mkv");
        assert!(rows[0].checked, "a row whose box was ticked is checked");
        assert_eq!(rows[0].movie_id, 7);
        assert_eq!(rows[0].quality_id, 7);
        assert_eq!(rows[1].path, "/b.mkv");
        assert!(!rows[1].checked, "a row whose box wasn't sent is unchecked");
    }
}
