//! `/music/{mbid}/rename` and `/music/{mbid}/retag`: Lidarr's Preview
//! Rename and Preview Retag on the artist's page (D177): what renaming
//! or retagging its track files would change (`/api/v1/rename`,
//! `/api/v1/retag`), and doing it for the checked files (`RenameFiles`,
//! `RetagFiles`).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::form::posted;
use crate::ui::music_pages::artist_by_mbid;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which preview a page shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Preview {
    Rename,
    Retag,
}

impl Preview {
    fn segment(self) -> &'static str {
        match self {
            Self::Rename => "rename",
            Self::Retag => "retag",
        }
    }

    fn command(self) -> &'static str {
        match self {
            Self::Rename => command_names::RENAME_FILES,
            Self::Retag => command_names::RETAG_FILES,
        }
    }
}

/// A tag a retag changes.
struct Change {
    field: String,
    old: String,
    new: String,
}

struct PreviewRow {
    file_id: i64,
    /// The file's path (the existing one for a rename).
    path: String,
    /// The rename's new path.
    new_path: String,
    changes: Vec<Change>,
}

#[derive(Template)]
#[template(path = "music_organize.html")]
struct OrganizePage {
    frame: PageFrame,
    back: String,
    action: String,
    retag: bool,
    /// Rename: the naming setting; retag: "write audio tags" isn't "no".
    enabled: bool,
    settings: String,
    rows: Vec<PreviewRow>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

async fn show(ui: &UiState, viewer: &Viewer, mbid: &str, preview: Preview) -> Response {
    let api = ui.api();
    let here = format!("/music/{mbid}/{}", preview.segment());
    let artist = match artist_by_mbid(ui, mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return other_pages::not_found_page(ui, viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let path = format!("/api/v1/{}?artistId={}", preview.segment(), artist.id);
    let previews: Vec<Value> = match api.get(&path).await {
        Ok(previews) => previews,
        Err(error) => return page_frame::server_error(&error),
    };
    let (setting_path, settings) = match preview {
        Preview::Rename => ("/api/v1/config/naming", "/settings/music/naming"),
        Preview::Retag => ("/api/v1/config/metadataprovider", "/settings/metadata"),
    };
    let setting: Value = match api.get(setting_path).await {
        Ok(setting) => setting,
        Err(error) => return page_frame::server_error(&error),
    };
    let enabled = match preview {
        Preview::Rename => setting["renameTracks"] == true,
        Preview::Retag => setting["writeAudioTags"]
            .as_str()
            .is_some_and(|write| write != "no"),
    };
    let rows = previews
        .iter()
        .map(|row| PreviewRow {
            file_id: row["trackFileId"].as_i64().unwrap_or_default(),
            path: match preview {
                Preview::Rename => text(&row["existingPath"]),
                Preview::Retag => text(&row["path"]),
            },
            new_path: text(&row["newPath"]),
            changes: row["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|change| Change {
                    field: text(&change["field"]),
                    old: text(&change["oldValue"]),
                    new: text(&change["newValue"]),
                })
                .collect(),
        })
        .collect();
    let title = match preview {
        Preview::Rename => format!("Rename {}", artist.artist_name),
        Preview::Retag => format!("Retag {}", artist.artist_name),
    };
    let page = OrganizePage {
        frame: PageFrame::new(ui, viewer, &title, &here),
        back: format!("{}/music/{mbid}", ui.url_base),
        action: format!("{}{here}", ui.url_base),
        retag: preview == Preview::Retag,
        enabled,
        settings: format!("{}{settings}", ui.url_base),
        rows,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `GET /music/{mbid}/rename`: Lidarr's Preview Rename.
pub async fn show_rename(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
) -> Response {
    show(&ui, &viewer, &mbid, Preview::Rename).await
}

/// `GET /music/{mbid}/retag`: Lidarr's Preview Retag.
pub async fn show_retag(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(mbid): Path<String>,
) -> Response {
    show(&ui, &viewer, &mbid, Preview::Retag).await
}

async fn run(
    ui: &UiState,
    client: &ClientInfo,
    mbid: &str,
    body: &Bytes,
    preview: Preview,
) -> Response {
    let artist = match artist_by_mbid(ui, mbid).await {
        Ok(Some((artist, _))) => artist,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let files: Vec<i64> = posted(body)
        .into_iter()
        .filter(|(key, _)| key == "files")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    let command = json!({"name": preview.command(), "artistId": artist.id, "files": files});
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v1/command",
            Some(&command),
            Some(client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/music/{mbid}?notice={}",
            ui.url_base,
            preview.command()
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /music/{mbid}/rename`: the checked files' `RenameFiles`.
pub async fn rename(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    body: Bytes,
) -> Response {
    run(&ui, &client, &mbid, &body, Preview::Rename).await
}

/// `POST /music/{mbid}/retag`: the checked files' `RetagFiles`.
pub async fn retag(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(mbid): Path<String>,
    body: Bytes,
) -> Response {
    run(&ui, &client, &mbid, &body, Preview::Retag).await
}
