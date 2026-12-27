//! System > Events: the database log (D124) through `/api/v5/log`, as
//! upstream's `frontend/src/System/Events`: newest first, 50 a page, the
//! level filter (All, Info, Warn, Error), Refresh and Clear.

use askama::Template;
use axum::Extension;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::json;

use crate::client_info::ClientInfo;
use crate::ui::activity_pages::Pager;
use crate::ui::page_frame::{self, PAGE_SIZE, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Upstream's filter menu: `(key, label)`; the key is `/api/v5/log`'s
/// `level`, which shows that level and the ones above it.
const FILTERS: [(&str, &str); 4] = [
    ("", "All"),
    ("info", "Info"),
    ("warn", "Warn"),
    ("error", "Error"),
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogItem {
    time: DateTime<Utc>,
    level: String,
    logger: String,
    message: String,
    exception: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LogPage {
    total_records: i32,
    records: Vec<LogItem>,
}

/// One row: the level's badge class, the level, time, component, message
/// and exception.
pub struct EventRow {
    pub badge: &'static str,
    pub level: String,
    pub time: String,
    pub logger: String,
    pub message: String,
    pub exception: String,
}

#[derive(Template)]
#[template(path = "system_events.html")]
struct EventsPage {
    frame: PageFrame,
    /// `(href, label, chosen)`.
    filters: Vec<(String, &'static str, bool)>,
    level: String,
    rows: Vec<EventRow>,
    pager: Pager,
    notice: Option<&'static str>,
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    page: Option<i32>,
    level: Option<String>,
    notice: Option<String>,
}

/// Upstream's `LogsTableRow` icons, as badge classes.
fn badge(level: &str) -> &'static str {
    match level {
        "fatal" | "error" => "danger",
        "warn" => "warning",
        "info" => "info",
        _ => "muted",
    }
}

/// `GET /system/events`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<EventsQuery>,
) -> Response {
    let level = query
        .level
        .filter(|level| FILTERS.iter().any(|(key, _)| key == level))
        .unwrap_or_default();
    let page = query.page.unwrap_or(1).max(1);
    let path = format!(
        "/api/v5/log?page={page}&pageSize={PAGE_SIZE}&sortKey=time&sortDirection=descending{}",
        if level.is_empty() {
            String::new()
        } else {
            format!("&level={level}")
        }
    );
    let events: LogPage = match ui.api().get(&path).await {
        Ok(events) => events,
        Err(error) => return page_frame::server_error(&error),
    };
    let here = format!("{}/system/events", ui.url_base);
    let level_query = if level.is_empty() {
        String::new()
    } else {
        format!("level={level}&")
    };
    let rows = events
        .records
        .into_iter()
        .map(|event| EventRow {
            badge: badge(&event.level),
            time: event
                .time
                .with_timezone(&Local)
                .format("%b %-d %Y %H:%M:%S")
                .to_string(),
            level: event.level,
            logger: event.logger,
            message: event.message,
            exception: event.exception.unwrap_or_default(),
        })
        .collect();
    page_frame::render(
        &EventsPage {
            frame: PageFrame::new(&ui, &viewer, "Events", "/system/events"),
            filters: FILTERS
                .iter()
                .map(|(key, label)| {
                    let href = if key.is_empty() {
                        here.clone()
                    } else {
                        format!("{here}?level={key}")
                    };
                    (href, *label, *key == level)
                })
                .collect(),
            pager: Pager {
                page,
                pages: ((events.total_records + PAGE_SIZE - 1) / PAGE_SIZE).max(1),
                total: events.total_records,
                link: format!("{here}?{level_query}page="),
            },
            level,
            rows,
            notice: match query.notice.as_deref() {
                Some("cleared") => Some("Clearing the log is queued."),
                _ => None,
            },
        },
        StatusCode::OK,
    )
}

/// `POST /system/events/clear`: upstream's `ClearLog` command.
pub async fn clear(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let body = json!({"name": command_names::CLEAR_LOG});
    match ui
        .api()
        .send(Method::POST, "/api/v5/command", Some(&body), Some(&client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}/system/events?notice=cleared", ui.url_base)).into_response()
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_get_upstreams_colours() {
        assert_eq!(badge("error"), "danger");
        assert_eq!(badge("warn"), "warning");
        assert_eq!(badge("info"), "info");
        assert_eq!(badge("debug"), "muted");
    }
}
