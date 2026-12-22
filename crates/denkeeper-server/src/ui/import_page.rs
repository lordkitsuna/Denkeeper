//! `/settings/import`: importing a Sonarr database (D35),
//! `/settings/movies/import` a Radarr one (D176) and
//! `/settings/music/import` a Lidarr one (D177). The form queues an
//! `ImportSonarr`, `ImportRadarr` or `ImportLidarr` command through the
//! API (D30); the page then shows that command's report, refreshed live
//! while it runs.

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
    source: &'static Source,
    here: String,
    path: String,
    error: Option<String>,
    report: Option<ImportReportView>,
}

/// What the page imports from.
struct Source {
    /// `Sonarr`, `Radarr` or `Lidarr`.
    app: &'static str,
    command: &'static str,
    /// The page's path below the URL base.
    path: &'static str,
    /// The sidebar entry it sits under.
    section: &'static str,
    file: &'static str,
    placeholder: &'static str,
    brings: &'static str,
    /// What is added from a metadata source.
    adds: &'static str,
    /// What adding them needs.
    needs: &'static str,
}

const SONARR: Source = Source {
    app: "Sonarr",
    command: "ImportSonarr",
    path: "/settings/import",
    section: "/settings/import",
    file: "sonarr.db",
    placeholder: "/var/lib/sonarr/sonarr.db",
    brings: "your series (with their monitoring and files), quality profiles, custom formats, tags, root folders, indexers and download clients",
    adds: "series",
    needs: "a TMDB key",
};

const RADARR: Source = Source {
    app: "Radarr",
    command: "ImportRadarr",
    path: "/settings/movies/import",
    section: "/settings/movies",
    file: "radarr.db",
    placeholder: "/var/lib/radarr/radarr.db",
    brings: "your movies (with their files and dates), collections, quality profiles, custom formats, naming, tags, root folders, indexers, download clients, connections, import lists, metadata and auto tagging into the movies' library",
    adds: "movies and collections",
    needs: "a TMDB key",
};

const LIDARR: Source = Source {
    app: "Lidarr",
    command: "ImportLidarr",
    path: "/settings/music/import",
    section: "/settings/music",
    file: "lidarr.db",
    placeholder: "/var/lib/lidarr/lidarr.db",
    brings: "your artists (with their albums' monitoring and track files), quality and metadata profiles, custom formats, naming, tags, root folders, indexers, download clients, connections, import lists, metadata and auto tagging into the music library",
    adds: "artists",
    needs: "MusicBrainz reachable from here",
};

/// One import command as the page shows it.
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
    show(&ui, &viewer, query, &SONARR).await
}

/// `GET /settings/movies/import`: the same for Radarr.
pub async fn radarr_page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    show(&ui, &viewer, query, &RADARR).await
}

/// `GET /settings/music/import`: the same for Lidarr.
pub async fn lidarr_page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    show(&ui, &viewer, query, &LIDARR).await
}

async fn show(
    ui: &UiState,
    viewer: &Viewer,
    query: ImportQuery,
    source: &'static Source,
) -> Response {
    let mut report = None;
    let mut path = String::new();
    if let Some(id) = query.command {
        match ui
            .api()
            .get::<Value>(&format!("/api/v5/command/{id}"))
            .await
        {
            Ok(command) if command["name"] == source.command => {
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
    render(ui, viewer, source, path, None, report, StatusCode::OK)
}

fn render(
    ui: &UiState,
    viewer: &Viewer,
    source: &'static Source,
    path: String,
    error: Option<String>,
    report: Option<ImportReportView>,
    status: StatusCode,
) -> Response {
    let title = format!("Import from {}", source.app);
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, &title, source.section),
        source,
        here: format!("{}{}", ui.url_base, source.path),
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
    queue(&ui, &viewer, &client, form, &SONARR).await
}

/// `POST /settings/movies/import`: the same for Radarr.
pub async fn start_radarr(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<ImportForm>,
) -> Response {
    queue(&ui, &viewer, &client, form, &RADARR).await
}

/// `POST /settings/music/import`: the same for Lidarr.
pub async fn start_lidarr(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<ImportForm>,
) -> Response {
    queue(&ui, &viewer, &client, form, &LIDARR).await
}

async fn queue(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    form: ImportForm,
    source: &'static Source,
) -> Response {
    let path = form.path.trim().to_owned();
    if !path.starts_with('/') {
        return render(
            ui,
            viewer,
            source,
            path,
            Some(format!(
                "Give the full path to {} on this server, starting with /.",
                source.file
            )),
            None,
            StatusCode::BAD_REQUEST,
        );
    }
    let body = json!({
        "name": source.command,
        "path": path,
        "dryRun": form.action != "import",
    });
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(client))
        .await
    {
        Ok(command) => match command["id"].as_i64() {
            Some(id) => Redirect::to(&format!("{}{}?command={id}", ui.url_base, source.path))
                .into_response(),
            None => page_frame::server_error(&"the command API answered without an id"),
        },
        Err(error) => render(
            ui,
            viewer,
            source,
            path,
            Some(error.summary()),
            None,
            StatusCode::BAD_REQUEST,
        ),
    }
}
