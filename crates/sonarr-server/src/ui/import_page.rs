//! `/settings/import`: importing a Sonarr database (D35). The form queues
//! an `ImportSonarr` command through the API (D30); the page then shows
//! that command's report, refreshed live while it runs.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "settings_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    path: String,
    error: Option<String>,
    report: Option<ImportReportView>,
}

/// One `ImportSonarr` command as the page shows it.
struct ImportReportView {
    dry_run: bool,
    /// `queued`, `started`, `completed`, `failed`...
    status: String,
    running: bool,
    /// The report (or why it failed), once there is one.
    text: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct ImportQuery {
    command: Option<i32>,
}

/// `GET /settings/import`, with `?command=` the import to show.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    let mut report = None;
    let mut path = String::new();
    if let Some(id) = query.command {
        match ui
            .api()
            .get::<Value>(&format!("/api/v5/command/{id}"))
            .await
        {
            Ok(command) if command["name"] == "ImportSonarr" => {
                path = command["body"]["path"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                let status = command["status"].as_str().unwrap_or_default().to_owned();
                report = Some(ImportReportView {
                    dry_run: command["body"]["dryRun"].as_bool().unwrap_or(false),
                    running: matches!(status.as_str(), "queued" | "started"),
                    status,
                    text: command["message"]
                        .as_str()
                        .or_else(|| command["exception"].as_str())
                        .map(str::to_owned),
                });
            }
            // Another command's id, or one trimmed away: just the form.
            Ok(_) | Err(_) => {}
        }
    }
    render(&ui, &viewer, path, None, report, StatusCode::OK)
}

fn render(
    ui: &UiState,
    viewer: &Viewer,
    path: String,
    error: Option<String>,
    report: Option<ImportReportView>,
    status: StatusCode,
) -> Response {
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Import from Sonarr", "/settings/import"),
        here: format!("{}/settings/import", ui.url_base),
        path,
        error,
        report,
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
pub struct ImportForm {
    path: String,
    /// `dryRun` or `import`: which button.
    action: String,
}

/// `POST /settings/import`: queues the import and shows it.
pub async fn start(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<ImportForm>,
) -> Response {
    let path = form.path.trim().to_owned();
    if !path.starts_with('/') {
        return render(
            &ui,
            &viewer,
            path,
            Some("Give the full path to sonarr.db on this server, starting with /.".to_owned()),
            None,
            StatusCode::BAD_REQUEST,
        );
    }
    let body = json!({
        "name": "ImportSonarr",
        "path": path,
        "dryRun": form.action != "import",
    });
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(command) => match command["id"].as_i64() {
            Some(id) => Redirect::to(&format!("{}/settings/import?command={id}", ui.url_base))
                .into_response(),
            None => page_frame::server_error(&"the command API answered without an id"),
        },
        Err(error) => render(
            &ui,
            &viewer,
            path,
            Some(error.summary()),
            None,
            StatusCode::BAD_REQUEST,
        ),
    }
}
