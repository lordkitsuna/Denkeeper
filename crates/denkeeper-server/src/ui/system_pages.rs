//! `/system/status`, `/system/tasks` and `/calendar` (step 8f). Upstream:
//! `frontend/src/System/{Status,Tasks}`, `frontend/src/Calendar` (shown here
//! as a week agenda).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

fn text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

fn local_time(value: &Value) -> String {
    value
        .as_str()
        .and_then(|text| text.parse::<DateTime<Utc>>().ok())
        .map(|when| {
            when.with_timezone(&Local)
                .format("%b %-d %Y %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

// ---- Status ----

#[derive(Template)]
#[template(path = "system_status.html")]
struct StatusPage {
    frame: PageFrame,
    health: Vec<HealthRow>,
    /// Dismissed and snoozed issues (D190).
    dismissed: Vec<DismissedRow>,
    action: String,
    about: Vec<(&'static str, String)>,
    disks: Vec<(String, String, String)>,
}

/// A failing health check as the Status page shows it.
struct HealthRow {
    /// `danger` or `warning`.
    kind: &'static str,
    /// `series`, `movies` or `music`, and its label.
    library: &'static str,
    library_label: &'static str,
    source: String,
    message: String,
    wiki: String,
    /// Where the issue is settled in Denkeeper, when it is (the queue for
    /// downloads waiting for removal); else the wiki link shows.
    settle: Option<String>,
}

struct DismissedRow {
    id: i32,
    library_label: &'static str,
    message: String,
    /// "Dismissed" or "Snoozed until …".
    state: String,
}

/// Each library's health resource route, its key and label.
const HEALTH_ROUTES: [(&str, &str, &str); 3] = [
    ("/api/v5/health", "series", "Series"),
    ("/api/v3/health", "movies", "Movies"),
    ("/api/v1/health", "music", "Music"),
];

fn library_label(key: &str) -> &'static str {
    HEALTH_ROUTES
        .iter()
        .find(|(_, library, _)| *library == key)
        .map_or("", |(_, _, label)| label)
}

pub async fn status(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    let status: Value = match ui.api().get("/api/v5/system/status").await {
        Ok(status) => status,
        Err(error) => return page_frame::server_error(&error),
    };
    let folders: Vec<Value> = match ui.api().get("/api/v5/rootfolder").await {
        Ok(folders) => folders,
        Err(error) => return page_frame::server_error(&error),
    };
    // Every library's report, without what was dismissed (D190).
    let mut health = Vec::new();
    for (route, library, label) in HEALTH_ROUTES {
        let checks: Vec<Value> = match ui.api().get(route).await {
            Ok(checks) => checks,
            Err(error) => return page_frame::server_error(&error),
        };
        health.extend(checks.iter().map(|check| {
            HealthRow {
                kind: if check["type"] == "error" {
                    "danger"
                } else {
                    "warning"
                },
                library,
                library_label: label,
                settle: (check["source"]
                    == crate::health::health_checks::WAITING_FOR_REMOVAL_SOURCE)
                    .then(|| format!("{}/activity/queue#waiting", ui.url_base)),
                source: text(&check["source"]),
                message: text(&check["message"]),
                wiki: text(&check["wikiUrl"]),
            }
        }));
    }
    let dismissed = match denkeeper_db::health_dismissals::health_dismissals(&ui.pool).await {
        Ok(dismissed) => dismissed
            .into_iter()
            .map(|dismissal| DismissedRow {
                id: dismissal.id,
                library_label: library_label(&dismissal.library),
                message: dismissal.message,
                state: dismissal.until.map_or_else(
                    || "Dismissed".to_owned(),
                    |until| {
                        format!(
                            "Snoozed until {}",
                            until.with_timezone(&Local).format("%b %-d %Y %H:%M")
                        )
                    },
                ),
            })
            .collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let about = vec![
        (
            "Version",
            format!("Denkeeper {} (API v5)", text(&status["packageVersion"])),
        ),
        (
            "Runtime",
            format!("Rust {}", text(&status["runtimeVersion"])),
        ),
        (
            "Database",
            format!(
                "PostgreSQL {} (migration {})",
                text(&status["databaseVersion"]),
                text(&status["migrationVersion"])
            ),
        ),
        (
            "OS",
            format!("{} {}", text(&status["osName"]), text(&status["osVersion"]))
                .trim()
                .to_owned(),
        ),
        (
            "Docker",
            if status["isDocker"] == true {
                "Yes"
            } else {
                "No"
            }
            .to_owned(),
        ),
        (
            "Media Info",
            // Optional (D241): ffprobe on PATH reads files' video and audio.
            crate::media_info::probe::program().map_or_else(
                || "Not read: ffprobe is not installed".to_owned(),
                |program| format!("Read with {}", program.display()),
            ),
        ),
        ("Authentication", text(&status["authentication"])),
        ("URL Base", text(&status["urlBase"])),
        ("Started", local_time(&status["startTime"])),
        ("Startup Directory", text(&status["startupPath"])),
    ];
    let disks = folders
        .iter()
        .map(|folder| {
            let free = folder["freeSpace"].as_i64();
            let total = folder["totalSpace"].as_i64();
            (
                text(&folder["path"]),
                free.map(format_bytes).unwrap_or_default(),
                total.map(format_bytes).unwrap_or_default(),
            )
        })
        .collect();
    let page = StatusPage {
        frame: PageFrame::new(&ui, &viewer, "Status", "/system/status"),
        health,
        dismissed,
        action: format!("{}/system/health", ui.url_base),
        about,
        disks,
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Debug, Deserialize)]
pub struct DismissForm {
    library: String,
    source: String,
    message: String,
    /// `forever`, `day` or `week`.
    #[serde(rename = "for")]
    span: String,
}

/// `POST /system/health/dismiss`: hides an issue for good (`forever`)
/// or for a day or a week (D190).
pub async fn dismiss_health(State(ui): State<UiState>, Form(form): Form<DismissForm>) -> Response {
    if library_label(&form.library).is_empty() || form.source.trim().is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let until = match form.span.as_str() {
        "forever" => None,
        "day" => Some(Utc::now() + chrono::Duration::days(1)),
        "week" => Some(Utc::now() + chrono::Duration::weeks(1)),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    // Kept without what changes while the issue lasts (D192).
    let message = crate::health::health_checks::dismissal_message(&form.source, &form.message);
    match denkeeper_db::health_dismissals::dismiss_health_issue(
        &ui.pool,
        &form.library,
        &form.source,
        &message,
        until,
    )
    .await
    {
        Ok(()) => Redirect::to(&format!("{}/system/status", ui.url_base)).into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /system/health/{id}/restore`: shows a dismissed issue again.
pub async fn restore_health(
    State(ui): State<UiState>,
    axum::extract::Path(id): axum::extract::Path<i32>,
) -> Response {
    match denkeeper_db::health_dismissals::restore_health_issue(&ui.pool, id).await {
        Ok(true) => Redirect::to(&format!("{}/system/status", ui.url_base)).into_response(),
        Ok(false) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

// ---- Tasks ----

#[derive(Template)]
#[template(path = "system_tasks.html")]
struct TasksPage {
    frame: PageFrame,
    action: String,
    /// The pause, resume and cancel forms' base (`/system/tasks`).
    here: String,
    /// The queue paused (D191).
    paused: bool,
    /// Commands waiting to start.
    queued: usize,
    notice: Option<String>,
    tasks: Vec<TaskRow>,
    commands: Vec<CommandRow>,
}

struct TaskRow {
    name: String,
    task_name: String,
    interval: String,
    last_execution: String,
    last_duration: String,
    next_execution: String,
}

struct CommandRow {
    name: String,
    status: String,
    trigger: String,
    queued: String,
    duration: String,
    message: String,
}

/// `15` → `15 minutes`, `1440` → `1 day`.
fn interval_label(minutes: i64) -> String {
    let (value, unit) = if minutes % 1440 == 0 {
        (minutes / 1440, "day")
    } else if minutes % 60 == 0 {
        (minutes / 60, "hour")
    } else {
        (minutes, "minute")
    };
    if value == 1 {
        format!("1 {unit}")
    } else {
        format!("{value} {unit}s")
    }
}

#[derive(Debug, Deserialize)]
pub struct TasksQuery {
    queued: Option<String>,
    /// After the panic buttons (D191): `paused`, `resumed` or `cancelled`.
    done: Option<String>,
    count: Option<u64>,
}

pub async fn tasks(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<TasksQuery>,
) -> Response {
    let tasks: Vec<Value> = match ui.api().get("/api/v5/system/task").await {
        Ok(tasks) => tasks,
        Err(error) => return page_frame::server_error(&error),
    };
    let commands: Vec<Value> = match ui.api().get("/api/v5/command").await {
        Ok(commands) => commands,
        Err(error) => return page_frame::server_error(&error),
    };
    let paused = match denkeeper_db::commands::paused(&ui.pool).await {
        Ok(paused) => paused,
        Err(error) => return page_frame::server_error(&error),
    };
    let task_names: Vec<String> = tasks.iter().map(|task| text(&task["taskName"])).collect();
    let notice = match query.done.as_deref() {
        Some("paused") => Some("Tasks paused.".to_owned()),
        Some("resumed") => Some("Tasks resumed.".to_owned()),
        Some("cancelled") => Some(format!(
            "{} queued command(s) cancelled.",
            query.count.unwrap_or_default()
        )),
        _ => query
            .queued
            .filter(|name| task_names.contains(name))
            .map(|name| format!("{name} queued.")),
    };
    let page = TasksPage {
        frame: PageFrame::new(&ui, &viewer, "Tasks", "/system/tasks"),
        action: format!("{}/system/tasks/run", ui.url_base),
        here: format!("{}/system/tasks", ui.url_base),
        paused,
        queued: commands
            .iter()
            .filter(|command| command["status"] == "queued")
            .count(),
        notice,
        tasks: tasks
            .iter()
            .map(|task| TaskRow {
                name: text(&task["name"]),
                task_name: text(&task["taskName"]),
                interval: interval_label(task["interval"].as_i64().unwrap_or_default()),
                last_execution: local_time(&task["lastExecution"]),
                last_duration: text(&task["lastDuration"]),
                next_execution: local_time(&task["nextExecution"]),
            })
            .collect(),
        commands: commands
            .iter()
            .take(50)
            .map(|command| CommandRow {
                name: text(&command["commandName"]),
                status: text(&command["status"]),
                trigger: text(&command["trigger"]),
                queued: local_time(&command["queued"]),
                duration: text(&command["duration"]),
                message: text(&command["message"]),
            })
            .collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Debug, Deserialize)]
pub struct RunForm {
    #[serde(rename = "taskName")]
    task_name: String,
}

/// `POST /system/tasks/run`: queues a scheduled task's command now, as
/// upstream's "execute" button; only names of scheduled tasks are taken.
pub async fn run(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<RunForm>,
) -> Response {
    let tasks: Vec<Value> = match ui.api().get("/api/v5/system/task").await {
        Ok(tasks) => tasks,
        Err(error) => return page_frame::server_error(&error),
    };
    if !tasks
        .iter()
        .any(|task| task["taskName"].as_str() == Some(form.task_name.as_str()))
    {
        return (StatusCode::BAD_REQUEST, "Not a scheduled task").into_response();
    }
    let body = json!({"name": form.task_name});
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/system/tasks?queued={}",
            ui.url_base, form.task_name
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /system/tasks/pause` (D191; Sonarr #1194's panic button): no
/// command starts until resumed; running ones finish.
pub async fn pause_tasks(State(ui): State<UiState>) -> Response {
    set_paused(&ui, true).await
}

/// `POST /system/tasks/resume`.
pub async fn resume_tasks(State(ui): State<UiState>) -> Response {
    set_paused(&ui, false).await
}

async fn set_paused(ui: &UiState, paused: bool) -> Response {
    if let Err(error) = denkeeper_db::commands::set_paused(&ui.pool, paused).await {
        return page_frame::server_error(&error);
    }
    tracing::warn!(
        paused,
        "command queue paused or resumed from System > Tasks"
    );
    let done = if paused { "paused" } else { "resumed" };
    Redirect::to(&format!("{}/system/tasks?done={done}", ui.url_base)).into_response()
}

/// `POST /system/tasks/cancel`: cancels every queued command (D191);
/// started ones run on, as upstream's cancel leaves them.
pub async fn cancel_queued(State(ui): State<UiState>) -> Response {
    match denkeeper_db::commands::cancel_queued(&ui.pool).await {
        Ok(count) => {
            tracing::info!(count, "queued commands cancelled from System > Tasks");
            Redirect::to(&format!(
                "{}/system/tasks?done=cancelled&count={count}",
                ui.url_base
            ))
            .into_response()
        }
        Err(error) => page_frame::server_error(&error),
    }
}

// ---- Log files ----

#[derive(Template)]
#[template(path = "system_log_files.html")]
struct LogFilesPage {
    frame: PageFrame,
    here: String,
    download: String,
    rows: Vec<(String, String)>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogFileItem {
    filename: String,
    last_write_time: String,
}

/// `GET /system/logs/files`: the log files, archived days included under
/// their own names (D33).
pub async fn log_files(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    let files: Vec<LogFileItem> = match ui.api().get("/api/v5/log/file").await {
        Ok(files) => files,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = LogFilesPage {
        frame: PageFrame::new(&ui, &viewer, "Log Files", "/system/logs/files"),
        here: format!("{}/system/logs/files", ui.url_base),
        download: format!("{}/logfile", ui.url_base),
        rows: files
            .into_iter()
            .map(|file| {
                (
                    file.filename,
                    local_time(&Value::String(file.last_write_time)),
                )
            })
            .collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

#[derive(Template)]
#[template(path = "system_log_file.html")]
struct LogFilePage {
    frame: PageFrame,
    back: String,
    download: String,
    name: String,
    text: String,
}

async fn log_text(ui: &UiState, name: &str) -> Result<Option<Vec<u8>>, String> {
    let Some(files) = ui.log_files.as_ref() else {
        return Ok(None);
    };
    files.read(name).await.map_err(|error| error.to_string())
}

/// `GET /system/logs/files/{name}`: one file, an archived day decompressed
/// on request.
pub async fn log_file(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    match log_text(&ui, &name).await {
        Ok(Some(bytes)) => {
            let page = LogFilePage {
                frame: PageFrame::new(&ui, &viewer, &name, "/system/logs/files"),
                back: format!("{}/system/logs/files", ui.url_base),
                download: format!("{}/logfile/{name}", ui.url_base),
                text: String::from_utf8_lossy(&bytes).into_owned(),
                name,
            };
            page_frame::render(&page, StatusCode::OK)
        }
        Ok(None) => crate::ui::other_pages::not_found_page(&ui, &viewer, "/system/logs/files"),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `GET /logfile/{name}`: upstream's `downloadUrl`, the file as a download.
pub async fn download_log_file(
    State(ui): State<UiState>,
    axum::extract::Path(name): axum::extract::Path<String>,
) -> Response {
    match log_text(&ui, &name).await {
        Ok(Some(bytes)) => (
            [
                (
                    axum::http::header::CONTENT_TYPE,
                    "text/plain; charset=utf-8".to_owned(),
                ),
                (
                    axum::http::header::CONTENT_DISPOSITION,
                    format!("attachment; filename=\"{name}\""),
                ),
            ],
            bytes,
        )
            .into_response(),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn intervals_read_well() {
        assert_eq!(interval_label(15), "15 minutes");
        assert_eq!(interval_label(60), "1 hour");
        assert_eq!(interval_label(2880), "2 days");
    }
}
