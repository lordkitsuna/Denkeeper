//! System > Dry Run (D178): what dry run mode didn't do, newest first,
//! 50 a page, with Clear; and Settings > General's switch for it.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::Query;
use axum::extract::State;
use axum::http::Method;
use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::response::Redirect;
use axum::response::Response;
use chrono::Local;
use serde::Deserialize;

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::Pager;
use crate::ui::page_frame;
use crate::ui::page_frame::PageFrame;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// [`page_frame::PAGE_SIZE`] as the planned actions' query takes it.
const PAGE_SIZE: i64 = page_frame::PAGE_SIZE as i64;

/// One planned action as the table shows it.
pub struct PlannedRow {
    pub last: String,
    pub library: &'static str,
    pub action: String,
    pub subject: String,
    pub source: String,
    pub target: String,
    pub times: i32,
}

#[derive(Template)]
#[template(path = "system_dry_run.html")]
struct DryRunPage {
    frame: PageFrame,
    /// While on: the kernel's part. `None` while off.
    enforcement: Option<String>,
    /// Chosen for the next start, unlike now.
    pending: Option<&'static str>,
    rows: Vec<PlannedRow>,
    pager: Pager,
    notice: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct DryRunQuery {
    page: Option<i32>,
    cleared: Option<u64>,
}

fn library_label(library: Option<&str>) -> &'static str {
    match library {
        Some("series") => "Series",
        Some("movies") => "Movies",
        Some("music") => "Music",
        _ => "",
    }
}

/// What will change at the next start, when the setting and this
/// process disagree.
pub(crate) fn pending_change(chosen: bool) -> Option<&'static str> {
    match (chosen, crate::dry_run::active()) {
        (true, false) => Some("Dry run mode is chosen and starts with the next restart."),
        (false, true) => Some("Dry run mode is turned off and ends with the next restart."),
        _ => None,
    }
}

/// `GET /system/dryrun`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<DryRunQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let total = match denkeeper_db::planned_action::planned_action_count(&ui.pool).await {
        Ok(total) => total,
        Err(error) => return page_frame::server_error(&error),
    };
    let chosen = match denkeeper_db::host_settings::dry_run(&ui.pool).await {
        Ok(chosen) => chosen,
        Err(error) => return page_frame::server_error(&error),
    };
    let offset = i64::from(page - 1) * PAGE_SIZE;
    let planned =
        match denkeeper_db::planned_action::planned_actions(&ui.pool, PAGE_SIZE, offset).await {
            Ok(planned) => planned,
            Err(error) => return page_frame::server_error(&error),
        };
    let rows = planned
        .into_iter()
        .map(|row| PlannedRow {
            last: row
                .last_planned_at
                .with_timezone(&Local)
                .format("%b %-d %Y %H:%M:%S")
                .to_string(),
            library: library_label(row.library.as_deref()),
            action: row.action,
            subject: row.subject,
            source: row.source,
            target: row.target,
            times: row.times,
        })
        .collect();
    let here = format!("{}/system/dryrun", ui.url_base);
    page_frame::render(
        &DryRunPage {
            frame: PageFrame::new(&ui, &viewer, "Dry Run", "/system/dryrun"),
            enforcement: crate::dry_run::enforcement().map(crate::dry_run::Enforcement::describe),
            pending: pending_change(chosen),
            rows,
            pager: Pager::new(
                page,
                i32::try_from(total).unwrap_or(i32::MAX),
                format!("{here}?page="),
            ),
            notice: query
                .cleared
                .map(|count| format!("{count} planned action(s) cleared.")),
        },
        StatusCode::OK,
    )
}

/// `POST /system/dryrun/clear`: forgets every planned action.
pub async fn clear(State(ui): State<UiState>) -> Response {
    match denkeeper_db::planned_action::clear_planned_actions(&ui.pool).await {
        Ok(count) => {
            tracing::info!(count, "dry run's planned actions cleared");
            Redirect::to(&format!("{}/system/dryrun?cleared={count}", ui.url_base)).into_response()
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[derive(Debug, Deserialize)]
pub struct DryRunForm {
    /// The checkbox: present when ticked.
    #[serde(rename = "dryRun", default)]
    dry_run: Option<String>,
}

#[derive(Template)]
#[template(path = "settings_dry_run_restarting.html")]
struct RestartingPage {
    frame: PageFrame,
    on: bool,
    status: String,
}

/// `POST /settings/general/dryrun`: chooses dry run mode on or off and
/// restarts, which is when it takes effect (D178). Nothing restarts when
/// nothing would change.
pub async fn save(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<DryRunForm>,
) -> Response {
    let on = form.dry_run.is_some();
    let chosen = match denkeeper_db::host_settings::dry_run(&ui.pool).await {
        Ok(chosen) => chosen,
        Err(error) => return page_frame::server_error(&error),
    };
    if on == chosen && on == crate::dry_run::active() {
        return Redirect::to(&format!("{}/settings/general", ui.url_base)).into_response();
    }
    if let Err(error) = denkeeper_db::host_settings::set_dry_run(&ui.pool, on).await {
        return page_frame::server_error(&error);
    }
    tracing::info!(on, "dry run mode chosen; restarting");
    if let Err(error) = ui
        .api()
        .send(Method::POST, "/api/v5/system/restart", None, Some(&client))
        .await
    {
        return page_frame::server_error(&error);
    }
    page_frame::render(
        &RestartingPage {
            frame: PageFrame::new(&ui, &viewer, "General", "/settings/general"),
            on,
            status: format!("{}/system/dryrun", ui.url_base),
        },
        StatusCode::OK,
    )
}
