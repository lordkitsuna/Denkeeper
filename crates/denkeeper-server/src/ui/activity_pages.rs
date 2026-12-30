//! `/activity/queue`, `/activity/history` and `/activity/blocklist`:
//! upstream's Activity pages, read and changed through the API (D30), the
//! queue and lists refreshed live (`/events`).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, Method, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::form::{field, posted};
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PAGE_SIZE, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Paged<T> {
    page: i32,
    total_records: i32,
    records: Vec<T>,
}

/// Page links under a list.
pub struct Pager {
    pub page: i32,
    pub pages: i32,
    pub total: i32,
    /// The list's path with `?page=`, ready for a number.
    pub link: String,
}

impl Pager {
    pub fn new(page: i32, total: i32, link: String) -> Self {
        let pages = ((total + PAGE_SIZE - 1) / PAGE_SIZE).max(1);
        Self {
            page,
            pages,
            total,
            link,
        }
    }

    pub fn has_previous(&self) -> bool {
        self.page > 1
    }

    pub fn has_next(&self) -> bool {
        self.page < self.pages
    }
}

/// The series' title and link, from an embedded series resource.
pub(crate) struct SeriesLink {
    pub(crate) title: String,
    pub(crate) href: String,
}

fn series_link(ui: &UiState, series: &Value) -> Option<SeriesLink> {
    Some(SeriesLink {
        title: series["title"].as_str()?.to_owned(),
        href: format!("{}/series/{}", ui.url_base, series["titleSlug"].as_str()?),
    })
}

/// `1x02 - Title`, as upstream's episode columns.
fn episode_label(episode: &Value) -> String {
    let season = episode["seasonNumber"].as_i64().unwrap_or_default();
    let number = episode["episodeNumber"].as_i64().unwrap_or_default();
    match episode["title"].as_str() {
        Some(title) => format!("{season}x{number:02} - {title}"),
        None => format!("{season}x{number:02}"),
    }
}

pub(crate) fn quality_name(quality: &Value) -> String {
    quality["quality"]["name"]
        .as_str()
        .unwrap_or("Unknown")
        .to_owned()
}

fn local_time(when: DateTime<Utc>) -> String {
    when.with_timezone(&Local)
        .format("%b %-d %Y %H:%M")
        .to_string()
}

// ---- Queue ----

#[derive(Template)]
#[template(path = "activity_queue.html")]
struct QueuePage {
    frame: PageFrame,
    rows: Vec<QueueRow>,
    pager: Pager,
    action: String,
    /// Sortable column headers (D118).
    headers: Vec<SortHeader>,
    /// Items of no known series are shown (upstream's default).
    unknown: bool,
    unknown_href: String,
    select: bool,
    select_href: String,
    /// The list's state for forms that come back to it.
    back: String,
    notice: Option<&'static str>,
    /// Every library's downloads waiting for removal, with their actions.
    waiting: Vec<WaitingRow>,
}

/// A download waiting for removal as the queue page lists it, above the
/// queue: the movies' too, which the shows' queue doesn't hold.
struct WaitingRow {
    id: i32,
    library: &'static str,
    /// The series' or movie's title.
    item: String,
    title: String,
    client: String,
    since: String,
    /// The later removal chosen, in words.
    removal: String,
    messages: Vec<String>,
}

impl WaitingRow {
    fn new(waiting: &denkeeper_db::downloads::AwaitingRemoval) -> Self {
        use denkeeper_db::downloads::RemoveLater;
        let mut messages = Vec::new();
        // The first message explains the state, which the section does.
        for message in waiting.status_messages.iter().skip(1) {
            for text in &message.messages {
                messages.push(format!("{}: {text}", message.title));
            }
        }
        Self {
            id: waiting.id,
            library: match waiting.library {
                denkeeper_profiles::Library::Series => "Series",
                denkeeper_profiles::Library::Movies => "Movies",
                denkeeper_profiles::Library::Music => "Music",
            },
            item: waiting.item_title.clone().unwrap_or_default(),
            title: waiting.title.clone(),
            client: waiting.client_name.clone(),
            since: local_time(waiting.since),
            removal: match waiting.remove_later {
                None => "Waits until you act".to_owned(),
                Some(RemoveLater::SeedGoal) => "When the client's seed goal is met".to_owned(),
                Some(RemoveLater::After(at)) => format!("After {}", local_time(at)),
            },
            messages,
        }
    }
}

/// A list's column header; `href` sorts by it when not empty.
pub(crate) struct SortHeader {
    pub(crate) label: &'static str,
    pub(crate) href: String,
    pub(crate) arrow: &'static str,
    pub(crate) class: &'static str,
}

/// Upstream's queue columns shown here: (label, sort key, class).
const QUEUE_COLUMNS: [(&str, &str, &str); 10] = [
    ("Status", "status", ""),
    ("Series", "series.sortTitle", ""),
    ("Episode", "episode", ""),
    ("Release", "title", ""),
    ("Quality", "quality", ""),
    ("Formats", "", "hide-small"),
    ("Client", "downloadClient", "hide-small"),
    ("Progress", "progress", ""),
    ("Time Left", "timeleft", "hide-small"),
    ("", "", "narrow"),
];

/// The queue list's options, carried in its links.
#[derive(Debug, Default, Deserialize)]
pub struct QueueQuery {
    page: Option<i32>,
    /// One of [`QUEUE_COLUMNS`]' sort keys; time left by default.
    sort: Option<String>,
    /// `desc` for descending.
    dir: Option<String>,
    /// `false` hides items of no known series.
    unknown: Option<bool>,
    select: Option<String>,
    notice: Option<String>,
}

impl QueueQuery {
    fn sort_key(&self) -> &str {
        self.sort
            .as_deref()
            .filter(|key| {
                QUEUE_COLUMNS
                    .iter()
                    .any(|(_, sort, _)| !sort.is_empty() && sort == key)
            })
            .unwrap_or("timeleft")
    }

    fn descending(&self) -> bool {
        self.dir.as_deref() == Some("desc")
    }

    /// The list's path with these options (no page, no select mode).
    fn link(&self, base: &str, sort: &str, descending: bool, unknown: bool) -> String {
        format!(
            "{base}/activity/queue?sort={sort}&dir={}&unknown={unknown}",
            if descending { "desc" } else { "asc" }
        )
    }
}

struct QueueRow {
    id: i32,
    /// Custom format names.
    formats: String,
    series: Option<SeriesLink>,
    episodes: String,
    title: String,
    quality: String,
    protocol: String,
    client: String,
    /// Upstream's queue status: its label and a class for the colour.
    status: &'static str,
    status_kind: &'static str,
    messages: Vec<String>,
    progress: i64,
    size: String,
    time_left: String,
    /// A release a delay holds (or no client took): it can be grabbed now
    /// (D51).
    held: bool,
    /// Manual import for a finished download waiting on an import (D64).
    import_href: Option<String>,
}

/// Upstream's `QueueStatus` cell: the tracked state for finished downloads,
/// the client's status otherwise.
fn queue_status(item: &Value) -> (&'static str, &'static str) {
    let state = item["trackedDownloadState"].as_str().unwrap_or_default();
    let status = item["status"].as_str().unwrap_or_default();
    match state {
        "importPending" => return ("Import pending", "info"),
        "importing" => return ("Importing", "info"),
        "importBlocked" => return ("Import blocked", "warning"),
        "imported" => return ("Imported", "success"),
        "failedPending" => return ("Failed (pending)", "danger"),
        "failed" => return ("Failed", "danger"),
        "ignored" => return ("Ignored", "muted"),
        _ => {}
    }
    match status {
        "queued" => ("Queued", "muted"),
        "paused" => ("Paused", "muted"),
        "completed" => ("Downloaded", "success"),
        "failed" => ("Download failed", "danger"),
        "warning" => ("Download warning", "warning"),
        "delay" => ("Pending", "muted"),
        "downloadClientUnavailable" => ("Client unavailable", "warning"),
        _ => ("Downloading", "info"),
    }
}

fn queue_row(ui: &UiState, item: &Value) -> QueueRow {
    let size = item["size"].as_f64().unwrap_or_default();
    let left = item["sizeLeft"].as_f64().unwrap_or_default();
    // Display only: a rounded percentage.
    #[expect(clippy::cast_possible_truncation, reason = "a 0-100 percentage")]
    let progress = if size > 0.0 {
        (((size - left) / size) * 100.0).round().clamp(0.0, 100.0) as i64
    } else {
        0
    };
    let episodes = match item["episodes"].as_array() {
        Some(list) if item["isFullSeason"] == true || list.len() > 3 => {
            let seasons: Vec<String> = item["seasons"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|season| format!("Season {}", season["seasonNumber"]))
                .collect();
            seasons.join(", ")
        }
        Some(list) => list
            .iter()
            .map(episode_label)
            .collect::<Vec<_>>()
            .join(", "),
        None => String::new(),
    };
    let mut messages = Vec::new();
    for message in item["statusMessages"].as_array().into_iter().flatten() {
        for text in message["messages"].as_array().into_iter().flatten() {
            let title = message["title"].as_str().unwrap_or_default();
            let text = text.as_str().unwrap_or_default();
            messages.push(
                if title.is_empty() || title == item["title"].as_str().unwrap_or_default() {
                    text.to_owned()
                } else {
                    format!("{title}: {text}")
                },
            );
        }
    }
    if let Some(error) = item["errorMessage"].as_str() {
        messages.push(error.to_owned());
    }
    let (status, status_kind) = queue_status(item);
    // Sizes from clients are whole bytes in a JSON number.
    #[expect(clippy::cast_possible_truncation, reason = "byte counts fit an i64")]
    let size_bytes = size as i64;
    let import_href = matches!(
        item["trackedDownloadState"].as_str(),
        Some("importPending" | "importBlocked")
    )
    .then(|| item["downloadId"].as_str())
    .flatten()
    .map(|download_id| {
        format!(
            "{}/wanted/import?downloadId={}",
            ui.url_base,
            url::form_urlencoded::byte_serialize(download_id.as_bytes()).collect::<String>()
        )
    });
    QueueRow {
        formats: item["customFormats"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|format| format["name"].as_str())
            .collect::<Vec<_>>()
            .join(", "),
        import_href,
        held: matches!(
            item["status"].as_str(),
            Some("delay" | "downloadClientUnavailable")
        ),
        id: i32::try_from(item["id"].as_i64().unwrap_or_default()).unwrap_or_default(),
        series: series_link(ui, &item["series"]),
        episodes,
        title: item["title"].as_str().unwrap_or_default().to_owned(),
        quality: quality_name(&item["quality"]),
        protocol: item["protocol"].as_str().unwrap_or_default().to_owned(),
        client: item["downloadClient"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        status,
        status_kind,
        messages,
        progress,
        size: format_bytes(size_bytes),
        time_left: item["timeLeft"].as_str().unwrap_or_default().to_owned(),
    }
}

pub async fn queue(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<QueueQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let sort = query.sort_key().to_owned();
    let descending = query.descending();
    let unknown = query.unknown.unwrap_or(true);
    let path = format!(
        "/api/v5/queue?page={page}&pageSize={PAGE_SIZE}&sortKey={sort}&sortDirection={}&includeUnknownSeriesItems={unknown}&includeSubresources=series&includeSubresources=episodes",
        if descending {
            "descending"
        } else {
            "ascending"
        }
    );
    let paged: Paged<Value> = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let waiting = match denkeeper_db::downloads::awaiting_removals(&ui.pool).await {
        Ok(waiting) => waiting,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|item| {
            let mut row = queue_row(&ui, item);
            // Shown as blocked to the API's clients; its actions are in
            // the section above.
            if waiting.iter().any(|waiting| waiting.id == row.id) {
                row.status = "Waiting for removal";
                row.status_kind = "warning";
            }
            row
        })
        .collect();
    let base = &ui.url_base;
    let here = query.link(base, &sort, descending, unknown);
    let select = query.select.is_some();
    let headers = sort_headers(&QUEUE_COLUMNS, &sort, descending, |key, descending| {
        query.link(base, key, descending, unknown)
    });
    let page = QueuePage {
        frame: PageFrame::new(&ui, &viewer, "Queue", "/activity/queue"),
        rows,
        pager: Pager::new(paged.page, paged.total_records, format!("{here}&page=")),
        action: format!("{base}/activity/queue"),
        headers,
        unknown,
        unknown_href: query.link(base, &sort, descending, !unknown),
        select,
        select_href: if select {
            here.clone()
        } else {
            format!("{here}&select=1")
        },
        back: here,
        notice: match query.notice.as_deref() {
            Some("refreshing") => Some("Checking the download clients."),
            Some("removed") => Some("Selected items removed."),
            Some("grabbed") => Some("Selected releases sent to the download client."),
            Some("noneSelected") => Some("Check at least one item first."),
            Some("importedAnyway") => Some("Imported anyway."),
            Some("importBlocked") => {
                Some("Import anyway was refused for a file: see its messages in the queue.")
            }
            Some("planned") => Some("Dry run: kept on System > Dry Run, not done."),
            Some("removedNow") => Some("Removed from the download client."),
            Some("removeLater") => Some("The removal is set."),
            Some("notWaiting") => Some("That download no longer waits for removal."),
            _ => None,
        },
        waiting: waiting.iter().map(WaitingRow::new).collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// A waiting download's action refused or failed, as the queue's forms
/// answer: back to the list when it no longer waits, else the reason.
fn waiting_failure(
    ui: &UiState,
    back: Option<&str>,
    error: &crate::downloads::awaiting_removal::WaitingActionError,
) -> Response {
    use crate::downloads::awaiting_removal::WaitingActionError;
    match error {
        WaitingActionError::NotWaiting => queue_back(ui, back, "notWaiting"),
        WaitingActionError::Database(error) => page_frame::server_error(error),
        WaitingActionError::ClientGone | WaitingActionError::Client(_) => {
            (StatusCode::BAD_GATEWAY, error.to_string()).into_response()
        }
    }
}

/// `POST /activity/queue/{id}/importanyway`: a download waiting for
/// removal imported without the not-an-upgrade checks (Denkeeper's own).
pub async fn import_anyway(
    State(ui): State<UiState>,
    Path(id): Path<i32>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let back = field(&posted, "back");
    match crate::downloads::awaiting_removal::import_anyway(&ui.pool, ui.folders(), id).await {
        Ok(denkeeper_db::downloads::TrackedState::Imported) => {
            queue_back(&ui, back, "importedAnyway")
        }
        Ok(denkeeper_db::downloads::TrackedState::AwaitingRemoval) => {
            queue_back(&ui, back, "planned")
        }
        Ok(_) => queue_back(&ui, back, "importBlocked"),
        Err(error) => waiting_failure(&ui, back, &error),
    }
}

/// `POST /activity/queue/{id}/removenow`: a download waiting for removal
/// removed from its client, `data=delete` with its data, `keep` without.
pub async fn remove_now(State(ui): State<UiState>, Path(id): Path<i32>, body: Bytes) -> Response {
    use crate::downloads::awaiting_removal::WaitingActionOutcome;
    let posted = posted(&body);
    let back = field(&posted, "back");
    let data = match field(&posted, "data") {
        Some("delete") => denkeeper_download::RemoveData::Delete,
        Some("keep") => denkeeper_download::RemoveData::Keep,
        _ => return (StatusCode::BAD_REQUEST, "Unknown removal choice").into_response(),
    };
    match crate::downloads::awaiting_removal::remove_now(&ui.pool, id, data).await {
        Ok(WaitingActionOutcome::Done) => queue_back(&ui, back, "removedNow"),
        Ok(WaitingActionOutcome::Planned) => queue_back(&ui, back, "planned"),
        Err(error) => waiting_failure(&ui, back, &error),
    }
}

/// The longest "after N days" a removal can be set to: ten years.
const MAX_REMOVE_AFTER_DAYS: i64 = 3650;

/// `POST /activity/queue/{id}/removelater`: when a download waiting for
/// removal leaves its client: `when=seedGoal` once the client's seed goal
/// is met, `days` after `days` days (1 to [`MAX_REMOVE_AFTER_DAYS`]),
/// `never` to keep it waiting until the user acts.
pub async fn remove_later(State(ui): State<UiState>, Path(id): Path<i32>, body: Bytes) -> Response {
    use denkeeper_db::downloads::RemoveLater;
    let posted = posted(&body);
    let back = field(&posted, "back");
    let later = match field(&posted, "when") {
        Some("seedGoal") => Some(RemoveLater::SeedGoal),
        Some("never") => None,
        Some("days") => {
            match field(&posted, "days").and_then(|days| days.trim().parse::<i64>().ok()) {
                Some(days) if (1..=MAX_REMOVE_AFTER_DAYS).contains(&days) => Some(
                    RemoveLater::After(Utc::now() + chrono::Duration::days(days)),
                ),
                _ => {
                    return (
                        StatusCode::BAD_REQUEST,
                        format!("Days must be a whole number from 1 to {MAX_REMOVE_AFTER_DAYS}"),
                    )
                        .into_response();
                }
            }
        }
        _ => return (StatusCode::BAD_REQUEST, "Unknown removal choice").into_response(),
    };
    match crate::downloads::awaiting_removal::remove_later(&ui.pool, id, later).await {
        Ok(()) => queue_back(&ui, back, "removeLater"),
        Err(error) => waiting_failure(&ui, back, &error),
    }
}

#[derive(Debug, Deserialize)]
pub struct RemoveForm {
    /// `removeFromClient` or `ignore`.
    #[serde(rename = "removalMethod")]
    removal_method: String,
    /// `doNotBlocklist`, `blocklistAndSearch` or `blocklistOnly`.
    #[serde(rename = "blocklistMethod")]
    blocklist_method: String,
}

/// `POST /activity/queue/{id}/remove`: upstream's remove dialog, as the
/// API's `DELETE /api/v5/queue/{id}`.
pub async fn remove_from_queue(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
    Form(form): Form<RemoveForm>,
) -> Response {
    let allowed_removal = ["removeFromClient", "ignore"];
    let allowed_blocklist = ["doNotBlocklist", "blocklistAndSearch", "blocklistOnly"];
    if !allowed_removal.contains(&form.removal_method.as_str())
        || !allowed_blocklist.contains(&form.blocklist_method.as_str())
    {
        return (StatusCode::BAD_REQUEST, "Unknown removal choice").into_response();
    }
    let path = format!(
        "/api/v5/queue/{id}?removalMethod={}&blocklistMethod={}",
        form.removal_method, form.blocklist_method
    );
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/activity/queue", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// Where a queue form returns: its `back` when that is the queue list,
/// else the list.
fn queue_back(ui: &UiState, back: Option<&str>, notice: &str) -> Response {
    let list = format!("{}/activity/queue", ui.url_base);
    let back = back
        .filter(|back| {
            back.strip_prefix(&list)
                .is_some_and(|rest| rest.starts_with('?'))
        })
        .unwrap_or(&list);
    let joiner = if back.contains('?') { '&' } else { '?' };
    Redirect::to(&format!("{back}{joiner}notice={notice}")).into_response()
}

/// `POST /activity/queue/refresh`: upstream's Refresh, the
/// `RefreshMonitoredDownloads` command.
pub async fn refresh_queue(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let command = json!({"name": command_names::REFRESH_MONITORED_DOWNLOADS});
    match ui
        .api()
        .send(
            Method::POST,
            "/api/v5/command",
            Some(&command),
            Some(&client),
        )
        .await
    {
        Ok(_) => queue_back(&ui, field(&posted, "back"), "refreshing"),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /activity/queue/bulk`: the checked items removed (with the
/// remove dialog's choices) or grabbed, as `DELETE /api/v5/queue/bulk` and
/// `POST /api/v5/queue/grab/bulk`.
pub async fn bulk_queue(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let back = field(&posted, "back");
    let ids: Vec<i32> = posted
        .iter()
        .filter(|(key, _)| key == "ids")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    if ids.is_empty() {
        return queue_back(&ui, back, "noneSelected");
    }
    let (method, path, notice) = match field(&posted, "action") {
        Some("grab") => (
            Method::POST,
            "/api/v5/queue/grab/bulk".to_owned(),
            "grabbed",
        ),
        Some("remove") => {
            let removal = field(&posted, "removalMethod")
                .filter(|method| ["removeFromClient", "ignore"].contains(method));
            let blocklist = field(&posted, "blocklistMethod").filter(|method| {
                ["doNotBlocklist", "blocklistAndSearch", "blocklistOnly"].contains(method)
            });
            let (Some(removal), Some(blocklist)) = (removal, blocklist) else {
                return (StatusCode::BAD_REQUEST, "Unknown removal choice").into_response();
            };
            (
                Method::DELETE,
                format!("/api/v5/queue/bulk?removalMethod={removal}&blocklistMethod={blocklist}"),
                "removed",
            )
        }
        _ => return (StatusCode::BAD_REQUEST, "Unknown action").into_response(),
    };
    match ui
        .api()
        .send(method, &path, Some(&json!({"ids": ids})), Some(&client))
        .await
    {
        Ok(_) => queue_back(&ui, back, notice),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /activity/queue/{id}/grab`: a held release goes to a client now.
pub async fn grab_from_queue(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v5/queue/grab/{id}");
    match ui
        .api()
        .send(Method::POST, &path, None, Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/activity/queue", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

// ---- History ----

#[derive(Template)]
#[template(path = "activity_history.html")]
struct HistoryPage {
    frame: PageFrame,
    rows: Vec<HistoryRow>,
    pager: Pager,
    /// Upstream's history filters (D119).
    filters: Vec<FilterLink>,
    filter_label: &'static str,
    notice: Option<&'static str>,
}

/// A filter menu entry.
pub(crate) struct FilterLink {
    pub(crate) label: &'static str,
    pub(crate) href: String,
    pub(crate) active: bool,
}

/// Upstream's history filters: (key, label, event type numbers).
const HISTORY_FILTERS: [(&str, &str, &str); 7] = [
    ("all", "All", ""),
    ("grabbed", "Grabbed", "1"),
    ("imported", "Imported", "3"),
    ("failed", "Failed", "4"),
    ("deleted", "Deleted", "5"),
    ("renamed", "Renamed", "6"),
    ("ignored", "Ignored", "7"),
];

#[derive(Debug, Default, Deserialize)]
pub struct HistoryQuery {
    page: Option<i32>,
    /// One of [`HISTORY_FILTERS`]' keys.
    filter: Option<String>,
    notice: Option<String>,
}

/// A history record as the history tables show it (also the series' and
/// episode's history).
pub(crate) struct HistoryRow {
    pub(crate) id: i64,
    /// Upstream's `HistoryDetails` for the event: (label, value).
    pub(crate) facts: Vec<(&'static str, String)>,
    /// A grab, which can be marked as failed.
    pub(crate) can_fail: bool,
    pub(crate) event: &'static str,
    pub(crate) event_kind: &'static str,
    pub(crate) series: Option<SeriesLink>,
    pub(crate) episode: String,
    pub(crate) source_title: String,
    pub(crate) quality: String,
    pub(crate) date: String,
    pub(crate) details: String,
}

/// A history resource (with its series and episode when included) as a row.
pub(crate) fn history_row(ui: &UiState, item: &Value) -> HistoryRow {
    let event_type = item["eventType"].as_str().unwrap_or_default();
    let (event, event_kind) = event_label(event_type);
    HistoryRow {
        id: item["id"].as_i64().unwrap_or_default(),
        facts: history_facts(event_type, item),
        can_fail: event_type == "grabbed",
        event,
        event_kind,
        series: series_link(ui, &item["series"]),
        episode: if item["episode"].is_object() {
            episode_label(&item["episode"])
        } else {
            String::new()
        },
        source_title: item["sourceTitle"].as_str().unwrap_or_default().to_owned(),
        quality: quality_name(&item["quality"]),
        date: item["date"]
            .as_str()
            .and_then(|date| date.parse::<DateTime<Utc>>().ok())
            .map(local_time)
            .unwrap_or_default(),
        details: history_details(event_type, &item["data"]),
    }
}

/// Upstream's `HistoryEventTypeCell` labels.
fn event_label(event: &str) -> (&'static str, &'static str) {
    match event {
        "grabbed" => ("Grabbed", "info"),
        "seriesFolderImported" => ("Imported (series folder)", "success"),
        "downloadFolderImported" => ("Imported", "success"),
        "downloadFailed" => ("Download failed", "danger"),
        "episodeFileDeleted" => ("Episode file deleted", "danger"),
        "episodeFileRenamed" => ("Episode file renamed", "info"),
        "downloadIgnored" => ("Download ignored", "muted"),
        _ => ("Unknown", "muted"),
    }
}

/// One line about the event from its data: the indexer and client for a
/// grab, the path for an import, the reason for a deletion or failure.
fn history_details(event: &str, data: &Value) -> String {
    let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
    match event {
        "grabbed" => [text("indexer"), text("downloadClientName")]
            .into_iter()
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>()
            .join(" via "),
        "downloadFolderImported" | "seriesFolderImported" => text("importedPath"),
        "episodeFileDeleted" => text("reason"),
        "downloadFailed" | "downloadIgnored" => text("message"),
        _ => String::new(),
    }
}

/// Upstream's `HistoryDetails`: what a history record's data says, by
/// event, as (label, value) pairs; empty values are left out.
fn history_facts(event: &str, item: &Value) -> Vec<(&'static str, String)> {
    let data = &item["data"];
    let text = |key: &str| match &data[key] {
        Value::String(text) => text.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    };
    let bytes = |key: &str| {
        text(key)
            .parse::<i64>()
            .ok()
            .filter(|size| *size > 0)
            .map(format_bytes)
            .unwrap_or_default()
    };
    let when = |key: &str| {
        text(key)
            .parse::<DateTime<Utc>>()
            .map(local_time)
            .unwrap_or_default()
    };
    let score = |key: &str| match text(key).parse::<i64>() {
        Ok(score) if score > 0 => format!("+{score}"),
        Ok(score) => score.to_string(),
        Err(_) => String::new(),
    };
    let name = item["sourceTitle"].as_str().unwrap_or_default().to_owned();
    let facts: Vec<(&'static str, String)> = match event {
        "grabbed" => vec![
            ("Name", name),
            ("Indexer", text("indexer")),
            ("Release Group", text("releaseGroup")),
            ("Custom Format Score", score("customFormatScore")),
            ("Series Match Type", text("seriesMatchType")),
            (
                "Release Source",
                match text("releaseSource").as_str() {
                    "Rss" => "RSS".to_owned(),
                    "Search" => "Search".to_owned(),
                    "UserInvokedSearch" => "User Invoked Search".to_owned(),
                    "InteractiveSearch" => "Interactive Search".to_owned(),
                    "ReleasePush" => "Release Push".to_owned(),
                    "Unknown" => "Unknown".to_owned(),
                    _ => String::new(),
                },
            ),
            ("Info URL", text("nzbInfoUrl")),
            (
                "Download Client",
                match (text("downloadClientName"), text("downloadClient")) {
                    (name, _) if !name.is_empty() => name,
                    (_, kind) => kind,
                },
            ),
            ("Grab ID", text("downloadId")),
            (
                "Age When Grabbed",
                match text("age").as_str() {
                    "" => String::new(),
                    "1" => "1 day".to_owned(),
                    days => format!("{days} days"),
                },
            ),
            ("Published Date", when("publishedDate")),
            ("Size", bytes("size")),
        ],
        "downloadFailed" => vec![
            ("Name", name),
            ("Grab ID", text("downloadId")),
            ("Indexer", text("indexer")),
            ("Message", text("message")),
            ("Source", text("source")),
        ],
        "downloadFolderImported" | "seriesFolderImported" => vec![
            ("Name", name),
            ("Source", text("droppedPath")),
            ("Imported To", text("importedPath")),
            ("Custom Format Score", score("customFormatScore")),
            ("File Size", bytes("size")),
        ],
        "episodeFileDeleted" => vec![
            ("Name", name),
            (
                "Reason",
                match text("reason").as_str() {
                    "Manual" => "File was deleted manually".to_owned(),
                    "MissingFromDisk" => "The file was missing from disk".to_owned(),
                    "Upgrade" => "File was deleted to import an upgrade".to_owned(),
                    other => other.to_owned(),
                },
            ),
            ("Custom Format Score", score("customFormatScore")),
            ("File Size", bytes("size")),
        ],
        "episodeFileRenamed" => vec![
            ("Source Path", text("sourcePath")),
            ("Source Relative Path", text("sourceRelativePath")),
            ("Destination Path", text("path")),
            ("Destination Relative Path", text("relativePath")),
        ],
        "downloadIgnored" => vec![
            ("Name", name),
            ("Grab ID", text("downloadId")),
            ("Message", text("message")),
        ],
        _ => vec![("Name", name)],
    };
    facts
        .into_iter()
        .filter(|(_, value)| !value.is_empty())
        .collect()
}

pub async fn history(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<HistoryQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let (filter_key, filter_label, event_type) = HISTORY_FILTERS
        .iter()
        .find(|(key, _, _)| Some(*key) == query.filter.as_deref())
        .copied()
        .unwrap_or(HISTORY_FILTERS[0]);
    let event_filter = if event_type.is_empty() {
        String::new()
    } else {
        format!("&eventType={event_type}")
    };
    let path = format!(
        "/api/v5/history?page={page}&pageSize={PAGE_SIZE}&sortKey=date&sortDirection=descending{event_filter}&includeSubresources=series&includeSubresources=episode"
    );
    let paged: Paged<Value> = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|item| history_row(&ui, item))
        .collect();
    let list = format!("{}/activity/history", ui.url_base);
    let page = HistoryPage {
        frame: PageFrame::new(&ui, &viewer, "History", "/activity/history"),
        rows,
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{list}?filter={filter_key}&page="),
        ),
        filters: HISTORY_FILTERS
            .iter()
            .map(|(key, label, _)| FilterLink {
                label,
                href: format!("{list}?filter={key}"),
                active: *key == filter_key,
            })
            .collect(),
        filter_label,
        notice: match query.notice.as_deref() {
            Some("markedFailed") => Some("Marked as failed."),
            _ => None,
        },
    };
    page_frame::render(&page, StatusCode::OK)
}

/// The page a form was posted from, from `Referer`, when it is one of
/// ours (same origin, under the URL base); its path and query.
fn referring_page(ui: &UiState, headers: &HeaderMap) -> Option<String> {
    let referer = headers.get(header::REFERER)?.to_str().ok()?;
    let url = url::Url::parse(referer).ok()?;
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let origin = match url.port() {
        Some(port) => format!("{}:{port}", url.host_str()?),
        None => url.host_str()?.to_owned(),
    };
    if origin != host {
        return None;
    }
    let path = url.path();
    if !path.starts_with(&format!("{}/", ui.url_base)) {
        return None;
    }
    let back = match url.query() {
        Some(query) => format!("{path}?{query}"),
        None => path.to_owned(),
    };
    // `//host/...` passes the base check with no base and would redirect
    // to another site (the audit's S10).
    (crate::ui::ui_access::safe_return_path(Some(&back)) == back).then_some(back)
}

/// Upstream's `BlocklistDetailsModal`: (label, value), empty ones left out.
fn blocklist_facts(item: &Value) -> Vec<(&'static str, String)> {
    let text = |key: &str| item[key].as_str().unwrap_or_default().to_owned();
    let names = |key: &str| {
        item[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|entry| entry["name"].as_str())
            .collect::<Vec<_>>()
            .join(", ")
    };
    [
        ("Name", text("sourceTitle")),
        ("Protocol", text("protocol")),
        ("Indexer", text("indexer")),
        ("Languages", names("languages")),
        ("Formats", names("customFormats")),
        ("Message", text("message")),
    ]
    .into_iter()
    .filter(|(_, value)| !value.is_empty())
    .collect()
}

/// `POST /activity/blocklist/bulk`: the checked items removed, as
/// `DELETE /api/v5/blocklist/bulk`.
pub async fn bulk_blocklist(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let list = format!("{}/activity/blocklist", ui.url_base);
    let back = field(&posted, "back")
        .filter(|back| {
            back.strip_prefix(&list)
                .is_some_and(|rest| rest.starts_with('?'))
        })
        .unwrap_or(&list);
    let joiner = if back.contains('?') { '&' } else { '?' };
    let ids: Vec<i32> = posted
        .iter()
        .filter(|(key, _)| key == "ids")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    if ids.is_empty() {
        return Redirect::to(&format!("{back}{joiner}notice=noneSelected")).into_response();
    }
    match ui
        .api()
        .send(
            Method::DELETE,
            "/api/v5/blocklist/bulk",
            Some(&json!({"ids": ids})),
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{back}{joiner}notice=removed")).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /activity/history/{id}/failed`: upstream's Mark as Failed, as
/// `POST /api/v5/history/failed/{id}`; back to the page it came from.
pub async fn mark_failed(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i64>,
    headers: HeaderMap,
) -> Response {
    let path = format!("/api/v5/history/failed/{id}");
    if let Err(error) = ui
        .api()
        .send(Method::POST, &path, None, Some(&client))
        .await
    {
        return (StatusCode::BAD_REQUEST, error.summary()).into_response();
    }
    let list = format!("{}/activity/history", ui.url_base);
    let back = referring_page(&ui, &headers).unwrap_or_else(|| list.clone());
    let back = if back.starts_with(&list) {
        let without = back
            .split('&')
            .filter(|part| !part.starts_with("notice="))
            .collect::<Vec<_>>()
            .join("&");
        let joiner = if without.contains('?') { '&' } else { '?' };
        format!("{without}{joiner}notice=markedFailed")
    } else {
        back
    };
    Redirect::to(&back).into_response()
}

// ---- Blocklist ----

#[derive(Template)]
#[template(path = "activity_blocklist.html")]
struct BlocklistPage {
    frame: PageFrame,
    rows: Vec<BlocklistRow>,
    pager: Pager,
    action: String,
    /// Sortable column headers (D119).
    headers: Vec<SortHeader>,
    select: bool,
    select_href: String,
    back: String,
    notice: Option<&'static str>,
}

/// Upstream's blocklist columns: (label, sort key, class).
const BLOCKLIST_COLUMNS: [(&str, &str, &str); 6] = [
    ("Series", "series.sortTitle", ""),
    ("Source Title", "sourceTitle", ""),
    ("Quality", "quality", ""),
    ("Indexer", "indexer", "hide-small"),
    ("Date", "date", ""),
    ("", "", "narrow"),
];

#[derive(Debug, Default, Deserialize)]
pub struct BlocklistQuery {
    page: Option<i32>,
    /// One of [`BLOCKLIST_COLUMNS`]' sort keys; the date by default.
    sort: Option<String>,
    /// `asc` for ascending; newest first by default.
    dir: Option<String>,
    select: Option<String>,
    notice: Option<String>,
}

/// Column headers sorting by `sort`, each linking to `link(key, descending)`.
pub(crate) fn sort_headers(
    columns: &[(&'static str, &'static str, &'static str)],
    sort: &str,
    descending: bool,
    link: impl Fn(&str, bool) -> String,
) -> Vec<SortHeader> {
    columns
        .iter()
        .map(|(label, key, class)| {
            let active = !key.is_empty() && *key == sort;
            SortHeader {
                label,
                href: if key.is_empty() {
                    String::new()
                } else {
                    link(key, active && !descending)
                },
                arrow: match (active, descending) {
                    (false, _) => "",
                    (true, false) => "▲",
                    (true, true) => "▼",
                },
                class,
            }
        })
        .collect()
}

struct BlocklistRow {
    id: i32,
    /// Upstream's `BlocklistDetails`: (label, value).
    facts: Vec<(&'static str, String)>,
    series: Option<SeriesLink>,
    source_title: String,
    quality: String,
    protocol: String,
    indexer: String,
    message: String,
    date: String,
}

pub async fn blocklist(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<BlocklistQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let sort = query
        .sort
        .as_deref()
        .filter(|key| {
            BLOCKLIST_COLUMNS
                .iter()
                .any(|(_, sort, _)| !sort.is_empty() && sort == key)
        })
        .unwrap_or("date");
    let descending = query.dir.as_deref() != Some("asc");
    let path = format!(
        "/api/v5/blocklist?page={page}&pageSize={PAGE_SIZE}&sortKey={sort}&sortDirection={}",
        if descending {
            "descending"
        } else {
            "ascending"
        }
    );
    let paged: Paged<Value> = match ui.api().get(&path).await {
        Ok(paged) => paged,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = paged
        .records
        .iter()
        .map(|item| BlocklistRow {
            id: i32::try_from(item["id"].as_i64().unwrap_or_default()).unwrap_or_default(),
            facts: blocklist_facts(item),
            series: series_link(&ui, &item["series"]),
            source_title: item["sourceTitle"].as_str().unwrap_or_default().to_owned(),
            quality: quality_name(&item["quality"]),
            protocol: item["protocol"].as_str().unwrap_or_default().to_owned(),
            indexer: item["indexer"].as_str().unwrap_or_default().to_owned(),
            message: item["message"].as_str().unwrap_or_default().to_owned(),
            date: item["date"]
                .as_str()
                .and_then(|date| date.parse::<DateTime<Utc>>().ok())
                .map(local_time)
                .unwrap_or_default(),
        })
        .collect();
    let list = format!("{}/activity/blocklist", ui.url_base);
    let link = |key: &str, descending: bool| {
        format!(
            "{list}?sort={key}&dir={}",
            if descending { "desc" } else { "asc" }
        )
    };
    let here = link(sort, descending);
    let select = query.select.is_some();
    let page = BlocklistPage {
        frame: PageFrame::new(&ui, &viewer, "Blocklist", "/activity/blocklist"),
        rows,
        pager: Pager::new(paged.page, paged.total_records, format!("{here}&page=")),
        action: list.clone(),
        headers: sort_headers(&BLOCKLIST_COLUMNS, sort, descending, link),
        select,
        select_href: if select {
            here.clone()
        } else {
            format!("{here}&select=1")
        },
        back: here,
        notice: match query.notice.as_deref() {
            Some("removed") => Some("Selected items removed from the blocklist."),
            Some("noneSelected") => Some("Check at least one item first."),
            _ => None,
        },
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /activity/blocklist/{id}/remove`.
pub async fn remove_from_blocklist(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v5/blocklist/{id}");
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/activity/blocklist", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

/// `POST /activity/blocklist/clear`: upstream's "Clear" button, the
/// `ClearBlocklist` command.
pub async fn clear_blocklist(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let body = json!({"name": command_names::CLEAR_BLOCKLIST});
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/activity/blocklist", ui.url_base)).into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn only_our_own_pages_are_gone_back_to() {
        let pool = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://127.0.0.1:1/unused")
            .unwrap();
        let ui = UiState::new(pool);
        let back = |referer: &str| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, "box:8989".parse().unwrap());
            headers.insert(header::REFERER, referer.parse().unwrap());
            referring_page(&ui, &headers)
        };
        assert_eq!(
            back("http://box:8989/activity/queue?page=2").as_deref(),
            Some("/activity/queue?page=2")
        );
        assert_eq!(
            back("http://elsewhere/activity/queue"),
            None,
            "another host"
        );
        assert_eq!(back("http://box:8989//evil.example/x"), None, "S10");
    }

    #[test]
    fn queue_status_prefers_the_tracked_state() {
        assert_eq!(
            queue_status(&json!({"status": "completed", "trackedDownloadState": "importBlocked"})),
            ("Import blocked", "warning")
        );
        assert_eq!(
            queue_status(&json!({"status": "downloading", "trackedDownloadState": "downloading"})),
            ("Downloading", "info")
        );
        assert_eq!(
            queue_status(&json!({"status": "paused", "trackedDownloadState": "downloading"})),
            ("Paused", "muted")
        );
    }

    #[test]
    fn pages_count_up() {
        let pager = Pager::new(2, 101, String::new());
        assert_eq!(pager.pages, 3);
        assert!(
            pager.has_previous() && pager.has_next(),
            "page 2 of 3 has a previous and a next page"
        );
        assert_eq!(Pager::new(1, 0, String::new()).pages, 1);
    }

    #[test]
    fn history_details_read_the_event_data() {
        assert_eq!(
            history_details(
                "grabbed",
                &json!({"indexer": "Jackett", "downloadClientName": "Transmission"})
            ),
            "Jackett via Transmission"
        );
        assert_eq!(
            history_details("episodeFileDeleted", &json!({"reason": "Upgrade"})),
            "Upgrade"
        );
    }
}
