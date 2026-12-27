//! System > Backup (D60, D61): the backups, Backup Now, downloading,
//! deleting and restoring one, or restoring an uploaded file.

use askama::Template;
use axum::Extension;
use axum::body::Body;
use axum::extract::{Multipart, Path, State};
use axum::http::{Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt;
use tokio_stream::wrappers::ReceiverStream;

use crate::backup::{self, BackupKind};
use crate::backup_restore::{self, Staged};
use crate::client_info::ClientInfo;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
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
    let body = json!({"name": command_names::BACKUP});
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

#[derive(Template)]
#[template(path = "system_restore_confirm.html")]
struct RestoreConfirmPage {
    frame: PageFrame,
    name: String,
    action: String,
    back: String,
}

#[derive(Template)]
#[template(path = "system_restoring.html")]
struct RestoringPage {
    frame: PageFrame,
    error: Option<String>,
    database: bool,
    back: String,
    status: String,
}

/// `GET /system/backup/{id}/restore`: asks first.
pub async fn confirm_restore(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    let backups: Vec<BackupItem> = match ui.api().get("/api/v5/system/backup").await {
        Ok(backups) => backups,
        Err(error) => return page_frame::server_error(&error),
    };
    let Some(backup) = backups.into_iter().find(|backup| backup.id == id) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let page = RestoreConfirmPage {
        frame: PageFrame::new(&ui, &viewer, "Restore", "/system/backup"),
        name: backup.name,
        action: format!("{}/system/backup/{id}/restore", ui.url_base),
        back: format!("{}/system/backup", ui.url_base),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// The page after a restore: restarts when it worked.
async fn restored(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    outcome: Result<Staged, String>,
) -> Response {
    let (error, database) = match outcome {
        Ok(staged) => {
            if let Err(error) = ui
                .api()
                .send(Method::POST, "/api/v5/system/restart", None, Some(client))
                .await
            {
                return page_frame::server_error(&error);
            }
            (None, staged.database)
        }
        Err(error) => (Some(error), false),
    };
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = RestoringPage {
        frame: PageFrame::new(ui, viewer, "Restore", "/system/backup"),
        error,
        database,
        back: format!("{}/system/backup", ui.url_base),
        status: format!("{}/system/status", ui.url_base),
    };
    page_frame::render(&page, status)
}

/// `POST /system/backup/{id}/restore`.
pub async fn restore(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    // Dry run (D178): a restore can't be staged, as the API's.
    if crate::dry_run::active() {
        return restored(
            &ui,
            &viewer,
            &client,
            Err(crate::dry_run::NOT_DONE.to_owned()),
        )
        .await;
    }
    let settings = match backup::settings(&ui.pool).await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let root = backup::root_folder(settings.backup_folder.as_deref());
    let staging = ui.folders().restore_staging().to_path_buf();
    let outcome = tokio::task::spawn_blocking(move || {
        let backup = backup::list(&root)
            .into_iter()
            .find(|backup| backup.id() == id)
            .ok_or_else(|| "No such backup".to_owned())?;
        backup_restore::stage_running(&backup::file(&root, &backup), &staging)
            .map_err(|error| error.to_string())
    })
    .await
    .unwrap_or_else(|error| Err(format!("restore task failed: {error}")));
    restored(&ui, &viewer, &client, outcome).await
}

/// `POST /system/backup/upload`: restores an uploaded `.zip`.
pub async fn upload(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    mut form: Multipart,
) -> Response {
    let staging = ui.folders().restore_staging().to_path_buf();
    let outcome = match crate::api::backup_routes::receive_upload(&mut form, &staging).await {
        Ok(upload) => {
            let zip = upload.clone();
            let outcome = tokio::task::spawn_blocking(move || {
                backup_restore::stage_running(&zip, &staging).map_err(|error| error.to_string())
            })
            .await
            .unwrap_or_else(|error| Err(format!("restore task failed: {error}")));
            let _ = tokio::fs::remove_file(&upload).await;
            outcome
        }
        Err(error) => Err(error),
    };
    restored(&ui, &viewer, &client, outcome).await
}
