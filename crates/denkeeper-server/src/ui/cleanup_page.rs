//! Activity > Cleanup (D15, step 12b): the download cleanup list, picking
//! items, a confirmation listing exactly what goes, then removal. UI routes
//! only: API v5 has no such endpoint.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;

use crate::downloads::cleanup::{self, CleanupItem};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_index_page::format_bytes;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/activity/cleanup";

struct CleanupRow {
    key: String,
    title: String,
    client: String,
    reason: &'static str,
    path: String,
    size: String,
    added: String,
    ratio: String,
    seeding: String,
}

fn row(item: &CleanupItem) -> CleanupRow {
    CleanupRow {
        key: item.key(),
        title: item.title.clone(),
        client: item.client_name.clone(),
        reason: item.reason.label(),
        path: item.path.clone(),
        size: format_bytes(item.size),
        added: item
            .added
            .map(|added| {
                DateTime::<Utc>::from(added)
                    .with_timezone(&Local)
                    .format("%b %-d %Y")
                    .to_string()
            })
            .unwrap_or_default(),
        ratio: item
            .seed_ratio
            .map(|ratio| format!("{ratio:.2}"))
            .unwrap_or_default(),
        seeding: item.seeding_time.map(duration_text).unwrap_or_default(),
    }
}

/// `3 d`, `5 h`, `12 min`.
fn duration_text(duration: std::time::Duration) -> String {
    let minutes = duration.as_secs() / 60;
    match minutes {
        0..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

#[derive(Template)]
#[template(path = "activity_cleanup.html")]
struct CleanupPage {
    frame: PageFrame,
    action: String,
    rows: Vec<CleanupRow>,
    total: String,
    problems: Vec<String>,
    notice: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CleanupQuery {
    removed: Option<usize>,
    failed: Option<usize>,
    skipped: Option<usize>,
}

fn notice(query: &CleanupQuery) -> Option<String> {
    let removed = query.removed?;
    let mut text = format!("{removed} item(s) removed.");
    if let Some(failed) = query.failed.filter(|n| *n > 0) {
        text.push_str(&format!(" {failed} couldn't be removed; the log says why."));
    }
    if let Some(skipped) = query.skipped.filter(|n| *n > 0) {
        text.push_str(&format!(
            " {skipped} were no longer on the list and were left alone."
        ));
    }
    Some(text)
}

fn total_size(items: &[&CleanupItem]) -> String {
    let bytes: i64 = items.iter().map(|item| item.size.max(0)).sum();
    format_bytes(bytes)
}

/// `GET /activity/cleanup`.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<CleanupQuery>,
) -> Response {
    let list = match cleanup::cleanup_list(&ui.pool).await {
        Ok(list) => list,
        Err(error) => return page_frame::server_error(&error),
    };
    let items: Vec<&CleanupItem> = list.items.iter().collect();
    let page = CleanupPage {
        frame: PageFrame::new(&ui, &viewer, "Cleanup", PATH),
        action: format!("{}{PATH}", ui.url_base),
        rows: items.iter().map(|item| row(item)).collect(),
        total: total_size(&items),
        problems: list.problems,
        notice: notice(&query),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// The `item` values of a posted form, and whether it says `confirm=yes`.
fn posted(body: &[u8]) -> (Vec<String>, bool) {
    let mut keys = Vec::new();
    let mut confirmed = false;
    for (name, value) in form_urlencoded::parse(body) {
        match name.as_ref() {
            "item" => keys.push(value.into_owned()),
            "confirm" => confirmed = value == "yes",
            _ => {}
        }
    }
    (keys, confirmed)
}

#[derive(Template)]
#[template(path = "activity_cleanup_confirm.html")]
struct ConfirmPage {
    frame: PageFrame,
    action: String,
    rows: Vec<CleanupRow>,
    total: String,
}

/// `POST /activity/cleanup/confirm`: the picked items, still on the list,
/// for a last look.
pub async fn confirm(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    let (keys, _) = posted(&body);
    let back = format!("{}{PATH}", ui.url_base);
    if keys.is_empty() {
        return Redirect::to(&back).into_response();
    }
    let list = match cleanup::cleanup_list(&ui.pool).await {
        Ok(list) => list,
        Err(error) => return page_frame::server_error(&error),
    };
    let chosen: Vec<&CleanupItem> = list
        .items
        .iter()
        .filter(|item| keys.contains(&item.key()))
        .collect();
    if chosen.is_empty() {
        return Redirect::to(&back).into_response();
    }
    let page = ConfirmPage {
        frame: PageFrame::new(&ui, &viewer, "Cleanup", PATH),
        action: back,
        rows: chosen.iter().map(|item| row(item)).collect(),
        total: total_size(&chosen),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /activity/cleanup/remove`: removes the confirmed items, then back
/// to the list with what happened.
pub async fn remove(State(ui): State<UiState>, body: Bytes) -> Response {
    let (keys, confirmed) = posted(&body);
    if !confirmed {
        return (StatusCode::BAD_REQUEST, "Removal wasn't confirmed").into_response();
    }
    match cleanup::remove_items(&ui.pool, &keys).await {
        Ok(report) => Redirect::to(&format!(
            "{}{PATH}?removed={}&failed={}&skipped={}",
            ui.url_base,
            report.removed.len(),
            report.failed.len(),
            report.skipped
        ))
        .into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations_read_in_the_largest_whole_unit() {
        let minutes = |m: u64| duration_text(std::time::Duration::from_secs(m * 60));
        assert_eq!(minutes(12), "12 min");
        assert_eq!(minutes(300), "5 h");
        assert_eq!(minutes(4320), "3 d");
    }

    #[test]
    fn forms_give_every_item_and_the_confirmation() {
        let (keys, confirmed) = posted(b"item=d%3A1%3AABC&item=l%3A1%3A%2Fd%2Fx&confirm=yes");
        assert_eq!(keys, ["d:1:ABC", "l:1:/d/x"]);
        assert!(confirmed);
        assert!(!posted(b"item=d%3A1%3AABC").1);
    }

    #[test]
    fn the_notice_says_what_happened() {
        assert_eq!(notice(&CleanupQuery::default()), None);
        let query = CleanupQuery {
            removed: Some(2),
            failed: Some(1),
            skipped: Some(0),
        };
        assert_eq!(
            notice(&query).as_deref(),
            Some("2 item(s) removed. 1 couldn't be removed; the log says why.")
        );
    }
}
