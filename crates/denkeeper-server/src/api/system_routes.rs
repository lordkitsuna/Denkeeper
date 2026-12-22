//! `/api/v5/system/status`, `/api/v5/system/task`, restart and shutdown
//! (upstream's `System/SystemController.cs`,
//! `System/Tasks/TaskController.cs`; D32, D59).

use std::sync::OnceLock;

use axum::Json;
use axum::extract::{Path, State};
use chrono::{DateTime, TimeDelta, Utc};
use denkeeper_api::{SystemResource, SystemRestartResource, SystemShutdownResource, TaskResource};
use denkeeper_db::commands::{ScheduledTask, scheduled_tasks};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;

static STARTED: OnceLock<DateTime<Utc>> = OnceLock::new();

/// Records the process start for `startTime`; `main` calls it first thing.
/// Without a call, the first status request's time is used.
pub fn mark_started() {
    STARTED.get_or_init(Utc::now);
}

/// When the process started (see [`mark_started`]).
pub fn started() -> DateTime<Utc> {
    *STARTED.get_or_init(Utc::now)
}

/// The API version level Denkeeper answers for (D32).
const COMPATIBLE_VERSION: &str = "5.0.0.0";

/// `ID` and `VERSION_ID` from `/etc/os-release`, as upstream's Linux
/// `OsInfo`; `linux` and empty when unreadable.
async fn os_name_and_version() -> (String, String) {
    let text = tokio::fs::read_to_string("/etc/os-release")
        .await
        .unwrap_or_default();
    let value = |key: &str| {
        text.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix('='))
            .map(|value| value.trim_matches('"').to_owned())
    };
    (
        value("ID").unwrap_or_else(|| std::env::consts::OS.to_owned()),
        value("VERSION_ID").unwrap_or_default(),
    )
}

pub async fn status(State(api): State<ApiState>) -> Result<Json<SystemResource>, ApiError> {
    let (os_name, os_version) = os_name_and_version().await;
    let authentication = denkeeper_db::auth::auth_settings(&api.pool).await?.method;
    let migrations = denkeeper_db::migration_count(&api.pool).await?;
    let database_version = denkeeper_db::server_version(&api.pool).await?;
    let startup_path = std::env::current_exe()
        .ok()
        .and_then(|path| path.parent().map(|dir| dir.display().to_string()))
        .unwrap_or_default();
    let app_data = std::env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_default();
    let is_docker = tokio::fs::try_exists("/.dockerenv").await.unwrap_or(false);
    Ok(Json(SystemResource {
        app_name: "Sonarr".to_owned(),
        instance_name: "Denkeeper".to_owned(),
        version: COMPATIBLE_VERSION.to_owned(),
        // No build script records the build time; the start stands in.
        build_time: *STARTED.get_or_init(Utc::now),
        is_debug: cfg!(debug_assertions),
        is_production: !cfg!(debug_assertions),
        is_admin: false,
        is_user_interactive: false,
        startup_path,
        app_data,
        os_name,
        os_version,
        is_net_core: false,
        is_linux: cfg!(target_os = "linux"),
        is_osx: cfg!(target_os = "macos"),
        is_windows: cfg!(target_os = "windows"),
        is_docker,
        mode: "console".to_owned(),
        branch: "main".to_owned(),
        authentication,
        migration_version: i32::try_from(migrations).unwrap_or(i32::MAX),
        url_base: api.url_base.to_string(),
        runtime_version: env!("CARGO_PKG_RUST_VERSION").to_owned(),
        runtime_name: "rust".to_owned(),
        start_time: *STARTED.get_or_init(Utc::now),
        package_version: env!("CARGO_PKG_VERSION").to_owned(),
        package_author: "Denkeeper".to_owned(),
        package_update_mechanism: "external".to_owned(),
        package_update_mechanism_message: String::new(),
        database_version,
        database_type: "postgreSQL".to_owned(),
    }))
}

/// `RefreshMonitoredDownloads` → `Refresh Monitored Downloads`, as
/// upstream's task names read.
fn display_name(command: &str) -> String {
    let mut name = String::with_capacity(command.len() + 4);
    for (index, character) in command.chars().enumerate() {
        if index > 0 && character.is_uppercase() {
            name.push(' ');
        }
        name.push(character);
    }
    name
}

/// .NET's `TimeSpan` "c" format: `[d.]hh:mm:ss[.fffffff]`.
pub(crate) fn time_span(duration: TimeDelta) -> String {
    let duration = duration.max(TimeDelta::zero());
    let ticks = duration.num_microseconds().unwrap_or(i64::MAX) * 10;
    let total_seconds = ticks / 10_000_000;
    let fraction = ticks % 10_000_000;
    let (days, hours) = (total_seconds / 86_400, (total_seconds / 3_600) % 24);
    let (minutes, seconds) = ((total_seconds / 60) % 60, total_seconds % 60);
    let mut text = if days > 0 {
        format!("{days}.{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    };
    if fraction > 0 {
        text.push_str(&format!(".{fraction:07}"));
    }
    text
}

fn task_resource(task: &ScheduledTask, now: DateTime<Utc>) -> TaskResource {
    let last = task.last_execution.max(task.last_start);
    let interval = TimeDelta::minutes(i64::from(task.interval_minutes));
    TaskResource {
        id: task.id,
        name: display_name(&task.name),
        task_name: task.name.clone(),
        interval: task.interval_minutes,
        last_execution: task.last_execution,
        last_start_time: task.last_start,
        next_execution: Some(last.map_or(now, |last| last + interval)),
        last_duration: match (task.last_start, task.last_execution) {
            (Some(start), Some(end)) if end >= start => time_span(end - start),
            _ => time_span(TimeDelta::zero()),
        },
    }
}

pub async fn tasks(State(api): State<ApiState>) -> Result<Json<Vec<TaskResource>>, ApiError> {
    let now = Utc::now();
    let tasks = scheduled_tasks(&api.pool).await?;
    Ok(Json(
        tasks.iter().map(|task| task_resource(task, now)).collect(),
    ))
}

pub async fn task(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<TaskResource>, ApiError> {
    let now = Utc::now();
    scheduled_tasks(&api.pool)
        .await?
        .iter()
        .find(|task| task.id == id)
        .map(|task| Json(task_resource(task, now)))
        .ok_or(ApiError::NotFound)
}

/// Radarr's `TaskResource` times aren't nullable: a task that hasn't run
/// shows .NET's `DateTime.MinValue` (D169).
fn radarr_task(task: TaskResource) -> serde_json::Value {
    let mut value = serde_json::to_value(task).unwrap_or_default();
    for key in ["lastExecution", "lastStartTime"] {
        if value[key].is_null() {
            value[key] = serde_json::json!("0001-01-01T00:00:00Z");
        }
    }
    value
}

/// Radarr's `GET /api/v3/system/task`: the one scheduler's tasks.
pub async fn tasks_v3(state: State<ApiState>) -> Result<Json<Vec<serde_json::Value>>, ApiError> {
    let Json(tasks) = tasks(state).await?;
    Ok(Json(tasks.into_iter().map(radarr_task).collect()))
}

/// Radarr's `GET /api/v3/system/task/{id}`.
pub async fn task_v3(
    state: State<ApiState>,
    id: Path<i32>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let Json(found) = task(state, id).await?;
    Ok(Json(radarr_task(found)))
}

/// Stops the server after answering (upstream's `Shutdown`).
pub async fn shutdown(State(api): State<ApiState>) -> Json<SystemShutdownResource> {
    api.lifecycle.shut_down();
    Json(SystemShutdownResource {
        shutting_down: true,
    })
}

/// Stops the server after answering, then starts it again in the same
/// process (D59).
pub async fn restart(State(api): State<ApiState>) -> Json<SystemRestartResource> {
    api.lifecycle.restart();
    Json(SystemRestartResource { restarting: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_as_dotnet_time_spans() {
        assert_eq!(time_span(TimeDelta::zero()), "00:00:00");
        assert_eq!(time_span(TimeDelta::milliseconds(1500)), "00:00:01.5000000");
        assert_eq!(time_span(TimeDelta::hours(26)), "1.02:00:00");
    }

    #[test]
    fn task_names_split_on_capitals() {
        assert_eq!(
            display_name("RefreshMonitoredDownloads"),
            "Refresh Monitored Downloads"
        );
    }
}
