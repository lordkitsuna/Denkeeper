//! System > Backup (D60): the backups, Backup Now, downloading and
//! deleting one.

use askama::Template;
use axum::Extension;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_stream::wrappers::ReceiverStream;

use crate::backup::{self, BackupKind};
use crate::client_info::ClientInfo;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_index_page::format_bytes;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct BackupItem {
    id: i32,
    name: String,
    path: String,
    #[serde(rename = "type")]
    kind: String,
    size: i64,
    time: DateTime<Utc>,
}

struct BackupRow {
    id: i32,
    name: String,
    kind: String,
    size: String,
    time: String,
    download: String,
}

#[derive(Template)]
#[template(path = "system_backup.html")]
struct BackupPage {
    frame: PageFrame,
    here: String,
    rows: Vec<BackupRow>,
}

/// `GET /system/backup`.
pub async fn page(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    let backups: Vec<BackupItem> = match ui.api().get("/api/v5/system/backup").await {
        Ok(backups) => backups,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = BackupPage {
        frame: PageFrame::new(&ui, &viewer, "Backup", "/system/backup"),
        here: format!("{}/system/backup", ui.url_base),
        rows: backups
            .into_iter()
            .map(|backup| BackupRow {
                id: backup.id,
                download: format!("{}{}", ui.url_base, backup.path),
                name: backup.name,
                kind: backup.kind,
                size: format_bytes(backup.size),
                time: backup
                    .time
                    .with_timezone(&Local)
                    .format("%Y-%m-%d %H:%M")
                    .to_string(),
            })
            .collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /system/backup/run`: queues a manual `Backup`.
pub async fn run(State(ui): State<UiState>, Extension(client): Extension<ClientInfo>) -> Response {
    let body = json!({"name": "Backup"});
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/system/tasks?queued=Backup", ui.url_base)).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /system/backup/{id}/delete`.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v5/system/backup/{id}"),
            None,
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/system/backup", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `GET /backup/{type}/{name}`: the file, as upstream serves it; only a
/// listed backup, so nothing else in the folder can be fetched.
pub async fn download(
    State(ui): State<UiState>,
    Path((kind, name)): Path<(String, String)>,
) -> Response {
    let Some(kind) = BackupKind::parse(&kind) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let settings = match backup::settings(&ui.pool).await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let root = backup::root_folder(settings.backup_folder.as_deref());
    let listed = tokio::task::spawn_blocking(move || {
        backup::list(&root)
            .into_iter()
            .find(|backup| backup.kind == kind && backup.name == name)
            .map(|backup| (backup::file(&root, &backup), backup))
    })
    .await
    .ok()
    .flatten();
    let Some((path, backup)) = listed else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(mut file) = tokio::fs::File::open(&path).await else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let (sender, receiver) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(4);
    tokio::spawn(async move {
        loop {
            let mut chunk = vec![0; 64 * 1024];
            match file.read(&mut chunk).await {
                Ok(0) => break,
                Ok(read) => {
                    chunk.truncate(read);
                    if sender.send(Ok(chunk)).await.is_err() {
                        break;
                    }
                }
                Err(error) => {
                    let _ = sender.send(Err(error)).await;
                    break;
                }
            }
        }
    });
    (
        [
            (header::CONTENT_TYPE, "application/zip".to_owned()),
            (header::CONTENT_LENGTH, backup.size.to_string()),
            (
                header::CONTENT_DISPOSITION,
                format!("attachment; filename=\"{}\"", backup.name),
            ),
        ],
        Body::from_stream(ReceiverStream::new(receiver)),
    )
        .into_response()
}
