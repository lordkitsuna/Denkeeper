//! Activity > Cleanup (D15, step 12b): the download cleanup list, picking
//! items, a confirmation listing exactly what goes, then removal. UI routes
//! only: API v5 has no such endpoint. The list is paged and filtered by
//! reason; a page's items can be picked at once, and Clean All takes every
//! item the filter shows to the same confirmation (D197). More than
//! [`IN_PLACE_MOST`] items are removed by a `CleanUpDownloads` command,
//! whose progress the page follows (D256).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Query, RawQuery, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Redirect, Response};
use chrono::{DateTime, Local, Utc};
use serde::Deserialize;

use denkeeper_db::commands::{Command, Status, command_names};

use crate::downloads::cleanup::{self, CleanupItem, CleanupReason};
use crate::ui::activity_pages::Pager;
use crate::ui::format::format_bytes;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PATH: &str = "/activity/cleanup";

/// Items on a page of the list: [`page_frame::PAGE_SIZE`], as an index.
const PAGE_SIZE: usize = page_frame::PAGE_SIZE as usize;

/// Rows the confirmation shows; it removes all it was given, and says how
/// many more there are.
const CONFIRM_ROWS: usize = 200;

/// The most items removed while the confirmation's request waits; more
/// go to a `CleanUpDownloads` command (D256), as each download is a call
/// to its client.
const IN_PLACE_MOST: usize = 10;

/// Every reason, in the order the filter offers them.
const REASONS: [CleanupReason; 7] = [
    CleanupReason::Superseded,
    CleanupReason::RemovedFromLibrary,
    CleanupReason::NeverImported,
    CleanupReason::Unknown,
    CleanupReason::Leftover,
    CleanupReason::BetterCopy,
    CleanupReason::AlreadyInLibrary,
];

/// The reason's name in the page's `reason=`.
fn reason_slug(reason: CleanupReason) -> &'static str {
    match reason {
        CleanupReason::Superseded => "superseded",
        CleanupReason::RemovedFromLibrary => "removed",
        CleanupReason::NeverImported => "neverImported",
        CleanupReason::Unknown => "unknown",
        CleanupReason::Leftover => "leftover",
        CleanupReason::BetterCopy => "betterCopy",
        CleanupReason::AlreadyInLibrary => "alreadyInLibrary",
    }
}

/// The reason a `reason=` names; `None` for every reason (an unknown name
/// too).
fn reason_named(slug: Option<&str>) -> Option<CleanupReason> {
    let slug = slug?;
    REASONS
        .into_iter()
        .find(|reason| reason_slug(*reason).eq_ignore_ascii_case(slug))
}

/// The items `reason` keeps (all of them for `None`), in a stable order
/// so pages don't shift between loads: by reason, then title, then key.
fn filtered(items: &[CleanupItem], reason: Option<CleanupReason>) -> Vec<&CleanupItem> {
    let rank = |reason: CleanupReason| REASONS.iter().position(|known| *known == reason);
    let mut kept: Vec<&CleanupItem> = items
        .iter()
        .filter(|item| reason.is_none_or(|reason| item.reason == reason))
        .collect();
    kept.sort_by_cached_key(|item| (rank(item.reason), item.title.to_lowercase(), item.key()));
    kept
}

/// One choice of the reason filter.
struct ReasonLink {
    label: &'static str,
    count: usize,
    href: String,
    chosen: bool,
}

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
    /// The list, when this answer read it (`?run=1`); `None` for the page
    /// that opens at once and fetches it (D223).
    list: Option<ListView>,
    /// Where the page's script fetches the list from (`?list=1`).
    list_url: String,
    /// The page with its list, for a browser without script (`?run=1`).
    run_url: String,
    notice: Option<String>,
    /// A background removal (`?task=`, D256): followed instead of the list.
    task: Option<TaskView>,
}

/// A `CleanUpDownloads` command as the page shows it (D256).
#[derive(Debug, PartialEq, Eq)]
struct TaskView {
    /// Queued or running: the page follows it.
    running: bool,
    heading: String,
    /// Its progress or report, or why it is waiting.
    text: String,
    /// Items done and in all, while its message counts them.
    counts: Option<(usize, usize)>,
    percent: usize,
}

impl TaskView {
    fn of(command: &Command) -> Self {
        let total = command
            .body
            .get("items")
            .and_then(serde_json::Value::as_array)
            .map_or(0, Vec::len);
        let running = matches!(command.status, Status::Queued | Status::Started);
        let heading = match command.status {
            Status::Queued | Status::Started => format!("Removing {total} item(s)"),
            Status::Completed => "Cleanup finished".to_owned(),
            _ => "Cleanup stopped".to_owned(),
        };
        let message = command.message.clone().unwrap_or_default();
        let counts = running
            .then(|| cleanup::progress_counts(&message))
            .flatten();
        let text = match (command.status, message.is_empty()) {
            (Status::Queued, _) | (Status::Started, true) => "Waiting to start".to_owned(),
            (_, false) => message,
            (_, true) => command.exception.clone().unwrap_or_default(),
        };
        let percent = counts.map_or(0, |(done, all)| (done * 100).checked_div(all).unwrap_or(0));
        Self {
            running,
            heading,
            text,
            counts,
            percent,
        }
    }
}

/// The list area alone, for the page's script.
#[derive(Template)]
#[template(source = r#"{% include "activity_cleanup_list.html" %}"#, ext = "html")]
struct ListFragment {
    list: ListView,
}

/// The list area: what reading the clients and folders gave.
struct ListView {
    action: String,
    rows: Vec<CleanupRow>,
    /// Items the filter shows, on every page.
    count: usize,
    /// Their size.
    total: String,
    reasons: Vec<ReasonLink>,
    /// The filter's `reason=`, empty for all.
    reason: &'static str,
    pager: Pager,
    /// This page's boxes come checked.
    picked: bool,
    /// The page with its boxes checked, or unchecked when they are.
    pick_href: String,
    problems: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct CleanupQuery {
    removed: Option<usize>,
    failed: Option<usize>,
    skipped: Option<usize>,
    page: Option<usize>,
    reason: Option<String>,
    /// `page`: this page's items come picked.
    pick: Option<String>,
    /// `?list=1`: only the list area, for the page's script (D223).
    list: Option<String>,
    /// `?run=1`: the whole page with its list, for a browser without
    /// script.
    run: Option<String>,
    /// `?task=`: the `CleanUpDownloads` command to follow (D256).
    task: Option<i32>,
}

/// The list's link with the filter and `extra` parameters.
fn list_href(base: &str, reason: Option<CleanupReason>, extra: &str) -> String {
    let mut parameters: Vec<String> = Vec::new();
    if let Some(reason) = reason {
        parameters.push(format!("reason={}", reason_slug(reason)));
    }
    if !extra.is_empty() {
        parameters.push(extra.to_owned());
    }
    if parameters.is_empty() {
        base.to_owned()
    } else {
        format!("{base}?{}", parameters.join("&"))
    }
}

/// The link with `page=` last, for [`Pager`], which appends the number.
fn page_link(base: &str, reason: Option<CleanupReason>) -> String {
    list_href(base, reason, "page=")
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

/// `GET /activity/cleanup`: the page at once, its list fetched by its
/// script (`?list=1`), as reading every client and folder can take a while
/// (D223); `?run=1` reads it first, for a browser without script.
pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<CleanupQuery>,
    RawQuery(raw): RawQuery,
) -> Response {
    let base = format!("{}{PATH}", ui.url_base);
    let flag = |flag: &str| match raw.as_deref().filter(|raw| !raw.is_empty()) {
        Some(raw) => format!("{base}?{raw}&{flag}=1"),
        None => format!("{base}?{flag}=1"),
    };
    let (list_url, run_url) = (flag("list"), flag("run"));
    let task = match query.task {
        Some(id) => match denkeeper_db::commands::get(&ui.pool, id).await {
            Ok(command) => command
                .filter(|command| command.name == command_names::CLEAN_UP_DOWNLOADS)
                .map(|command| TaskView::of(&command)),
            Err(error) => return page_frame::server_error(&error),
        },
        None => None,
    };
    let wants = |flag: &Option<String>| flag.as_deref() == Some("1");
    let list = if task.is_none() && (wants(&query.list) || wants(&query.run)) {
        match cleanup::cleanup_list(&ui.pool).await {
            Ok(list) => Some(list_view(&base, &query, list)),
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        None
    };
    match list {
        Some(list) if wants(&query.list) => {
            page_frame::render(&ListFragment { list }, StatusCode::OK)
        }
        list => {
            let view = CleanupPage {
                frame: PageFrame::new(&ui, &viewer, "Cleanup", PATH),
                list,
                list_url,
                run_url,
                notice: notice(&query),
                task,
            };
            page_frame::render(&view, StatusCode::OK)
        }
    }
}

/// The list area for `query`'s filter, page and picking. On the page a
/// browser without script asked for with its list (`?run=1`), the filter,
/// pager and pick links carry `run=1` too, so each opens with its list;
/// the fragment's (`?list=1`) keep the plain address, whose script fetches
/// the list.
fn list_view(base: &str, query: &CleanupQuery, list: cleanup::CleanupList) -> ListView {
    let without_script = query.run.as_deref() == Some("1") && query.list.as_deref() != Some("1");
    let list_link = |reason: Option<CleanupReason>, extra: &str| {
        let extra = match (without_script, extra.is_empty()) {
            (false, _) => extra.to_owned(),
            (true, true) => "run=1".to_owned(),
            (true, false) => format!("run=1&{extra}"),
        };
        list_href(base, reason, &extra)
    };
    let reason = reason_named(query.reason.as_deref());
    let items = filtered(&list.items, reason);
    let pages = items.len().div_ceil(PAGE_SIZE).max(1);
    let page = query.page.unwrap_or(1).clamp(1, pages);
    let shown: Vec<&CleanupItem> = items
        .iter()
        .skip((page - 1) * PAGE_SIZE)
        .take(PAGE_SIZE)
        .copied()
        .collect();
    let picked = query.pick.as_deref() == Some("page");
    let here = |pick: bool| {
        let extra = match (page, pick) {
            (1, false) => String::new(),
            (1, true) => "pick=page".to_owned(),
            (page, false) => format!("page={page}"),
            (page, true) => format!("page={page}&pick=page"),
        };
        list_link(reason, &extra)
    };
    let mut reasons = vec![ReasonLink {
        label: "All",
        count: list.items.len(),
        href: list_link(None, ""),
        chosen: reason.is_none(),
    }];
    reasons.extend(REASONS.into_iter().filter_map(|each| {
        let count = list.items.iter().filter(|item| item.reason == each).count();
        (count > 0 || reason == Some(each)).then(|| ReasonLink {
            label: each.label(),
            count,
            href: list_link(Some(each), ""),
            chosen: reason == Some(each),
        })
    }));
    let to_i32 = |value: usize| i32::try_from(value).unwrap_or(i32::MAX);
    ListView {
        action: base.to_owned(),
        rows: shown.iter().map(|item| row(item)).collect(),
        count: items.len(),
        total: total_size(&items),
        reasons,
        reason: reason.map_or("", reason_slug),
        pager: Pager {
            page: to_i32(page),
            pages: to_i32(pages),
            total: to_i32(items.len()),
            link: if without_script {
                list_link(reason, "page=")
            } else {
                page_link(base, reason)
            },
        },
        picked,
        pick_href: here(!picked),
        problems: list.problems,
    }
}

/// What a posted form asks for.
#[derive(Debug, Default, PartialEq, Eq)]
struct Posted {
    /// The `item` values.
    keys: Vec<String>,
    /// `confirm=yes`.
    confirmed: bool,
    /// `all=yes`: every item the filter shows (Clean All).
    all: bool,
    /// The filter's `reason=`, for Clean All.
    reason: Option<String>,
}

fn posted(body: &[u8]) -> Posted {
    let mut form = Posted::default();
    for (name, value) in form_urlencoded::parse(body) {
        match name.as_ref() {
            "item" => form.keys.push(value.into_owned()),
            "confirm" => form.confirmed = value == "yes",
            "all" => form.all = value == "yes",
            "reason" if !value.is_empty() => form.reason = Some(value.into_owned()),
            _ => {}
        }
    }
    form
}

#[derive(Template)]
#[template(path = "activity_cleanup_confirm.html")]
struct ConfirmPage {
    frame: PageFrame,
    action: String,
    /// The first [`CONFIRM_ROWS`] of them, to look at.
    rows: Vec<CleanupRow>,
    /// Every item that goes, as the removal's form carries them.
    keys: Vec<String>,
    /// How many aren't among `rows`.
    more: usize,
    total: String,
}

/// `POST /activity/cleanup/confirm`: the picked items still on the list,
/// or with `all=yes` every item the filter shows, for a last look. The
/// confirmation names each item, so the removal takes exactly those even
/// if the list changes meanwhile.
pub async fn confirm(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    let form = posted(&body);
    let back = format!("{}{PATH}", ui.url_base);
    if form.keys.is_empty() && !form.all {
        return Redirect::to(&back).into_response();
    }
    let list = match cleanup::cleanup_list(&ui.pool).await {
        Ok(list) => list,
        Err(error) => return page_frame::server_error(&error),
    };
    let reason = reason_named(form.reason.as_deref());
    let keys: std::collections::HashSet<&str> = form.keys.iter().map(String::as_str).collect();
    let chosen: Vec<&CleanupItem> = filtered(&list.items, if form.all { reason } else { None })
        .into_iter()
        .filter(|item| form.all || keys.contains(item.key().as_str()))
        .collect();
    if chosen.is_empty() {
        return Redirect::to(&back).into_response();
    }
    let page = ConfirmPage {
        frame: PageFrame::new(&ui, &viewer, "Cleanup", PATH),
        action: back,
        rows: chosen
            .iter()
            .take(CONFIRM_ROWS)
            .map(|item| row(item))
            .collect(),
        keys: chosen.iter().map(|item| item.key()).collect(),
        more: chosen.len().saturating_sub(CONFIRM_ROWS),
        total: total_size(&chosen),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /activity/cleanup/remove`: removes the confirmed items, then back
/// to the list with what happened. More than [`IN_PLACE_MOST`] are queued
/// as `CleanUpDownloads` instead, and the page follows it (D256).
pub async fn remove(State(ui): State<UiState>, body: Bytes) -> Response {
    let form = posted(&body);
    if !form.confirmed {
        return (StatusCode::BAD_REQUEST, "Removal wasn't confirmed").into_response();
    }
    if form.keys.len() > IN_PLACE_MOST {
        let command = crate::command_queue::queued(
            command_names::CLEAN_UP_DOWNLOADS,
            cleanup::clean_up_body(&form.keys),
        );
        return match denkeeper_db::commands::push(&ui.pool, &command).await {
            Ok(pushed) => Redirect::to(&format!(
                "{}{PATH}?task={}",
                ui.url_base,
                pushed.command().id
            ))
            .into_response(),
            Err(error) => page_frame::server_error(&error),
        };
    }
    match cleanup::remove_items(&ui.pool, &form.keys).await {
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
        let form = posted(b"item=d%3A1%3AABC&item=l%3A1%3A%2Fd%2Fx&confirm=yes");
        assert_eq!(form.keys, ["d:1:ABC", "l:1:/d/x"]);
        assert!(form.confirmed, "confirm=yes confirms");
        assert!(!posted(b"item=d%3A1%3AABC").confirmed, "nothing else does");
        let all = posted(b"all=yes&reason=leftover");
        assert!(all.all && all.keys.is_empty(), "{all:?}");
        assert_eq!(all.reason.as_deref(), Some("leftover"));
        assert_eq!(
            posted(b"all=yes&reason=").reason,
            None,
            "an empty filter is all"
        );
    }

    #[test]
    fn reasons_are_named_both_ways() {
        for reason in REASONS {
            assert_eq!(
                reason_named(Some(reason_slug(reason))),
                Some(reason),
                "{reason:?}"
            );
        }
        assert_eq!(
            reason_named(Some("NEVERIMPORTED")),
            Some(CleanupReason::NeverImported)
        );
        assert_eq!(
            reason_named(Some("nonsense")),
            None,
            "an unknown name shows all"
        );
        assert_eq!(reason_named(None), None);
    }

    #[test]
    fn list_links_carry_the_filter_then_the_page() {
        let base = "/activity/cleanup";
        assert_eq!(list_href(base, None, ""), base);
        assert_eq!(list_href(base, None, "page=2"), "/activity/cleanup?page=2");
        assert_eq!(
            list_href(base, Some(CleanupReason::Leftover), "page=2&pick=page"),
            "/activity/cleanup?reason=leftover&page=2&pick=page"
        );
        assert_eq!(
            page_link(base, Some(CleanupReason::Superseded)),
            "/activity/cleanup?reason=superseded&page="
        );
    }

    #[test]
    fn the_notice_says_what_happened() {
        assert_eq!(notice(&CleanupQuery::default()), None);
        let query = CleanupQuery {
            removed: Some(2),
            failed: Some(1),
            skipped: Some(0),
            ..CleanupQuery::default()
        };
        assert_eq!(
            notice(&query).as_deref(),
            Some("2 item(s) removed. 1 couldn't be removed; the log says why.")
        );
    }
}
