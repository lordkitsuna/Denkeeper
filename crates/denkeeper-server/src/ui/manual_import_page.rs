//! Wanted > Manual Import (upstream's `InteractiveImport` modal; D64): a
//! folder's or a download's files with their decisions, each row's
//! series, episodes, quality, language and group editable, checked again
//! with Recheck and imported with the `ManualImport` command. Over
//! `/api/v5/manualimport` (D62, D63). A row of a series with extra
//! versions also picks the version to import into (D186), sent as the
//! command's own `versionId`.

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::commands::command_names;
use denkeeper_parser::language::Language;
use denkeeper_profiles::quality_definition::default_definitions;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/wanted/import";

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportQuery {
    folder: Option<String>,
    download_id: Option<String>,
    /// A series' files, stored or not (upstream's `seriesId` listing).
    series_id: Option<i32>,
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
    series_id: i64,
    /// `1x02 1x03`.
    episodes: String,
    quality_id: i64,
    revision_version: i64,
    revision_real: i64,
    language_id: i64,
    release_group: String,
    /// The listing's `indexerFlags` (the grab's), posted back so the
    /// import keeps them.
    indexer_flags: i64,
    rejections: Vec<String>,
    /// The version to import into; `0` for the main one.
    version_id: i64,
    /// The row's series' extra versions, filled in by [`render`]; empty
    /// for a series without any, whose row has no version to pick.
    versions: Vec<Choice>,
}

struct Choice {
    value: i64,
    label: String,
}

#[derive(Template)]
#[template(path = "manual_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    folder: String,
    download_id: String,
    series_id: i32,
    error: Option<String>,
    rows: Vec<ImportRow>,
    series: Vec<Choice>,
    qualities: Vec<Choice>,
    languages: Vec<Choice>,
    mode: String,
    /// A row's series has extra versions, so the table has their column.
    has_versions: bool,
    /// The folder asked for isn't there, so the page says so rather than
    /// that it holds no files.
    folder_missing: bool,
}

/// Whether `folder` was asked for and doesn't exist; a folder that can't
/// be checked counts as there, and the import's own answer stands.
pub(crate) async fn folder_missing(folder: &str) -> bool {
    !folder.is_empty() && !tokio::fs::try_exists(folder).await.unwrap_or(true)
}

fn encode(text: &str) -> String {
    url::form_urlencoded::byte_serialize(text.as_bytes()).collect()
}

fn episode_codes(item: &Value) -> String {
    item["episodes"]
        .as_array()
        .map(|episodes| {
            episodes
                .iter()
                .map(|episode| {
                    format!(
                        "{}x{:02}",
                        episode["seasonNumber"].as_i64().unwrap_or_default(),
                        episode["episodeNumber"].as_i64().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

fn row_of(index: usize, item: &Value) -> ImportRow {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let rejections: Vec<String> = item["rejections"]
        .as_array()
        .map(|rejections| {
            rejections
                .iter()
                .filter_map(|rejection| rejection["message"].as_str().map(str::to_owned))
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
        checked: rejections.is_empty()
            && item["series"]["id"].is_i64()
            && !item["episodeFileId"].is_i64(),
        series_id: item["series"]["id"].as_i64().unwrap_or_default(),
        episodes: episode_codes(item),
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
        version_id: 0,
        versions: Vec::new(),
    }
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    query: &ImportQuery,
    mut rows: Vec<ImportRow>,
    error: Option<String>,
    mode: &str,
) -> Response {
    let series = match denkeeper_db::library::series_names(&ui.pool).await {
        Ok(series) => series,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut series_ids: Vec<i32> = rows
        .iter()
        .filter_map(|row| i32::try_from(row.series_id).ok())
        .filter(|id| *id > 0)
        .collect();
    series_ids.sort_unstable();
    series_ids.dedup();
    let versions = if series_ids.is_empty() {
        Vec::new()
    } else {
        match denkeeper_db::library::series_versions(&ui.pool, Some(series_ids.as_slice())).await {
            Ok(versions) => versions,
            Err(error) => return page_frame::server_error(&error),
        }
    };
    for row in &mut rows {
        row.versions = versions
            .iter()
            .filter(|version| i64::from(version.series_id) == row.series_id)
            .map(|version| Choice {
                value: i64::from(version.id),
                label: version.name.clone(),
            })
            .collect();
        if !row
            .versions
            .iter()
            .any(|choice| choice.value == row.version_id)
        {
            row.version_id = 0;
        }
    }
    let has_versions = rows.iter().any(|row| !row.versions.is_empty());
    let mut series: Vec<Choice> = series
        .into_iter()
        .map(|series| Choice {
            value: i64::from(series.id),
            label: series.title,
        })
        .collect();
    series.sort_by_key(|choice| choice.label.to_lowercase());
    let qualities = default_definitions()
        .iter()
        .map(|definition| Choice {
            value: i64::from(definition.quality.id),
            label: definition.quality.name.to_owned(),
        })
        .collect();
    let mut languages: Vec<Language> = Language::ALL.to_vec();
    languages.sort_by_key(|language| (language.id > 0, language.name.to_lowercase()));
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Manual Import", PATH),
        here: format!("{}{PATH}", ui.url_base),
        folder: query.folder.clone().unwrap_or_default(),
        download_id: query.download_id.clone().unwrap_or_default(),
        series_id: query.series_id.unwrap_or_default(),
        folder_missing: folder_missing(query.folder.as_deref().unwrap_or_default()).await,
        error,
        rows,
        series,
        qualities,
        languages: languages
            .into_iter()
            .map(|language| Choice {
                value: i64::from(language.id),
                label: language.name.to_owned(),
            })
            .collect(),
        mode: mode.to_owned(),
        has_versions,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /wanted/import`: the folder form, and with `folder`, `downloadId`
/// or `seriesId`, its files.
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
        query.series_id.filter(|id| *id > 0),
    ) {
        (Some(id), _, _) => Some(format!("/api/v5/manualimport?downloadIds={}", encode(id))),
        (None, Some(folder), _) => Some(format!(
            "/api/v5/manualimport?folder={}&filterExistingFiles=true",
            encode(folder.trim())
        )),
        (None, None, Some(series_id)) => Some(format!("/api/v5/manualimport?seriesId={series_id}")),
        (None, None, None) => None,
    };
    let items: Vec<Value> = match path {
        Some(path) => match ui.api().get(&path).await {
            Ok(items) => items,
            Err(error) => return page_frame::server_error(&error),
        },
        None => Vec::new(),
    };
    let mut rows: Vec<ImportRow> = items
        .iter()
        .enumerate()
        .map(|(index, item)| row_of(index, item))
        .collect();
    // A download grabbed for a version imports into it unless the user
    // picks another (D192).
    match download_version(&ui, query.download_id.as_deref()).await {
        Ok(Some(version)) => {
            for row in rows
                .iter_mut()
                .filter(|row| row.series_id == i64::from(version.series_id))
            {
                row.version_id = i64::from(version.id);
            }
        }
        Ok(None) => {}
        Err(error) => return page_frame::server_error(&error),
    }
    render(&ui, &viewer, &query, rows, None, "auto").await
}

/// The extra version the download `download_id` was grabbed for, if any.
async fn download_version(
    ui: &UiState,
    download_id: Option<&str>,
) -> Result<Option<denkeeper_db::library::SeriesVersionRow>, denkeeper_db::sqlx::Error> {
    let Some(id) = download_id.filter(|id| !id.is_empty()) else {
        return Ok(None);
    };
    let Some(tracked) = denkeeper_db::downloads::tracked_download_by_download_id(
        &ui.pool,
        denkeeper_profiles::Library::Series,
        id,
    )
    .await?
    else {
        return Ok(None);
    };
    let Some(series_id) = tracked.series_id else {
        return Ok(None);
    };
    match denkeeper_db::library::series_download_versions(&ui.pool, &[tracked.id])
        .await?
        .first()
    {
        Some((_, version_id)) => {
            denkeeper_db::library::series_version(&ui.pool, series_id, *version_id).await
        }
        None => Ok(None),
    }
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
    series_id: i64,
    episodes: String,
    quality_id: i64,
    revision_version: i64,
    revision_real: i64,
    language_id: i64,
    release_group: String,
    indexer_flags: i64,
    version_id: i64,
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
            "series" => row.series_id = number(),
            "episodes" => row.episodes = value.clone(),
            "quality" => row.quality_id = number(),
            "revisionVersion" => row.revision_version = number(),
            "revisionReal" => row.revision_real = number(),
            "language" => row.language_id = number(),
            "releaseGroup" => row.release_group = value.trim().to_owned(),
            "indexerFlags" => row.indexer_flags = number(),
            "version" => row.version_id = number(),
            _ => {}
        }
    }
    let mut indexed: Vec<(usize, PostedRow)> = rows.into_iter().collect();
    indexed.sort_by_key(|(index, _)| *index);
    indexed.into_iter().map(|(_, row)| row).collect()
}

/// `1x02`, `S01E02` or `s1e2`, separated by spaces or commas.
fn parse_codes(text: &str) -> Result<Vec<(i64, i64)>, String> {
    text.split(|c: char| c.is_whitespace() || c == ',')
        .filter(|code| !code.is_empty())
        .map(|code| {
            let lower = code.to_ascii_lowercase();
            let (season, episode) = lower
                .split_once('x')
                .or_else(|| {
                    lower
                        .strip_prefix('s')
                        .and_then(|rest| rest.split_once('e'))
                })
                .ok_or_else(|| format!("'{code}' isn't an episode (1x02 or S01E02)"))?;
            match (season.parse(), episode.parse()) {
                (Ok(season), Ok(episode)) => Ok((season, episode)),
                _ => Err(format!("'{code}' isn't an episode (1x02 or S01E02)")),
            }
        })
        .collect()
}

/// Each posted row's episode codes as ids of its series; the reason a
/// row's can't be read.
async fn episode_ids(ui: &UiState, rows: &[PostedRow]) -> Result<Vec<Vec<i64>>, String> {
    let mut episodes_of: HashMap<i64, Vec<Value>> = HashMap::new();
    let mut all = Vec::with_capacity(rows.len());
    for row in rows {
        let codes = parse_codes(&row.episodes)
            .map_err(|error| format!("{}: {error}", row.relative_path))?;
        if codes.is_empty() || row.series_id <= 0 {
            all.push(Vec::new());
            continue;
        }
        let episodes = match episodes_of.entry(row.series_id) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let episodes: Vec<Value> = ui
                    .api()
                    .get(&format!("/api/v5/episode?seriesId={}", row.series_id))
                    .await
                    .map_err(|error| error.summary())?;
                entry.insert(episodes)
            }
        };
        let mut ids = Vec::new();
        for (season, number) in codes {
            let id = episodes
                .iter()
                .find(|episode| {
                    episode["seasonNumber"].as_i64() == Some(season)
                        && episode["episodeNumber"].as_i64() == Some(number)
                })
                .and_then(|episode| episode["id"].as_i64())
                .ok_or_else(|| {
                    format!(
                        "{}: the series has no episode {season}x{number:02}",
                        row.relative_path
                    )
                })?;
            ids.push(id);
        }
        all.push(ids);
    }
    Ok(all)
}

fn quality_of(row: &PostedRow) -> Value {
    json!({
        "quality": {"id": row.quality_id},
        "revision": {"version": row.revision_version.max(1), "real": row.revision_real},
    })
}

/// `POST /wanted/import`: Recheck judges the rows again with what was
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
        series_id: value("seriesId").and_then(|id| id.parse().ok()),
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
                series_id: row.series_id,
                episodes: row.episodes.clone(),
                quality_id: row.quality_id,
                revision_version: row.revision_version,
                revision_real: row.revision_real,
                language_id: row.language_id,
                release_group: row.release_group.clone(),
                indexer_flags: row.indexer_flags,
                rejections: Vec::new(),
                version_id: row.version_id,
                versions: Vec::new(),
            })
            .collect();
        (rows, error)
    };
    let ids = match episode_ids(&ui, &rows).await {
        Ok(ids) => ids,
        Err(error) => {
            let (rows, error) = shown(Some(error));
            return render(&ui, &viewer, &query, rows, error, mode).await;
        }
    };
    if value("action").as_deref() == Some("import") {
        let picked: Vec<(&PostedRow, &Vec<i64>)> = rows
            .iter()
            .zip(&ids)
            .filter(|(row, _)| row.checked)
            .collect();
        let missing: Vec<&str> = picked
            .iter()
            .filter(|(row, ids)| row.series_id <= 0 || ids.is_empty())
            .map(|(row, _)| row.relative_path.as_str())
            .collect();
        let error = if picked.is_empty() {
            Some("Pick at least one file to import.".to_owned())
        } else if !missing.is_empty() {
            Some(format!(
                "Choose a series and episodes for: {}",
                missing.join(", ")
            ))
        } else {
            None
        };
        if let Some(error) = error {
            let (rows, error) = shown(Some(error));
            return render(&ui, &viewer, &query, rows, error, mode).await;
        }
        let files: Vec<Value> = picked
            .iter()
            .map(|(row, ids)| {
                json!({
                    "path": row.path,
                    "folderName": row.folder_name,
                    "seriesId": row.series_id,
                    "episodeIds": ids,
                    "quality": quality_of(row),
                    "languages": [{"id": row.language_id}],
                    "releaseGroup": row.release_group,
                    "indexerFlags": row.indexer_flags,
                    "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
                    // Denkeeper's own (D186): `0` is the main version.
                    "versionId": row.version_id,
                })
            })
            .collect();
        let body =
            json!({"name": command_names::MANUAL_IMPORT, "files": files, "importMode": mode});
        return match ui
            .api()
            .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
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
    // Recheck: rows with a series, judged again.
    let items: Vec<Value> = rows
        .iter()
        .zip(&ids)
        .filter(|(row, _)| row.series_id > 0)
        .map(|(row, ids)| {
            json!({
                "path": row.path,
                "relativePath": row.relative_path,
                "seriesId": row.series_id,
                "episodeIds": ids,
                "quality": quality_of(row),
                "languages": [{"id": row.language_id}],
                "releaseGroup": (!row.release_group.is_empty()).then_some(&row.release_group),
                "indexerFlags": row.indexer_flags,
                "downloadId": (!row.download_id.is_empty()).then_some(&row.download_id),
                // Denkeeper's own (D213): judged against the row's version.
                "versionId": row.version_id,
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
                "/api/v5/manualimport",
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
    // Rows without a series stay as posted, still unknown.
    let mut rechecked = rechecked.into_iter();
    let (posted, _) = shown(None);
    let mut out = Vec::with_capacity(rows.len());
    for ((index, row), mut kept) in rows.iter().enumerate().zip(posted) {
        if row.series_id > 0
            && let Some(item) = rechecked.next()
        {
            let mut fresh = row_of(index, &item);
            fresh.folder_name.clone_from(&row.folder_name);
            // Radarr's and Sonarr's reprocess answers carry no size.
            fresh.size.clone_from(&row.size);
            fresh.version_id = row.version_id;
            out.push(fresh);
        } else {
            kept.checked = false;
            kept.rejections = vec!["Unknown Series".to_owned()];
            out.push(kept);
        }
    }
    render(&ui, &viewer, &query, out, None, mode).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn episode_codes_are_read() {
        assert_eq!(
            parse_codes("1x02 S01E03, s2e1"),
            Ok(vec![(1, 2), (1, 3), (2, 1)])
        );
        assert_eq!(parse_codes("  "), Ok(Vec::new()));
        assert!(
            parse_codes("one").is_err(),
            "a code that isn't one is refused"
        );
    }

    #[test]
    fn rows_are_read_back_by_index() {
        let fields = vec![
            ("path_1".to_owned(), "/b.mkv".to_owned()),
            ("path_0".to_owned(), "/a.mkv".to_owned()),
            ("import_0".to_owned(), "on".to_owned()),
            ("series_0".to_owned(), "7".to_owned()),
            ("episodes_0".to_owned(), "1x01".to_owned()),
            ("version_0".to_owned(), "3".to_owned()),
            ("revisionVersion_0".to_owned(), "2".to_owned()),
            ("folder".to_owned(), "/downloads".to_owned()),
        ];
        let rows = posted_rows(&fields);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].path, "/a.mkv");
        assert!(rows[0].checked, "a row whose box was ticked is checked");
        assert_eq!(rows[0].series_id, 7);
        assert_eq!(
            (rows[0].version_id, rows[0].revision_version),
            (3, 2),
            "the version picked, apart from the quality's revision"
        );
        assert_eq!(rows[1].version_id, 0, "no version picked: the main one");
        assert_eq!(rows[1].path, "/b.mkv");
        assert!(!rows[1].checked, "a row whose box wasn't sent is unchecked");
    }
}
