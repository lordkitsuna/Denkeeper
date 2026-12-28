//! The System pages (`/system`).

use axum::Router;
use axum::routing;

use crate::ui::backup_page;
use crate::ui::dry_run_page;
use crate::ui::events_page;
use crate::ui::library_reset_page;
use crate::ui::recycle_bin_page;
use crate::ui::sidebar_activity;
use crate::ui::system_pages;
use crate::ui::ui_state::UiState;

/// This area's routes, with no layer or fallback: `app::router` adds them
/// once every area is merged.
pub(super) fn routes() -> Router<UiState> {
    Router::new()
        .merge(status())
        .merge(tasks())
        .merge(backups())
        .merge(library_reset())
        .merge(recycle_bin())
        .merge(events())
        .merge(dry_run())
        .merge(logs())
}

/// Status and its health checks.
fn status() -> Router<UiState> {
    Router::new()
        .route("/system/status", routing::get(system_pages::status))
        .route(
            "/system/health/dismiss",
            routing::post(system_pages::dismiss_health),
        )
        .route(
            "/system/health/{id}/restore",
            routing::post(system_pages::restore_health),
        )
}

/// Tasks: run, paused, resumed, cancelled; and the sidebar's running
/// commands (D219).
fn tasks() -> Router<UiState> {
    Router::new()
        .route("/system/tasks", routing::get(system_pages::tasks))
        .route("/system/activity", routing::get(sidebar_activity::fragment))
        .route("/system/tasks/run", routing::post(system_pages::run))
        .route(
            "/system/tasks/pause",
            routing::post(system_pages::pause_tasks),
        )
        .route(
            "/system/tasks/resume",
            routing::post(system_pages::resume_tasks),
        )
        .route(
            "/system/tasks/cancel",
            routing::post(system_pages::cancel_queued),
        )
}

/// Backups: made, deleted, restored, uploaded and downloaded.
fn backups() -> Router<UiState> {
    Router::new()
        .route("/system/backup", routing::get(backup_page::page))
        .route("/system/backup/run", routing::post(backup_page::run))
        .route(
            "/system/backup/{id}/delete",
            routing::post(backup_page::delete),
        )
        .route(
            "/system/backup/{id}/restore",
            routing::get(backup_page::confirm_restore).post(backup_page::restore),
        )
        .route(
            "/system/backup/upload",
            routing::post(backup_page::upload)
                .layer(axum::extract::DefaultBodyLimit::max(5_000_000_000)),
        )
        .route("/backup/{kind}/{name}", routing::get(backup_page::download))
}

/// The music library's reset (D217).
fn library_reset() -> Router<UiState> {
    Router::new().route(
        "/system/libraryreset",
        routing::get(library_reset_page::page).post(library_reset_page::reset),
    )
}

/// The recycle bin.
fn recycle_bin() -> Router<UiState> {
    Router::new()
        .route("/system/recyclebin", routing::get(recycle_bin_page::page))
        .route(
            "/system/recyclebin/restore",
            routing::post(recycle_bin_page::restore),
        )
        .route(
            "/system/recyclebin/delete",
            routing::post(recycle_bin_page::delete),
        )
        .route(
            "/system/recyclebin/empty",
            routing::post(recycle_bin_page::empty),
        )
}

/// The event log.
fn events() -> Router<UiState> {
    Router::new()
        .route("/system/events", routing::get(events_page::page))
        .route("/system/events/clear", routing::post(events_page::clear))
}

/// What dry run mode planned (D178).
fn dry_run() -> Router<UiState> {
    Router::new()
        .route("/system/dryrun", routing::get(dry_run_page::page))
        .route("/system/dryrun/clear", routing::post(dry_run_page::clear))
}

/// The log files, read and downloaded.
fn logs() -> Router<UiState> {
    Router::new()
        .route("/system/logs/files", routing::get(system_pages::log_files))
        .route(
            "/system/logs/files/{name}",
            routing::get(system_pages::log_file),
        )
        .route(
            "/logfile/{name}",
            routing::get(system_pages::download_log_file),
        )
}
