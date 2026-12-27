//! Movies > Collections (D158): the collections with their movies, each
//! one's settings edited, and `RefreshCollections` by hand. Everything
//! goes through Radarr's `/api/v3/collection` in process (D30).

use std::collections::HashMap;

use askama::Template;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::{Extension, Form};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::movie_pages::{
    AVAILABILITY, availability_label, movie_profiles, profile_name, status_label,
};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// The fields of `CollectionResource` the pages read.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CollectionSummary {
    id: i32,
    title: String,
    #[serde(default)]
    overview: Option<String>,
    monitored: bool,
    root_folder_path: String,
    quality_profile_id: i32,
    search_on_add: bool,
    minimum_availability: String,
    #[serde(default)]
    movies: Vec<CollectionMovie>,
    missing_movies: i32,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CollectionMovie {
    tmdb_id: i32,
    title: String,
    year: i32,
    status: String,
    is_existing: bool,
}

struct CollectionView {
    title: String,
    overview: String,
    monitored: bool,
    profile: String,
    root: String,
    availability: &'static str,
    search_on_add: bool,
    missing: i32,
    edit: String,
    movies: Vec<MovieView>,
}

struct MovieView {
    title: String,
    year: String,
    status: &'static str,
    /// The library movie's page.
    link: Option<String>,
}

#[derive(Template)]
#[template(path = "movie_collections.html")]
struct CollectionsPage {
    frame: PageFrame,
    notice: Option<&'static str>,
    collections: Vec<CollectionView>,
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    notice: Option<String>,
}

fn notice(key: Option<&str>) -> Option<&'static str> {
    match key? {
        "refresh" => Some("Collection refresh queued."),
        "saved" => Some("Collection saved."),
        _ => None,
    }
}

/// `GET /movies/collections`.
pub async fn page(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<PageQuery>,
) -> Response {
    let collections: Vec<CollectionSummary> = match ui.api().get("/api/v3/collection").await {
        Ok(collections) => collections,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(&ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let slugs: HashMap<i32, String> = match denkeeper_db::movies::movies(&ui.pool).await {
        Ok(rows) => rows
            .into_iter()
            .map(|row| (row.tmdb_id, row.title_slug))
            .collect(),
        Err(error) => {
            return page_frame::server_error(&ApiCallError::Refused {
                status: StatusCode::INTERNAL_SERVER_ERROR,
                message: format!("Database error: {error}"),
            });
        }
    };
    let base = &ui.url_base;
    let collections = collections
        .into_iter()
        .map(|collection| CollectionView {
            edit: format!("{base}/movies/collections/{}/edit", collection.id),
            profile: profile_name(&profiles, collection.quality_profile_id),
            availability: availability_label(&collection.minimum_availability),
            movies: collection
                .movies
                .iter()
                .map(|movie| MovieView {
                    title: movie.title.clone(),
                    year: if movie.year > 0 {
                        movie.year.to_string()
                    } else {
                        String::new()
                    },
                    status: status_label(&movie.status),
                    link: slugs
                        .get(&movie.tmdb_id)
                        .filter(|_| movie.is_existing)
                        .map(|slug| format!("{base}/movies/{slug}")),
                })
                .collect(),
            title: collection.title,
            overview: collection.overview.unwrap_or_default(),
            monitored: collection.monitored,
            root: collection.root_folder_path,
            search_on_add: collection.search_on_add,
            missing: collection.missing_movies,
        })
        .collect();
    let page = CollectionsPage {
        frame: PageFrame::new(&ui, &viewer, "Collections", "/movies/collections"),
        notice: notice(query.notice.as_deref()),
        collections,
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /movies/collections/refresh`: `RefreshCollections` for all.
pub async fn refresh(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
) -> Response {
    let sent = ui
        .api()
        .send(
            Method::POST,
            "/api/v3/command",
            Some(&json!({"name": command_names::REFRESH_COLLECTIONS})),
            Some(&client),
        )
        .await;
    match sent {
        Ok(_) => Redirect::to(&format!(
            "{}/movies/collections?notice=refresh",
            ui.url_base
        ))
        .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

#[derive(Template)]
#[template(path = "movie_collection_edit.html")]
struct EditPage {
    frame: PageFrame,
    title: String,
    action: String,
    cancel: String,
    error: Option<String>,
    monitored: bool,
    search_on_add: bool,
    profiles: Vec<Choice>,
    availability: Vec<Choice>,
    roots: Vec<Choice>,
}

#[derive(Debug, Deserialize)]
struct RootFolderPath {
    path: String,
}

async fn collection(ui: &UiState, id: i32) -> Result<Option<Value>, ApiCallError> {
    match ui.api().get(&format!("/api/v3/collection/{id}")).await {
        Ok(raw) => Ok(Some(raw)),
        Err(ApiCallError::NotFound) => Ok(None),
        Err(error) => Err(error),
    }
}

async fn edit_page(ui: &UiState, viewer: &Viewer, raw: &Value, error: Option<String>) -> Response {
    let summary: CollectionSummary = match serde_json::from_value(raw.clone()) {
        Ok(summary) => summary,
        Err(error) => {
            return page_frame::server_error(&ApiCallError::Unreadable(error.to_string()));
        }
    };
    let profiles = match movie_profiles(ui).await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let folders: Vec<RootFolderPath> = match ui.api().get("/api/v3/rootfolder").await {
        Ok(folders) => folders,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut paths: Vec<String> = folders.into_iter().map(|folder| folder.path).collect();
    if !paths.contains(&summary.root_folder_path) {
        paths.insert(0, summary.root_folder_path.clone());
    }
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = EditPage {
        frame: PageFrame::new(
            ui,
            viewer,
            &format!("Edit {}", summary.title),
            "/movies/collections",
        ),
        action: format!("{}/movies/collections/{}/edit", ui.url_base, summary.id),
        cancel: format!("{}/movies/collections", ui.url_base),
        error,
        monitored: summary.monitored,
        search_on_add: summary.search_on_add,
        profiles: series_edit_page::profile_choices(profiles, summary.quality_profile_id),
        availability: series_edit_page::choices(AVAILABILITY, &summary.minimum_availability),
        roots: paths
            .into_iter()
            .map(|path| Choice {
                selected: path == summary.root_folder_path,
                label: path.clone(),
                value: path,
            })
            .collect(),
        title: summary.title,
    };
    page_frame::render(&page, status)
}

/// `GET /movies/collections/{id}/edit`.
pub async fn show_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    match collection(&ui, id).await {
        Ok(Some(raw)) => edit_page(&ui, &viewer, &raw, None).await,
        Ok(None) => crate::ui::other_pages::not_found_page(
            &ui,
            &viewer,
            &format!("/movies/collections/{id}/edit"),
        ),
        Err(error) => page_frame::server_error(&error),
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditForm {
    monitored: Option<String>,
    search_on_add: Option<String>,
    quality_profile_id: i32,
    minimum_availability: String,
    root_folder_path: String,
}

/// `POST /movies/collections/{id}/edit`: `PUT /api/v3/collection/{id}`,
/// its validation shown on the form. A collection monitored here adds
/// its missing movies at the next `RefreshCollections`.
pub async fn save_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
    Form(form): Form<EditForm>,
) -> Response {
    let mut raw = match collection(&ui, id).await {
        Ok(Some(raw)) => raw,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = json!(form.monitored.is_some());
    raw["searchOnAdd"] = json!(form.search_on_add.is_some());
    raw["qualityProfileId"] = json!(form.quality_profile_id);
    raw["minimumAvailability"] = json!(form.minimum_availability);
    raw["rootFolderPath"] = json!(form.root_folder_path.trim());
    let sent = ui
        .api()
        .send(
            Method::PUT,
            &format!("/api/v3/collection/{id}"),
            Some(&raw),
            Some(&client),
        )
        .await;
    match sent {
        Ok(_) => Redirect::to(&format!("{}/movies/collections?notice=saved", ui.url_base))
            .into_response(),
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            edit_page(&ui, &viewer, &raw, Some(error.summary())).await
        }
        Err(error) => page_frame::server_error(&error),
    }
}
