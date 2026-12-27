//! `/settings/import`: importing a Sonarr (D35), Radarr (D176) or Lidarr
//! (D177) database from one page (D194, 22e). The user names the program;
//! the import refuses a database from another. The form queues
//! `ImportSonarr`, `ImportRadarr` or `ImportLidarr` through the API
//! (D30); the page then shows that import's run as it goes (22f): its
//! stage, how far its library is, what's being added, its problems and
//! its report, refreshed live, and says so when nothing has moved for a
//! while. `/settings/movies/import` and `/settings/music/import` lead
//! here.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::imports::{self, ImportRun, ItemCounts};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::import_job::library_job;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// After this long without progress a running import is called stalled.
const STALLED_AFTER: chrono::TimeDelta = chrono::TimeDelta::minutes(3);

#[derive(Template)]
#[template(path = "settings_import.html")]
struct ImportPage {
    frame: PageFrame,
    here: String,
    sources: &'static [Source],
    chosen: &'static Source,
    path: String,
    error: Option<String>,
    /// A queued import whose run hasn't started.
    waiting: Option<WaitingView>,
    run: Option<RunView>,
    recent: Vec<RecentView>,
}

/// What the page imports from.
struct Source {
    /// The form's value and the run's program: `sonarr`, `radarr`,
    /// `lidarr`.
    value: &'static str,
    /// `Sonarr`, `Radarr` or `Lidarr`.
    app: &'static str,
    command: &'static str,
    file: &'static str,
    placeholder: &'static str,
    brings: &'static str,
    /// What is added from a metadata source.
    adds: &'static str,
    /// What adding them needs.
    needs: &'static str,
}

const SOURCES: &[Source] = &[
    Source {
        value: "sonarr",
        app: "Sonarr",
        command: command_names::IMPORT_SONARR,
        file: "sonarr.db",
        placeholder: "/var/lib/sonarr/sonarr.db",
        brings: "series (with their monitoring and files), quality profiles, custom formats, tags, root folders, indexers and download clients",
        adds: "series",
        needs: "a TMDB key",
    },
    Source {
        value: "radarr",
        app: "Radarr",
        command: command_names::IMPORT_RADARR,
        file: "radarr.db",
        placeholder: "/var/lib/radarr/radarr.db",
        brings: "movies (with their files and dates), collections, quality profiles, custom formats, naming, tags, root folders, indexers, download clients, connections, import lists, metadata and auto tagging, into the movies' library",
        adds: "movies and collections",
        needs: "a TMDB key",
    },
    Source {
        value: "lidarr",
        app: "Lidarr",
        command: command_names::IMPORT_LIDARR,
        file: "lidarr.db",
        placeholder: "/var/lib/lidarr/lidarr.db",
        brings: "artists (with their albums' monitoring and track files), quality and metadata profiles, custom formats, naming, tags, root folders, indexers, download clients, connections, import lists, metadata and auto tagging, into the music library",
        adds: "artists",
        needs: "MusicBrainz reachable from here",
    },
];

fn source(value: &str) -> &'static Source {
    SOURCES
        .iter()
        .find(|source| source.value.eq_ignore_ascii_case(value.trim()))
        .unwrap_or(&SOURCES[0])
}

struct WaitingView {
    dry_run: bool,
    app: &'static str,
    /// The command's status: `queued`, or how it ended before starting.
    status: String,
    /// Why it ended, when it did.
    text: Option<String>,
    running: bool,
}

/// An import's run as the page shows it.
struct RunView {
    id: i32,
    /// `Dry run from Sonarr`, `Import from Radarr`.
    heading: String,
    /// The stage, in words.
    stage: &'static str,
    running: bool,
    current: Option<String>,
    library: Option<LibraryView>,
    /// How long ago it last moved, in words.
    moved: String,
    /// Set when a running import hasn't moved for [`STALLED_AFTER`].
    stalled: Option<String>,
    /// Its library is unfinished and nothing is adding it.
    can_continue: bool,
    report: Option<String>,
    problems: Vec<OutcomeView>,
    outcomes: Vec<OutcomeView>,
}

struct LibraryView {
    finished: i64,
    total: i64,
    percent: i64,
    what: &'static str,
    failed: i64,
    working: Vec<String>,
}

struct OutcomeView {
    title: String,
    text: String,
}

struct RecentView {
    link: String,
    heading: String,
    stage: &'static str,
    started: String,
}

#[derive(Debug, Deserialize)]
pub struct ImportQuery {
    program: Option<String>,
    command: Option<i32>,
    run: Option<i32>,
}

/// `GET /settings/import`: the form, with `?program=` chosen, and the
/// import `?command=` queued or the run `?run=`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ImportQuery>,
) -> Response {
    let mut chosen = source(query.program.as_deref().unwrap_or_default());
    let mut path = String::new();
    let mut waiting = None;
    let mut run = None;
    let found = match (query.run, query.command) {
        (Some(id), _) => imports::import_run(&ui.pool, id).await,
        (None, Some(id)) => imports::run_of_command(&ui.pool, id).await,
        (None, None) => Ok(None),
    };
    match found {
        Ok(Some(found)) => {
            chosen = source(&found.program);
            path.clone_from(&found.path);
            match run_view(&ui, found).await {
                Ok(view) => run = Some(view),
                Err(error) => return page_frame::server_error(&error),
            }
        }
        Ok(None) => {
            if let (None, Some(id)) = (query.run, query.command)
                && let Some((source, view, command_path)) = waiting_view(&ui, id).await
            {
                chosen = source;
                path = command_path;
                waiting = Some(view);
            }
        }
        Err(error) => return page_frame::server_error(&error),
    }
    let recent = match recent_views(&ui).await {
        Ok(recent) => recent,
        Err(error) => return page_frame::server_error(&error),
    };
    render(
        &ui,
        &viewer,
        Rendered {
            chosen,
            path,
            error: None,
            waiting,
            run,
            recent,
        },
        StatusCode::OK,
    )
}

/// `GET /settings/movies/import`: the page, with Radarr chosen.
pub async fn radarr_page(State(ui): State<UiState>, Query(query): Query<ImportQuery>) -> Response {
    redirect_here(&ui, "radarr", query.command)
}

/// `GET /settings/music/import`, as [`radarr_page`].
pub async fn lidarr_page(State(ui): State<UiState>, Query(query): Query<ImportQuery>) -> Response {
    redirect_here(&ui, "lidarr", query.command)
}

fn redirect_here(ui: &UiState, program: &str, command: Option<i32>) -> Response {
    let command = command
        .map(|id| format!("&command={id}"))
        .unwrap_or_default();
    Redirect::to(&format!(
        "{}/settings/import?program={program}{command}",
        ui.url_base
    ))
    .into_response()
}

/// The command `id` when it's an import that hasn't started its run:
/// queued, or ended before it could (a bad path, refused).
async fn waiting_view(ui: &UiState, id: i32) -> Option<(&'static Source, WaitingView, String)> {
    let command = ui
        .api()
        .get::<Value>(&format!("/api/v5/command/{id}"))
        .await
        .ok()?;
    let source = SOURCES
        .iter()
        .find(|source| command["name"] == source.command)?;
    let status = command["status"].as_str().unwrap_or_default().to_owned();
    let view = WaitingView {
        dry_run: command["body"]["dryRun"].as_bool().unwrap_or(false),
        app: source.app,
        running: matches!(status.as_str(), "queued" | "started"),
        status,
        text: command["exception"]
            .as_str()
            .or_else(|| command["message"].as_str())
            .map(str::to_owned),
    };
    let path = command["body"]["path"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    Some((source, view, path))
}

async fn run_view(ui: &UiState, run: ImportRun) -> Result<RunView, denkeeper_db::sqlx::Error> {
    let source = source(&run.program);
    let counts = imports::item_counts(&ui.pool, run.id).await?;
    let running = run.finished_at.is_none();
    let now = Utc::now();
    let last = last_moved(&run, &counts);
    let stalled = (running && now - last > STALLED_AFTER).then(|| {
        format!(
            "Nothing has moved for {}. It may be stuck: System > Logs says more. A restart picks the import's library up where it stopped.",
            span(now - last)
        )
    });
    let can_continue = run.stage == "library" && running && !library_job_active(ui, run.id).await;
    let library = (counts.total > 0).then(|| LibraryView {
        finished: counts.finished,
        total: counts.total,
        percent: counts.finished * 100 / counts.total.max(1),
        what: source.adds,
        failed: counts.failed,
        working: counts.working.clone(),
    });
    let outcomes = imports::item_outcomes(&ui.pool, run.id, false).await?;
    let problems = outcomes
        .iter()
        .filter(|outcome| outcome.failed)
        .map(|outcome| OutcomeView {
            title: outcome.title.clone(),
            text: outcome.outcome.clone(),
        })
        .collect();
    Ok(RunView {
        id: run.id,
        heading: heading(&run, source),
        stage: stage_words(&run.stage),
        running,
        current: run.current.filter(|_| running),
        library,
        moved: format!("{} ago", span(now - last)),
        stalled,
        can_continue,
        report: run.report,
        problems,
        outcomes: outcomes
            .into_iter()
            .map(|outcome| OutcomeView {
                title: outcome.title,
                text: outcome.outcome,
            })
            .collect(),
    })
}

/// The run's last progress: its own, or its items'.
fn last_moved(run: &ImportRun, counts: &ItemCounts) -> DateTime<Utc> {
    counts
        .last_change
        .map_or(run.updated_at, |items| items.max(run.updated_at))
}

/// Whether an `ImportLibrary` for the run is queued or running; when
/// that can't be read, it counts as running (no Continue offered).
async fn library_job_active(ui: &UiState, run_id: i32) -> bool {
    imports::library_queued(&ui.pool, run_id)
        .await
        .unwrap_or(true)
}

fn heading(run: &ImportRun, source: &Source) -> String {
    let kind = if run.dry_run { "Dry run" } else { "Import" };
    format!("{kind} from {}", source.app)
}

fn stage_words(stage: &str) -> &'static str {
    match stage {
        "reading" => "Reading the database",
        "planning" => "Comparing with what Denkeeper has",
        "settings" => "Writing settings and providers",
        "library" => "Adding the library in the background",
        "done" => "Done",
        "failed" => "Failed",
        _ => "Working",
    }
}

/// A time span in words: `12 s`, `4 min`, `2 h 5 min`.
fn span(delta: chrono::TimeDelta) -> String {
    let seconds = delta.num_seconds().max(0);
    match seconds {
        0..60 => format!("{seconds} s"),
        60..3600 => format!("{} min", seconds / 60),
        _ => format!("{} h {} min", seconds / 3600, seconds % 3600 / 60),
    }
}

async fn recent_views(ui: &UiState) -> Result<Vec<RecentView>, denkeeper_db::sqlx::Error> {
    Ok(imports::recent_runs(&ui.pool, 5)
        .await?
        .into_iter()
        .map(|run| RecentView {
            link: format!("{}/settings/import?run={}", ui.url_base, run.id),
            heading: heading(&run, source(&run.program)),
            stage: stage_words(&run.stage),
            started: run.started_at.format("%Y-%m-%d %H:%M").to_string(),
        })
        .collect())
}

/// What a page shows besides its frame.
struct Rendered {
    chosen: &'static Source,
    path: String,
    error: Option<String>,
    waiting: Option<WaitingView>,
    run: Option<RunView>,
    recent: Vec<RecentView>,
}

fn render(ui: &UiState, viewer: &Viewer, rendered: Rendered, status: StatusCode) -> Response {
    let page = ImportPage {
        frame: PageFrame::new(ui, viewer, "Import", "/settings/import"),
        here: format!("{}/settings/import", ui.url_base),
        sources: SOURCES,
        chosen: rendered.chosen,
        path: rendered.path,
        error: rendered.error,
        waiting: rendered.waiting,
        run: rendered.run,
        recent: rendered.recent,
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
pub struct ImportForm {
    #[serde(default)]
    program: String,
    #[serde(default)]
    path: String,
    /// `dryRun`, `import`, or `continue` (a run's library, by `run`).
    action: String,
    run: Option<i32>,
}

/// `POST /settings/import`: queues the import and shows it, or queues an
/// unfinished run's library again.
pub async fn start(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<ImportForm>,
) -> Response {
    let chosen = source(&form.program);
    let path = form.path.trim().to_owned();
    let refuse = |error: String| {
        render(
            &ui,
            &viewer,
            Rendered {
                chosen,
                path: path.clone(),
                error: Some(error),
                waiting: None,
                run: None,
                recent: Vec::new(),
            },
            StatusCode::BAD_REQUEST,
        )
    };
    if form.action == "continue" {
        let Some(run_id) = form.run else {
            return refuse("Which import to go on with is missing.".to_owned());
        };
        let body = json!({ "name": library_job::COMMAND, "runId": run_id });
        return match ui
            .api()
            .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
            .await
        {
            Ok(_) => Redirect::to(&format!("{}/settings/import?run={run_id}", ui.url_base))
                .into_response(),
            Err(error) => refuse(error.summary()),
        };
    }
    if !path.starts_with('/') {
        return refuse(format!(
            "Give the full path to {} on this server, starting with /.",
            chosen.file
        ));
    }
    let body = json!({
        "name": chosen.command,
        "path": &path,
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
        Err(error) => refuse(error.summary()),
    }
}

#[cfg(test)]
mod tests {
    use chrono::TimeDelta;

    use super::span;

    #[test]
    fn spans_read_in_the_largest_whole_units() {
        assert_eq!(span(TimeDelta::seconds(12)), "12 s");
        assert_eq!(span(TimeDelta::seconds(250)), "4 min");
        assert_eq!(span(TimeDelta::seconds(7_500)), "2 h 5 min");
        assert_eq!(
            span(TimeDelta::seconds(-3)),
            "0 s",
            "a clock skew reads as now"
        );
    }
}
