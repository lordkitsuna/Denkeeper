//! Release profiles on `/settings/profiles` (D40), through
//! `/api/v5/releaseprofile`, `/api/v5/indexer` and `/api/v5/tag`.
//! Upstream: `frontend/src/Settings/Profiles/Release`. Terms are one per
//! line; tags are typed as labels, as on the delay profile form. The
//! movies' (D105) are Radarr's on `/settings/movies/profiles` through
//! `/api/v3/releaseprofile`: one indexer, no air date rules, no excluded
//! tags. Both pick from the one indexer list until 17f. The music's (D177)
//! are Lidarr's on `/settings/music/profiles` through `/api/v1`: the
//! movies' form without a name, any indexer until music has its own.

use std::collections::HashMap;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{tag_ids_for, tag_labels};
use crate::ui::form::{field, number, posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::profile_pages::{Library, MOVIES, MUSIC, SHOWS};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One row of the profiles page's release table.
pub struct ReleaseRow {
    pub id: i64,
    pub name: String,
    pub enabled: bool,
    pub required: Vec<String>,
    pub ignored: Vec<String>,
    pub indexers: String,
    pub tags: Vec<String>,
    pub excluded_tags: Vec<String>,
}

fn strings(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}

fn ids(value: &Value) -> Vec<i64> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect()
}

fn labels_of(value: &Value, labels: &HashMap<i64, String>) -> Vec<String> {
    ids(value)
        .into_iter()
        .map(|tag| labels.get(&tag).cloned().unwrap_or_else(|| tag.to_string()))
        .collect()
}

/// The indexers a profile may name; none for music until its indexers
/// (19f), so a music profile takes any.
async fn indexer_names(
    ui: &UiState,
    library: &Library,
) -> Result<Vec<(i64, String)>, ApiCallError> {
    if library.music() {
        return Ok(Vec::new());
    }
    let indexers: Vec<Value> = ui.api().get("/api/v5/indexer").await?;
    Ok(indexers
        .iter()
        .map(|indexer| {
            (
                indexer["id"].as_i64().unwrap_or_default(),
                indexer["name"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

/// A profile's indexers: the shows' list them, the movies' name one (0
/// for any).
fn chosen_indexers(profile: &Value) -> Vec<i64> {
    match profile["indexerId"].as_i64() {
        Some(0) => Vec::new(),
        Some(id) => vec![id],
        None => ids(&profile["indexerIds"]),
    }
}

/// The rows for the profiles page, by id.
///
/// # Errors
/// The API's answer.
pub async fn release_rows(
    ui: &UiState,
    library: &Library,
) -> Result<Vec<ReleaseRow>, ApiCallError> {
    let profiles: Vec<Value> = ui
        .api()
        .get(&format!("{}/releaseprofile", library.api))
        .await?;
    let labels = tag_labels(ui).await?;
    let indexers = indexer_names(ui, library).await?;
    Ok(profiles
        .iter()
        .map(|profile| {
            let chosen = chosen_indexers(profile);
            ReleaseRow {
                id: profile["id"].as_i64().unwrap_or_default(),
                name: profile["name"].as_str().unwrap_or_default().to_owned(),
                enabled: profile["enabled"] == true,
                required: strings(&profile["required"]),
                ignored: strings(&profile["ignored"]),
                indexers: if chosen.is_empty() {
                    String::new()
                } else {
                    chosen
                        .iter()
                        .map(|id| {
                            indexers
                                .iter()
                                .find(|(known, _)| known == id)
                                .map_or_else(|| format!("#{id}"), |(_, name)| name.clone())
                        })
                        .collect::<Vec<_>>()
                        .join(", ")
                },
                tags: labels_of(&profile["tags"], &labels),
                excluded_tags: labels_of(&profile["excludedTags"], &labels),
            }
        })
        .collect())
}

// ---- Form ----

pub struct IndexerChoice {
    pub id: i64,
    pub name: String,
    pub chosen: bool,
}

#[derive(Template)]
#[template(path = "settings_release_profile_form.html")]
struct ReleaseFormPage {
    frame: PageFrame,
    /// The shows' form; the movies' has one indexer and no air date or
    /// season pack rules or excluded tags.
    shows: bool,
    /// Lidarr's profiles have no name.
    named: bool,
    back: String,
    action: String,
    id: i64,
    name: String,
    enabled: bool,
    required: String,
    ignored: String,
    air_date_restriction: bool,
    air_date_grace_period: i64,
    allow_season_pack: bool,
    indexers: Vec<IndexerChoice>,
    tags: String,
    excluded_tags: String,
    errors: Vec<String>,
}

fn blank_profile() -> Value {
    json!({
        "id": 0,
        "name": null,
        "enabled": true,
        "required": [],
        "ignored": [],
        "airDateRestriction": false,
        "airDateGracePeriod": 0,
        "allowSeasonPackWithoutAllEpisodesAired": false,
        "indexerIds": [],
        "tags": [],
        "excludedTags": []
    })
}

/// The tag fields as typed (on a failed save) or from the profile.
struct TagText {
    tags: String,
    excluded: String,
}

async fn form(
    ui: &UiState,
    viewer: &Viewer,
    library: &Library,
    profile: &Value,
    tags: TagText,
    errors: Vec<String>,
) -> Response {
    let id = profile["id"].as_i64().unwrap_or_default();
    let path = if id > 0 {
        format!("{}/release/{id}", library.profiles)
    } else {
        format!("{}/release/new", library.profiles)
    };
    let chosen = chosen_indexers(profile);
    let indexers = match indexer_names(ui, library).await {
        Ok(indexers) => indexers,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = ReleaseFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Release Profile"
            } else {
                "Add Release Profile"
            },
            &path,
        ),
        shows: library.shows(),
        named: !library.music(),
        back: format!("{}{}", ui.url_base, library.profiles),
        action: format!("{}{}/release/save", ui.url_base, library.profiles),
        id,
        name: profile["name"].as_str().unwrap_or_default().to_owned(),
        enabled: profile["enabled"] == true,
        required: strings(&profile["required"]).join("\n"),
        ignored: strings(&profile["ignored"]).join("\n"),
        air_date_restriction: profile["airDateRestriction"] == true,
        air_date_grace_period: profile["airDateGracePeriod"].as_i64().unwrap_or_default(),
        allow_season_pack: profile["allowSeasonPackWithoutAllEpisodesAired"] == true,
        indexers: indexers
            .into_iter()
            .map(|(id, name)| IndexerChoice {
                id,
                name,
                chosen: chosen.contains(&id),
            })
            .collect(),
        tags: tags.tags,
        excluded_tags: tags.excluded,
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

async fn new_in(ui: &UiState, viewer: &Viewer, library: &Library) -> Response {
    let tags = TagText {
        tags: String::new(),
        excluded: String::new(),
    };
    let mut blank = blank_profile();
    if !library.shows() {
        blank = json!({"id": 0, "name": null, "enabled": true, "required": [], "ignored": [],
            "indexerId": 0, "tags": []});
    }
    form(ui, viewer, library, &blank, tags, Vec::new()).await
}

pub async fn new_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_in(&ui, &viewer, &SHOWS).await
}

pub async fn new_movie_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_in(&ui, &viewer, &MOVIES).await
}

/// `GET /settings/music/profiles/release/new`.
pub async fn new_music_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_in(&ui, &viewer, &MUSIC).await
}

pub async fn edit_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &SHOWS, id).await
}

pub async fn edit_movie_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MOVIES, id).await
}

/// `GET /settings/music/profiles/release/{id}`.
pub async fn edit_music_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MUSIC, id).await
}

async fn edit_in(ui: &UiState, viewer: &Viewer, library: &Library, id: i32) -> Response {
    let profile = match ui
        .api()
        .get::<Value>(&format!("{}/releaseprofile/{id}", library.api))
        .await
    {
        Ok(profile) => profile,
        Err(ApiCallError::NotFound) => {
            return other_pages::not_found_page(ui, viewer, library.profiles);
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let labels = match tag_labels(ui).await {
        Ok(labels) => labels,
        Err(error) => return page_frame::server_error(&error),
    };
    let tags = TagText {
        tags: labels_of(&profile["tags"], &labels).join(", "),
        excluded: labels_of(&profile["excludedTags"], &labels).join(", "),
    };
    form(ui, viewer, library, &profile, tags, Vec::new()).await
}

/// One term per line, blank lines dropped.
fn lines(posted: &[(String, String)], name: &str) -> Vec<String> {
    field(posted, name)
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// `POST /settings/profiles/release/save`.
pub async fn save_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &SHOWS, &body).await
}

/// `POST /settings/movies/profiles/release/save`.
pub async fn save_movie_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &MOVIES, &body).await
}

/// `POST /settings/music/profiles/release/save`.
pub async fn save_music_release_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &MUSIC, &body).await
}

async fn save_in(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    library: &Library,
    body: &Bytes,
) -> Response {
    let posted = posted(body);
    let id = number(&posted, "id");
    let name = field(&posted, "name").map(str::trim).unwrap_or_default();
    let indexer_ids: Vec<i64> = posted
        .iter()
        .filter(|(key, _)| key == "indexerIds")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    let mut profile = json!({
        "id": id,
        "name": if name.is_empty() { Value::Null } else { json!(name) },
        "enabled": field(&posted, "enabled").is_some(),
        "required": lines(&posted, "required"),
        "ignored": lines(&posted, "ignored"),
        "airDateRestriction": field(&posted, "airDateRestriction").is_some(),
        "airDateGracePeriod": number(&posted, "airDateGracePeriod"),
        "allowSeasonPackWithoutAllEpisodesAired": field(&posted, "allowSeasonPack").is_some(),
        "indexerIds": indexer_ids,
        "tags": [],
        "excludedTags": []
    });
    if !library.shows() {
        profile = json!({
            "id": id,
            "name": profile["name"],
            "enabled": profile["enabled"],
            "required": profile["required"],
            "ignored": profile["ignored"],
            "indexerId": number(&posted, "indexerId"),
            "tags": []
        });
    }
    let typed = TagText {
        tags: field(&posted, "tags").unwrap_or_default().to_owned(),
        excluded: field(&posted, "excludedTags")
            .unwrap_or_default()
            .to_owned(),
    };
    let tag_ids = match tag_ids_for(ui, client, &typed.tags).await {
        Ok(ids) => ids,
        Err(messages) => return form(ui, viewer, library, &profile, typed, messages).await,
    };
    profile["tags"] = Value::Array(tag_ids);
    if library.shows() {
        let excluded_ids = match tag_ids_for(ui, client, &typed.excluded).await {
            Ok(ids) => ids,
            Err(messages) => return form(ui, viewer, library, &profile, typed, messages).await,
        };
        profile["excludedTags"] = Value::Array(excluded_ids);
    }
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{}/releaseprofile/{id}", library.api))
    } else {
        (Method::POST, format!("{}/releaseprofile", library.api))
    };
    match ui
        .api()
        .send(method, &path, Some(&profile), Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{}?notice=saved", ui.url_base, library.profiles))
            .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form(ui, viewer, library, &profile, typed, messages).await
        }
        Err(error) => form(ui, viewer, library, &profile, typed, vec![error.summary()]).await,
    }
}

async fn delete_in(ui: &UiState, client: &ClientInfo, library: &Library, id: i32) -> Response {
    let path = format!("{}/releaseprofile/{id}", library.api);
    let notice = match ui
        .api()
        .send(Method::DELETE, &path, None, Some(client))
        .await
    {
        Ok(_) => "deleted",
        Err(_) => "notdeleted",
    };
    Redirect::to(&format!(
        "{}{}?notice={notice}",
        ui.url_base, library.profiles
    ))
    .into_response()
}

/// `POST /settings/profiles/release/{id}/delete`.
pub async fn delete_release_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &SHOWS, id).await
}

/// `POST /settings/movies/profiles/release/{id}/delete`.
pub async fn delete_movie_release_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MOVIES, id).await
}

/// `POST /settings/music/profiles/release/{id}/delete`.
pub async fn delete_music_release_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MUSIC, id).await
}
