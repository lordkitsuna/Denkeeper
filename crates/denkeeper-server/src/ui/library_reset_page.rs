//! System > Library Reset (D217): what a reset of the music library
//! removes and what stays, and the form that queues `ResetMusicLibrary`
//! once `RESET MUSIC` is typed. Music only for now.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use denkeeper_db::commands;
use denkeeper_db::commands::command_names;
use denkeeper_db::music;
use serde::Deserialize;

use crate::backup;
use crate::music_library_reset::{self, CONFIRMATION, DRY_RUN_REFUSED};
use crate::ui::page_frame;
use crate::ui::page_frame::PageFrame;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One line of what goes: a count and what it counts.
struct RemovedRow {
    count: i64,
    what: &'static str,
}

#[derive(Template)]
#[template(path = "system_library_reset.html")]
struct LibraryResetPage {
    frame: PageFrame,
    removed: Vec<RemovedRow>,
    /// Tracked downloads that lose their link to an artist or album.
    linked_downloads: i64,
    confirmation: &'static str,
    /// Whether the backup taken first holds the database.
    dumping: bool,
    backup_folder: String,
    /// A reset is queued or running.
    pending: bool,
    /// Library Import is adding albums: a reset is refused until it ends.
    adding: bool,
    dry_run: bool,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ResetForm {
    #[serde(default)]
    confirmation: Option<String>,
}

/// `GET /system/libraryreset`.
pub async fn page(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    render(&ui, &viewer, None, StatusCode::OK).await
}

/// `POST /system/libraryreset`: queues `ResetMusicLibrary` when the
/// confirmation was typed exactly (surrounding spaces aside), and shows
/// it on System > Tasks; otherwise the page again, saying why, and
/// nothing changes.
pub async fn reset(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Form(form): Form<ResetForm>,
) -> Response {
    let typed = form.confirmation.as_deref().map(str::trim);
    if typed != Some(CONFIRMATION) {
        let why = format!("Type {CONFIRMATION} to confirm the reset; nothing was reset.");
        return render(&ui, &viewer, Some(why), StatusCode::BAD_REQUEST).await;
    }
    if crate::dry_run::active() {
        let why = format!("{DRY_RUN_REFUSED}.");
        return render(&ui, &viewer, Some(why), StatusCode::CONFLICT).await;
    }
    match music::any_folder_albums_to_add(&ui.pool).await {
        Ok(false) => {}
        Ok(true) => {
            let why = format!("{}.", music::MusicResetError::LibraryImportAdding);
            return render(&ui, &viewer, Some(why), StatusCode::CONFLICT).await;
        }
        Err(error) => return page_frame::server_error(&error),
    }
    if let Err(error) = commands::push(&ui.pool, &music_library_reset::queued()).await {
        return page_frame::server_error(&error);
    }
    let name = command_names::RESET_MUSIC_LIBRARY;
    Redirect::to(&format!("{}/system/tasks?queued={name}", ui.url_base)).into_response()
}

async fn render(
    ui: &UiState,
    viewer: &Viewer,
    error: Option<String>,
    status: StatusCode,
) -> Response {
    let counts = match music::music_library_counts(&ui.pool).await {
        Ok(counts) => counts,
        Err(error) => return page_frame::server_error(&error),
    };
    let pending = match music::music_folder_job_active(
        &ui.pool,
        command_names::RESET_MUSIC_LIBRARY,
        &music_library_reset::command_body(),
    )
    .await
    {
        Ok(pending) => pending,
        Err(error) => return page_frame::server_error(&error),
    };
    let adding = match music::any_folder_albums_to_add(&ui.pool).await {
        Ok(adding) => adding,
        Err(error) => return page_frame::server_error(&error),
    };
    let settings = match backup::settings(&ui.pool).await {
        Ok(settings) => settings,
        Err(error) => return page_frame::server_error(&error),
    };
    let removed = vec![
        RemovedRow {
            count: counts.artists,
            what: "artists",
        },
        RemovedRow {
            count: counts.albums,
            what: "albums, with their releases and tracks",
        },
        RemovedRow {
            count: counts.track_files,
            what: "track file records",
        },
        RemovedRow {
            count: counts.extra_files,
            what: "lyric and other extra file records",
        },
        RemovedRow {
            count: counts.metadata_files,
            what: "metadata file records",
        },
        RemovedRow {
            count: counts.history,
            what: "music history entries",
        },
        RemovedRow {
            count: counts.blocklist,
            what: "music blocklist entries",
        },
        RemovedRow {
            count: counts.pending_releases,
            what: "held music releases",
        },
        RemovedRow {
            count: counts.folder_albums,
            what: "Music > Library Import albums",
        },
        RemovedRow {
            count: counts.leftovers,
            what: "Library Import leftovers listed on Activity > Cleanup",
        },
    ];
    let page = LibraryResetPage {
        frame: PageFrame::new(ui, viewer, "Library Reset", "/system/libraryreset"),
        removed,
        linked_downloads: counts.linked_downloads,
        confirmation: CONFIRMATION,
        dumping: backup::Sources::running().dump.is_some(),
        backup_folder: backup::root_folder(settings.backup_folder.as_deref())
            .display()
            .to_string(),
        pending,
        adding,
        dry_run: crate::dry_run::active(),
        error,
    };
    page_frame::render(&page, status)
}
