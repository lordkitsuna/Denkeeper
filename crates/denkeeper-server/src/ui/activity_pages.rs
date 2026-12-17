//! `/activity/queue`, `/activity/history` and `/activity/blocklist`:
//! upstream's Activity pages, read and changed through the API (D30), the
//! queue and lists refreshed live (`/events`).

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::delay_profile_pages::{field, posted};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_index_page::format_bytes;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PAGE_SIZE: i32 = 50;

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

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    page: Option<i32>,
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

fn quality_name(quality: &Value) -> String {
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
    headers: Vec<QueueHeader>,
    /// Items of no known series are shown (upstream's default).
    unknown: bool,
    unknown_href: String,
    select: bool,
    select_href: String,
    /// The list's state for forms that come back to it.
    back: String,
    notice: Option<&'static str>,
}

/// A column header; `href` sorts by it when not empty.
struct QueueHeader {
    label: &'static str,
    href: String,
    arrow: &'static str,
    class: &'static str,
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
    let rows = paged
        .records
        .iter()
        .map(|item| queue_row(&ui, item))
        .collect();
    let base = &ui.url_base;
    let here = query.link(base, &sort, descending, unknown);
    let select = query.select.is_some();
    let headers = QUEUE_COLUMNS
        .iter()
        .map(|(label, key, class)| {
            let active = !key.is_empty() && *key == sort;
            QueueHeader {
                label,
                href: if key.is_empty() {
                    String::new()
                } else {
                    query.link(base, key, active && !descending, unknown)
                },
                arrow: match (active, descending) {
                    (false, _) => "",
                    (true, false) => "▲",
                    (true, true) => "▼",
                },
                class,
            }
        })
        .collect();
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
            _ => None,
        },
    };
    page_frame::render(&page, StatusCode::OK)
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
    let command = json!({"name": "RefreshMonitoredDownloads"});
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
}

/// A history record as the history tables show it (also the series' and
/// episode's history).
pub(crate) struct HistoryRow {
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

pub async fn history(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<PageQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let path = format!(
        "/api/v5/history?page={page}&pageSize={PAGE_SIZE}&sortKey=date&sortDirection=descending&includeSubresources=series&includeSubresources=episode"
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
    let page = HistoryPage {
        frame: PageFrame::new(&ui, &viewer, "History", "/activity/history"),
        rows,
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{}/activity/history?page=", ui.url_base),
        ),
    };
    page_frame::render(&page, StatusCode::OK)
}

// ---- Blocklist ----

#[derive(Template)]
#[template(path = "activity_blocklist.html")]
struct BlocklistPage {
    frame: PageFrame,
    rows: Vec<BlocklistRow>,
    pager: Pager,
    action: String,
}

struct BlocklistRow {
    id: i32,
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
    Query(query): Query<PageQuery>,
) -> Response {
    let page = query.page.unwrap_or(1).max(1);
    let path = format!(
        "/api/v5/blocklist?page={page}&pageSize={PAGE_SIZE}&sortKey=date&sortDirection=descending"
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
    let page = BlocklistPage {
        frame: PageFrame::new(&ui, &viewer, "Blocklist", "/activity/blocklist"),
        rows,
        pager: Pager::new(
            paged.page,
            paged.total_records,
            format!("{}/activity/blocklist?page=", ui.url_base),
        ),
        action: format!("{}/activity/blocklist", ui.url_base),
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
    let body = json!({"name": "ClearBlocklist"});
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
        assert!(pager.has_previous() && pager.has_next());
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
