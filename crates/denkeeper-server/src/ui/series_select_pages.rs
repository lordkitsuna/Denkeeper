//! Select mode on the series index (upstream's `SeriesIndexSelectFooter`
//! and its modals; D116): the checked series go to `POST /series/select`
//! with an action, which shows that action's options; `POST
//! /series/select/apply` carries them out through the API (`/series/editor`
//! for Edit, Set Tags and Delete, `/seasonpass` for Update Monitoring, the
//! `RenameSeries` command for Rename Files).

use std::collections::HashSet;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, posted, tag_ids_for};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// The footer's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Edit,
    Rename,
    Tags,
    Monitoring,
    Delete,
}

impl Action {
    fn read(text: &str) -> Option<Self> {
        Some(match text {
            "edit" => Self::Edit,
            "rename" => Self::Rename,
            "tags" => Self::Tags,
            "monitoring" => Self::Monitoring,
            "delete" => Self::Delete,
            _ => return None,
        })
    }

    fn key(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Rename => "rename",
            Self::Tags => "tags",
            Self::Monitoring => "monitoring",
            Self::Delete => "delete",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Edit => "Edit Selected Series",
            Self::Rename => "Rename Files",
            Self::Tags => "Set Tags",
            Self::Monitoring => "Update Monitoring",
            Self::Delete => "Delete Selected Series",
        }
    }
}

/// Upstream's `MonitorTypes` as its monitoring menu names them.
const MONITOR_CHOICES: [(&str, &str); 12] = [
    ("all", "All Episodes"),
    ("future", "Future Episodes"),
    ("missing", "Missing Episodes"),
    ("existing", "Existing Episodes"),
    ("recent", "Recent Episodes"),
    ("pilot", "Pilot Episode"),
    ("firstSeason", "First Season"),
    ("lastSeason", "Last Season"),
    ("monitorSpecials", "Monitor Specials"),
    ("unmonitorSpecials", "Unmonitor Specials"),
    ("none", "None"),
    ("skip", "No Change"),
];

#[derive(Template)]
#[template(path = "series_select.html")]
struct SelectPage {
    frame: PageFrame,
    back: String,
    apply: String,
    action: &'static str,
    /// The chosen series: (id, title).
    series: Vec<(i32, String)>,
    profiles: Vec<(i32, String)>,
    root_folders: Vec<String>,
    monitor_choices: &'static [(&'static str, &'static str)],
    /// Rename's preview (D191): what each file becomes.
    renames: Vec<RenameRow>,
    errors: Vec<String>,
}

/// One file a rename would move: its item, its name now and after.
pub(crate) struct RenameRow {
    pub title: String,
    pub existing: String,
    pub new: String,
}

/// Rename's preview for the chosen items (D191; Radarr #5566): each
/// one's planned renames from `{api}?{key}={id}` (`/api/v5/rename` with
/// `seriesId`, `/api/v3/rename` with `movieId`), in the items' order.
///
/// # Errors
/// A preview the API refuses.
pub(crate) async fn rename_previews(
    ui: &UiState,
    api: &str,
    key: &str,
    items: &[(i32, String)],
) -> Result<Vec<RenameRow>, crate::ui::api_client::ApiCallError> {
    let mut rows = Vec::new();
    for (id, title) in items {
        let planned: Vec<serde_json::Value> = ui.api().get(&format!("{api}?{key}={id}")).await?;
        rows.extend(planned.into_iter().map(|rename| {
            RenameRow {
                title: title.clone(),
                existing: rename["existingPath"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                new: rename["newPath"].as_str().unwrap_or_default().to_owned(),
            }
        }));
    }
    Ok(rows)
}

/// The checked ids, in the order posted, without repeats.
fn chosen_ids(posted: &[(String, String)]) -> Vec<i32> {
    let mut seen = HashSet::new();
    posted
        .iter()
        .filter(|(key, _)| key == "ids")
        .filter_map(|(_, value)| value.parse().ok())
        .filter(|id| seen.insert(*id))
        .collect()
}

fn back_to_index(ui: &UiState, notice: &str) -> Response {
    Redirect::to(&format!("{}/series?select=1&notice={notice}", ui.url_base)).into_response()
}

async fn options_page(
    ui: &UiState,
    viewer: &Viewer,
    action: Action,
    ids: &[i32],
    errors: Vec<String>,
) -> Response {
    let wanted: HashSet<i32> = ids.iter().copied().collect();
    let series: Vec<(i32, String)> = match crate::api::series_resources(&ui.pool, None).await {
        Ok(all) => all
            .into_iter()
            .filter(|series| wanted.contains(&series.id))
            .map(|series| (series.id, series.title))
            .collect(),
        Err(error) => return page_frame::server_error(&format!("{error:?}")),
    };
    let profiles = match denkeeper_db::profiles::quality_profiles(&ui.pool).await {
        Ok(profiles) => profiles
            .into_iter()
            .map(|profile| (profile.id, profile.name))
            .collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let root_folders = match denkeeper_db::library::root_folders(&ui.pool).await {
        Ok(folders) => folders.into_iter().map(|folder| folder.path).collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let renames = if action == Action::Rename {
        match rename_previews(ui, "/api/v5/rename", "seriesId", &series).await {
            Ok(renames) => renames,
            Err(error) => return page_frame::server_error(&error.summary()),
        }
    } else {
        Vec::new()
    };
    let page = SelectPage {
        frame: PageFrame::new(ui, viewer, action.title(), "/series"),
        back: format!("{}/series?select=1", ui.url_base),
        apply: format!("{}/series/select/apply", ui.url_base),
        action: action.key(),
        series,
        profiles,
        root_folders,
        monitor_choices: &MONITOR_CHOICES,
        renames,
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

/// `POST /series/select`: the footer's button with the checked series;
/// the action's options (nothing checked goes back with a notice).
pub async fn choose(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let ids = chosen_ids(&posted);
    let Some(action) = field(&posted, "action").and_then(Action::read) else {
        return (StatusCode::BAD_REQUEST, "Unknown action").into_response();
    };
    if ids.is_empty() {
        return back_to_index(&ui, "noneSelected");
    }
    options_page(&ui, &viewer, action, &ids, Vec::new()).await
}

/// `GET` of the select pages, as a reload after an action asks: back to
/// the list in select mode rather than a 405.
pub async fn reopen(State(ui): State<UiState>) -> Response {
    Redirect::to(&format!("{}/series?select=1", ui.url_base)).into_response()
}

/// A select's value unless it is "no change" (empty).
fn changed<'a>(posted: &'a [(String, String)], name: &str) -> Option<&'a str> {
    field(posted, name).filter(|value| !value.is_empty())
}

/// `PUT /api/v5/series/editor`'s body for Edit: only what was changed.
fn edit_body(ids: &[i32], posted: &[(String, String)]) -> Value {
    let mut body = json!({"seriesIds": ids});
    if let Some(monitored) = changed(posted, "monitored") {
        body["monitored"] = json!(monitored == "true");
    }
    if let Some(items) = changed(posted, "monitorNewItems") {
        body["monitorNewItems"] = json!(items);
    }
    if let Some(profile) = changed(posted, "qualityProfileId").and_then(|v| v.parse::<i32>().ok()) {
        body["qualityProfileId"] = json!(profile);
    }
    if let Some(kind) = changed(posted, "seriesType") {
        body["seriesType"] = json!(kind);
    }
    if let Some(folder) = changed(posted, "seasonFolder") {
        body["seasonFolder"] = json!(folder == "true");
    }
    if let Some(root) = changed(posted, "rootFolderPath") {
        body["rootFolderPath"] = json!(root);
        body["moveFiles"] = json!(field(posted, "moveFiles") == Some("on"));
    }
    body
}

/// `POST /series/select/apply`: carries out the action on `ids`, then back
/// to the index (still selecting) with a notice.
pub async fn apply(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let ids = chosen_ids(&posted);
    let Some(action) = field(&posted, "action").and_then(Action::read) else {
        return (StatusCode::BAD_REQUEST, "Unknown action").into_response();
    };
    if ids.is_empty() {
        return back_to_index(&ui, "noneSelected");
    }
    let api = ui.api();
    let (method, path, request, notice) = match action {
        Action::Edit => (
            Method::PUT,
            "/api/v5/series/editor",
            edit_body(&ids, &posted),
            "edited",
        ),
        Action::Tags => {
            let mode = field(&posted, "applyTags")
                .filter(|mode| matches!(*mode, "add" | "remove" | "replace"))
                .unwrap_or("add");
            let text = field(&posted, "tags").unwrap_or_default();
            let tags = if mode == "remove" {
                // Removing names only tags that exist; don't create any.
                let known = match denkeeper_db::library::tags(&ui.pool).await {
                    Ok(known) => known,
                    Err(error) => return page_frame::server_error(&error),
                };
                text.split(',')
                    .map(str::trim)
                    .filter_map(|label| {
                        known
                            .iter()
                            .find(|tag| tag.label.eq_ignore_ascii_case(label))
                            .map(|tag| json!(tag.id))
                    })
                    .collect()
            } else {
                match tag_ids_for(&ui, &client, text).await {
                    Ok(tags) => tags,
                    Err(errors) => {
                        return options_page(&ui, &viewer, action, &ids, errors).await;
                    }
                }
            };
            (
                Method::PUT,
                "/api/v5/series/editor",
                json!({"seriesIds": ids, "tags": tags, "applyTags": mode}),
                "tagged",
            )
        }
        Action::Monitoring => {
            let monitor = field(&posted, "monitor")
                .filter(|monitor| MONITOR_CHOICES.iter().any(|(key, _)| key == monitor))
                .unwrap_or("skip");
            let series: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
            (
                Method::POST,
                "/api/v5/seasonpass",
                json!({"series": series, "monitoringOptions": {"monitor": monitor}}),
                "monitoring",
            )
        }
        Action::Rename => (
            Method::POST,
            "/api/v5/command",
            json!({"name": "RenameSeries", "seriesIds": ids}),
            "renaming",
        ),
        Action::Delete => (
            Method::DELETE,
            "/api/v5/series/editor",
            json!({
                "seriesIds": ids,
                "deleteFiles": field(&posted, "deleteFiles") == Some("on"),
                "addImportListExclusion": field(&posted, "addImportListExclusion") == Some("on"),
            }),
            "deleted",
        ),
    };
    match api.send(method, path, Some(&request), Some(&client)).await {
        Ok(_) => back_to_index(&ui, notice),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            options_page(&ui, &viewer, action, &ids, messages).await
        }
        Err(error) => options_page(&ui, &viewer, action, &ids, vec![error.summary()]).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn edit_sends_only_what_changed() {
        let posted = form(&[
            ("ids", "3"),
            ("ids", "1"),
            ("ids", "3"),
            ("monitored", ""),
            ("qualityProfileId", "4"),
            ("seasonFolder", "false"),
            ("rootFolderPath", "/tv"),
            ("moveFiles", "on"),
        ]);
        let ids = chosen_ids(&posted);
        assert_eq!(ids, [3, 1]);
        assert_eq!(
            edit_body(&ids, &posted),
            json!({"seriesIds": [3, 1], "qualityProfileId": 4, "seasonFolder": false,
                   "rootFolderPath": "/tv", "moveFiles": true})
        );
    }
}
