//! Settings > Profiles > Music > Metadata Profiles (D177): which albums
//! an artist gets, by primary and secondary type and release status,
//! through Lidarr's `/api/v1/metadataprofile`. Lidarr's None profile is
//! listed but not edited. Upstream: `frontend/src/Settings/Profiles/Metadata`.

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::profile_pages::NoticeQuery;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PAGE: &str = "/settings/music/profiles/metadata";

/// The three lists of a metadata profile: the resource's field, the
/// field naming the kind in each item, the form's input prefix and the
/// label shown.
const LISTS: [(&str, &str, &str, &str); 3] = [
    ("primaryAlbumTypes", "albumType", "primary", "Primary Types"),
    (
        "secondaryAlbumTypes",
        "albumType",
        "secondary",
        "Secondary Types",
    ),
    (
        "releaseStatuses",
        "releaseStatus",
        "status",
        "Release Statuses",
    ),
];

fn notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "saved" => Some("Metadata profile saved."),
        "deleted" => Some("Metadata profile deleted."),
        _ => None,
    }
}

/// The names `list` allows, in the profile's order.
fn allowed(profile: &Value, list: &str, kind: &str) -> Vec<String> {
    profile[list]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|item| item["allowed"] == true)
        .filter_map(|item| item[kind]["name"].as_str().map(str::to_owned))
        .collect()
}

#[derive(Template)]
#[template(path = "settings_metadata_profiles.html")]
struct MetadataProfilesPage {
    frame: PageFrame,
    here: String,
    notice: Option<&'static str>,
    error: Option<String>,
    rows: Vec<MetadataRow>,
}

struct MetadataRow {
    id: i64,
    name: String,
    /// Lidarr's None profile: no albums, not edited or deleted.
    none: bool,
    /// Allowed names per list, in [`LISTS`]' order.
    allowed: Vec<Vec<String>>,
}

async fn list_page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&'static str>,
    error: Option<String>,
) -> Response {
    let profiles: Vec<Value> = match ui.api().get("/api/v1/metadataprofile").await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = profiles
        .iter()
        .map(|profile| MetadataRow {
            id: profile["id"].as_i64().unwrap_or_default(),
            name: profile["name"].as_str().unwrap_or_default().to_owned(),
            none: profile["name"] == "None",
            allowed: LISTS
                .iter()
                .map(|(list, kind, _, _)| allowed(profile, list, kind))
                .collect(),
        })
        .collect();
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = MetadataProfilesPage {
        frame: PageFrame::new(ui, viewer, "Metadata Profiles", PAGE)
            .with_tabs(SettingsTabs::Profiles, Tab::Music),
        here: format!("{}{PAGE}", ui.url_base),
        notice,
        error,
        rows,
    };
    page_frame::render(&page, status)
}

/// `GET /settings/music/profiles/metadata`.
pub async fn metadata_profiles(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    list_page(&ui, &viewer, notice(query.notice.as_deref()), None).await
}

#[derive(Template)]
#[template(path = "settings_metadata_profile_form.html")]
struct MetadataFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    name: String,
    groups: Vec<KindGroup>,
    errors: Vec<String>,
}

struct KindGroup {
    label: &'static str,
    /// (input name, kind name, allowed).
    kinds: Vec<(String, String, bool)>,
}

fn form_page(ui: &UiState, viewer: &Viewer, profile: &Value, errors: Vec<String>) -> Response {
    let id = profile["id"].as_i64().unwrap_or_default();
    let groups = LISTS
        .iter()
        .map(|(list, kind, prefix, label)| KindGroup {
            label,
            kinds: profile[*list]
                .as_array()
                .into_iter()
                .flatten()
                .map(|item| {
                    (
                        format!(
                            "{prefix}.{}",
                            item[*kind]["id"].as_i64().unwrap_or_default()
                        ),
                        item[*kind]["name"].as_str().unwrap_or_default().to_owned(),
                        item["allowed"] == true,
                    )
                })
                .collect(),
        })
        .collect();
    let path = if id > 0 {
        format!("{PAGE}/{id}")
    } else {
        format!("{PAGE}/new")
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = MetadataFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Metadata Profile"
            } else {
                "Add Metadata Profile"
            },
            &path,
        ),
        back: format!("{}{PAGE}", ui.url_base),
        action: format!("{}{PAGE}/save", ui.url_base),
        id,
        name: profile["name"].as_str().unwrap_or_default().to_owned(),
        groups,
        errors,
    };
    page_frame::render(&page, status)
}

/// `GET /settings/music/profiles/metadata/new`: from Lidarr's schema.
pub async fn new_metadata_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    match ui
        .api()
        .get::<Value>("/api/v1/metadataprofile/schema")
        .await
    {
        Ok(schema) => form_page(&ui, &viewer, &schema, Vec::new()),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `GET /settings/music/profiles/metadata/{id}`.
pub async fn edit_metadata_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .get::<Value>(&format!("/api/v1/metadataprofile/{id}"))
        .await
    {
        Ok(profile) => form_page(&ui, &viewer, &profile, Vec::new()),
        Err(ApiCallError::NotFound) => other_pages::not_found_page(&ui, &viewer, PAGE),
        Err(error) => page_frame::server_error(&error),
    }
}

/// Writes the posted name and checkboxes into `profile`.
fn apply(profile: &mut Value, posted: &[(String, String)]) {
    let get = |name: &str| {
        posted
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    };
    profile["name"] = json!(get("name").unwrap_or_default().trim());
    for (list, kind, prefix, _) in LISTS {
        for item in profile[list].as_array_mut().into_iter().flatten() {
            let input = format!("{prefix}.{}", item[kind]["id"].as_i64().unwrap_or_default());
            item["allowed"] = json!(get(&input).is_some());
        }
    }
}

/// `POST /settings/music/profiles/metadata/save`: `PUT` with an `id`,
/// `POST` without.
pub async fn save_metadata_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(posted): Form<Vec<(String, String)>>,
) -> Response {
    let id: i64 = posted
        .iter()
        .find(|(key, _)| key == "id")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or_default();
    let base = if id > 0 {
        ui.api()
            .get::<Value>(&format!("/api/v1/metadataprofile/{id}"))
            .await
    } else {
        ui.api()
            .get::<Value>("/api/v1/metadataprofile/schema")
            .await
    };
    let mut profile = match base {
        Ok(profile) => profile,
        Err(ApiCallError::NotFound) => return other_pages::not_found_page(&ui, &viewer, PAGE),
        Err(error) => return page_frame::server_error(&error),
    };
    apply(&mut profile, &posted);
    let (method, path) = if id > 0 {
        (Method::PUT, format!("/api/v1/metadataprofile/{id}"))
    } else {
        (Method::POST, "/api/v1/metadataprofile".to_owned())
    };
    match ui
        .api()
        .send(method, &path, Some(&profile), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{PAGE}?notice=saved", ui.url_base)).into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form_page(&ui, &viewer, &profile, messages)
        }
        Err(error) => form_page(&ui, &viewer, &profile, vec![error.summary()]),
    }
}

/// `POST /settings/music/profiles/metadata/{id}/delete`: a profile in
/// use stays, with Lidarr's message.
pub async fn delete_metadata_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .send(
            Method::DELETE,
            &format!("/api/v1/metadataprofile/{id}"),
            None,
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{PAGE}?notice=deleted", ui.url_base)).into_response(),
        Err(error) => list_page(&ui, &viewer, None, Some(error.summary())).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_form_sets_the_name_and_each_kind() {
        let mut profile = json!({
            "name": "Old",
            "primaryAlbumTypes": [{"albumType": {"id": 0, "name": "Album"}, "allowed": false},
                                  {"albumType": {"id": 1, "name": "EP"}, "allowed": true}],
            "secondaryAlbumTypes": [{"albumType": {"id": 0, "name": "Studio"}, "allowed": false}],
            "releaseStatuses": [{"releaseStatus": {"id": 0, "name": "Official"}, "allowed": false}],
        });
        let posted: Vec<(String, String)> =
            [("name", " New "), ("primary.0", "on"), ("status.0", "on")]
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
        apply(&mut profile, &posted);
        assert_eq!(profile["name"], "New");
        assert_eq!(
            allowed(&profile, "primaryAlbumTypes", "albumType"),
            ["Album"]
        );
        assert!(
            allowed(&profile, "secondaryAlbumTypes", "albumType").is_empty(),
            "a kind with no box ticked allows nothing"
        );
        assert_eq!(
            allowed(&profile, "releaseStatuses", "releaseStatus"),
            ["Official"]
        );
    }
}
