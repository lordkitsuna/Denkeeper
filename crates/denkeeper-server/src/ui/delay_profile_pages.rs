//! Delay profiles on `/settings/profiles` (D38), through
//! `/api/v5/delayprofile` and `/api/v5/tag`, and the movies' on
//! `/settings/movies/profiles` through `/api/v3/delayprofile` (D105), and
//! the music's on `/settings/music/profiles` through Lidarr's (D177). Upstream:
//! `frontend/src/Settings/Profiles/Delay`. Tags are typed as labels; a
//! new label becomes a tag when the profile is saved.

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
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::profile_pages::{Library, MOVIES, MUSIC, SHOWS};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One row of the profiles page's delay table.
pub struct DelayRow {
    pub id: i64,
    pub protocol: &'static str,
    pub usenet_delay: String,
    pub torrent_delay: String,
    pub bypass: String,
    pub tags: Vec<String>,
    pub is_default: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

/// Upstream's delay column: "No Delay", minutes, hours or days.
fn delay_text(minutes: i64) -> String {
    if minutes <= 0 {
        "No Delay".to_owned()
    } else if minutes % 1440 == 0 {
        format!(
            "{} day{}",
            minutes / 1440,
            if minutes == 1440 { "" } else { "s" }
        )
    } else if minutes % 60 == 0 {
        format!(
            "{} hour{}",
            minutes / 60,
            if minutes == 60 { "" } else { "s" }
        )
    } else {
        format!("{minutes} minute{}", if minutes == 1 { "" } else { "s" })
    }
}

/// Upstream's protocol column.
fn protocol_text(profile: &Value) -> &'static str {
    let usenet = profile["enableUsenet"] == true;
    let torrent = profile["enableTorrent"] == true;
    match (usenet, torrent, profile["preferredProtocol"].as_str()) {
        (true, true, Some("torrent")) => "Prefer Torrent",
        (true, true, _) => "Prefer Usenet",
        (true, false, _) => "Only Usenet",
        _ => "Only Torrent",
    }
}

pub(crate) async fn tag_labels(ui: &UiState) -> Result<HashMap<i64, String>, ApiCallError> {
    let tags: Vec<Value> = ui.api().get("/api/v5/tag").await?;
    Ok(tags
        .iter()
        .map(|tag| {
            (
                tag["id"].as_i64().unwrap_or_default(),
                tag["label"].as_str().unwrap_or_default().to_owned(),
            )
        })
        .collect())
}

async fn sorted_profiles(ui: &UiState, library: &Library) -> Result<Vec<Value>, ApiCallError> {
    let mut profiles: Vec<Value> = ui
        .api()
        .get(&format!("{}/delayprofile", library.api))
        .await?;
    profiles.sort_by_key(|profile| profile["order"].as_i64().unwrap_or(i64::MAX));
    Ok(profiles)
}

/// The rows for the profiles page, in order (the default last).
///
/// # Errors
/// The API's answer.
pub async fn delay_rows(ui: &UiState, library: &Library) -> Result<Vec<DelayRow>, ApiCallError> {
    let profiles = sorted_profiles(ui, library).await?;
    let labels = tag_labels(ui).await?;
    let movable = profiles.iter().filter(|p| p["id"] != 1).count();
    let mut rows = Vec::with_capacity(profiles.len());
    let mut position = 0;
    for profile in &profiles {
        let id = profile["id"].as_i64().unwrap_or_default();
        let is_default = id == 1;
        let mut bypass = Vec::new();
        if profile["bypassIfHighestQuality"] == true {
            bypass.push("highest quality".to_owned());
        }
        if profile["bypassIfAboveCustomFormatScore"] == true {
            bypass.push(format!(
                "score ≥ {}",
                profile["minimumCustomFormatScore"]
                    .as_i64()
                    .unwrap_or_default()
            ));
        }
        if !is_default {
            position += 1;
        }
        rows.push(DelayRow {
            id,
            protocol: protocol_text(profile),
            usenet_delay: delay_text(profile["usenetDelay"].as_i64().unwrap_or_default()),
            torrent_delay: delay_text(profile["torrentDelay"].as_i64().unwrap_or_default()),
            bypass: bypass.join(", "),
            tags: profile["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .map(|tag| labels.get(&tag).cloned().unwrap_or_else(|| tag.to_string()))
                .collect(),
            is_default,
            can_move_up: !is_default && position > 1,
            can_move_down: !is_default && position < movable,
        });
    }
    Ok(rows)
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_delay_profile_form.html")]
struct DelayFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    is_default: bool,
    enable_usenet: bool,
    enable_torrent: bool,
    prefer_torrent: bool,
    usenet_delay: i64,
    torrent_delay: i64,
    bypass_if_highest_quality: bool,
    bypass_if_above_custom_format_score: bool,
    minimum_custom_format_score: i64,
    tags: String,
    errors: Vec<String>,
}

fn blank_profile() -> Value {
    json!({
        "id": 0,
        "enableUsenet": true,
        "enableTorrent": true,
        "preferredProtocol": "usenet",
        "usenetDelay": 0,
        "torrentDelay": 0,
        "bypassIfHighestQuality": false,
        "bypassIfAboveCustomFormatScore": false,
        "minimumCustomFormatScore": 0,
        "tags": []
    })
}

async fn form(
    ui: &UiState,
    viewer: &Viewer,
    library: &Library,
    profile: &Value,
    tags: String,
    errors: Vec<String>,
) -> Response {
    let id = profile["id"].as_i64().unwrap_or_default();
    let path = if id > 0 {
        format!("{}/delay/{id}", library.profiles)
    } else {
        format!("{}/delay/new", library.profiles)
    };
    let page = DelayFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Delay Profile"
            } else {
                "Add Delay Profile"
            },
            &path,
        ),
        back: format!("{}{}", ui.url_base, library.profiles),
        action: format!("{}{}/delay/save", ui.url_base, library.profiles),
        id,
        is_default: id == 1,
        enable_usenet: profile["enableUsenet"] == true,
        enable_torrent: profile["enableTorrent"] == true,
        prefer_torrent: profile["preferredProtocol"] == "torrent",
        usenet_delay: profile["usenetDelay"].as_i64().unwrap_or_default(),
        torrent_delay: profile["torrentDelay"].as_i64().unwrap_or_default(),
        bypass_if_highest_quality: profile["bypassIfHighestQuality"] == true,
        bypass_if_above_custom_format_score: profile["bypassIfAboveCustomFormatScore"] == true,
        minimum_custom_format_score: profile["minimumCustomFormatScore"]
            .as_i64()
            .unwrap_or_default(),
        tags,
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

pub async fn new_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    form(
        &ui,
        &viewer,
        &SHOWS,
        &blank_profile(),
        String::new(),
        Vec::new(),
    )
    .await
}

pub async fn new_movie_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    form(
        &ui,
        &viewer,
        &MOVIES,
        &blank_profile(),
        String::new(),
        Vec::new(),
    )
    .await
}

/// `GET /settings/music/profiles/delay/new`.
pub async fn new_music_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    form(
        &ui,
        &viewer,
        &MUSIC,
        &blank_profile(),
        String::new(),
        Vec::new(),
    )
    .await
}

pub async fn edit_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &SHOWS, id).await
}

pub async fn edit_movie_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MOVIES, id).await
}

/// `GET /settings/music/profiles/delay/{id}`.
pub async fn edit_music_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MUSIC, id).await
}

async fn edit_in(ui: &UiState, viewer: &Viewer, library: &Library, id: i32) -> Response {
    let profile = match ui
        .api()
        .get::<Value>(&format!("{}/delayprofile/{id}", library.api))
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
    let tags = profile["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter_map(|tag| labels.get(&tag).cloned())
        .collect::<Vec<_>>()
        .join(", ");
    form(ui, viewer, library, &profile, tags, Vec::new()).await
}

pub(crate) fn posted(body: &Bytes) -> Vec<(String, String)> {
    form_urlencoded::parse(body).into_owned().collect()
}

pub(crate) fn field<'a>(posted: &'a [(String, String)], name: &str) -> Option<&'a str> {
    posted
        .iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value.as_str())
}

pub(crate) fn number(posted: &[(String, String)], name: &str) -> i64 {
    field(posted, name)
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or_default()
}

/// The ids of comma-separated tag labels, new ones created; the errors to
/// show otherwise.
pub(crate) async fn tag_ids_for(
    ui: &UiState,
    client: &ClientInfo,
    text: &str,
) -> Result<Vec<Value>, Vec<String>> {
    let mut tag_ids = Vec::new();
    for label in text
        .split(',')
        .map(str::trim)
        .filter(|label| !label.is_empty())
    {
        match ui
            .api()
            .send(
                Method::POST,
                "/api/v5/tag",
                Some(&json!({"label": label})),
                Some(client),
            )
            .await
        {
            Ok(tag) => tag_ids.push(tag["id"].clone()),
            Err(ApiCallError::Validation(errors)) => {
                return Err(errors
                    .into_iter()
                    .map(|error| format!("Tag '{label}': {}", error.message))
                    .collect());
            }
            Err(error) => return Err(vec![error.summary()]),
        }
    }
    Ok(tag_ids)
}

/// `POST /settings/profiles/delay/save`: tags typed as labels become tags.
pub async fn save_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &SHOWS, &body).await
}

/// `POST /settings/movies/profiles/delay/save`.
pub async fn save_movie_delay_profile(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &MOVIES, &body).await
}

/// `POST /settings/music/profiles/delay/save`.
pub async fn save_music_delay_profile(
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
    let tag_text = field(&posted, "tags").unwrap_or_default().to_owned();
    let mut profile = json!({
        "id": id,
        "enableUsenet": field(&posted, "enableUsenet").is_some(),
        "enableTorrent": field(&posted, "enableTorrent").is_some(),
        "preferredProtocol": if field(&posted, "preferredProtocol") == Some("torrent") { "torrent" } else { "usenet" },
        "usenetDelay": number(&posted, "usenetDelay"),
        "torrentDelay": number(&posted, "torrentDelay"),
        "bypassIfHighestQuality": field(&posted, "bypassIfHighestQuality").is_some(),
        "bypassIfAboveCustomFormatScore": field(&posted, "bypassIfAboveCustomFormatScore").is_some(),
        "minimumCustomFormatScore": number(&posted, "minimumCustomFormatScore"),
        "tags": []
    });
    let tag_ids = match tag_ids_for(ui, client, &tag_text).await {
        Ok(ids) => ids,
        Err(messages) => return form(ui, viewer, library, &profile, tag_text, messages).await,
    };
    profile["tags"] = Value::Array(tag_ids);
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{}/delayprofile/{id}", library.api))
    } else {
        (Method::POST, format!("{}/delayprofile", library.api))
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
            form(ui, viewer, library, &profile, tag_text, messages).await
        }
        Err(error) => {
            form(
                ui,
                viewer,
                library,
                &profile,
                tag_text,
                vec![error.summary()],
            )
            .await
        }
    }
}

async fn delete_in(ui: &UiState, client: &ClientInfo, library: &Library, id: i32) -> Response {
    let path = format!("{}/delayprofile/{id}", library.api);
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

/// `POST /settings/profiles/delay/{id}/delete`.
pub async fn delete_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &SHOWS, id).await
}

/// `POST /settings/movies/profiles/delay/{id}/delete`.
pub async fn delete_movie_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MOVIES, id).await
}

/// `POST /settings/music/profiles/delay/{id}/delete`.
pub async fn delete_music_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MUSIC, id).await
}

/// `POST /settings/profiles/delay/{id}/up` and `/down`: upstream's reorder,
/// one place at a time.
pub async fn move_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((id, direction)): Path<(i64, String)>,
) -> Response {
    move_in(&ui, &client, &SHOWS, id, &direction).await
}

/// `POST /settings/movies/profiles/delay/{id}/up` and `/down`.
pub async fn move_movie_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((id, direction)): Path<(i64, String)>,
) -> Response {
    move_in(&ui, &client, &MOVIES, id, &direction).await
}

/// `POST /settings/music/profiles/delay/{id}/up` and `/down`.
pub async fn move_music_delay_profile(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path((id, direction)): Path<(i64, String)>,
) -> Response {
    move_in(&ui, &client, &MUSIC, id, &direction).await
}

async fn move_in(
    ui: &UiState,
    client: &ClientInfo,
    library: &Library,
    id: i64,
    direction: &str,
) -> Response {
    let back = format!("{}{}", ui.url_base, library.profiles);
    let profiles = match sorted_profiles(ui, library).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let ids: Vec<i64> = profiles
        .iter()
        .filter_map(|profile| profile["id"].as_i64())
        .filter(|profile| *profile != 1)
        .collect();
    let Some(at) = ids.iter().position(|known| *known == id) else {
        return Redirect::to(&back).into_response();
    };
    // `after` names the profile it should follow; none means first.
    let after = match direction {
        "up" if at >= 2 => Some(ids[at - 2]),
        "up" => None,
        "down" if at + 1 < ids.len() => Some(ids[at + 1]),
        _ => return Redirect::to(&back).into_response(),
    };
    let path = match after {
        Some(after) => format!("{}/delayprofile/reorder/{id}?after={after}", library.api),
        None => format!("{}/delayprofile/reorder/{id}", library.api),
    };
    if let Err(error) = ui.api().send(Method::PUT, &path, None, Some(client)).await {
        return page_frame::server_error(&error);
    }
    Redirect::to(&back).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delays_read_as_upstream_shows_them() {
        assert_eq!(delay_text(0), "No Delay");
        assert_eq!(delay_text(1), "1 minute");
        assert_eq!(delay_text(90), "90 minutes");
        assert_eq!(delay_text(120), "2 hours");
        assert_eq!(delay_text(1440), "1 day");
    }
}
