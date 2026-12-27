//! Select mode on the Movies list (Radarr's `MovieIndexSelectFooter`;
//! D185): the checked movies go to `POST /movies/select` with an action.
//! Search queues `MoviesSearch` at once; Edit, Set Tags and Delete show
//! their options, and `POST /movies/select/apply` carries them out
//! through Radarr's `/api/v3/movie/editor`.

use std::collections::HashSet;

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::tag_ids_for;
use crate::ui::form::{field, posted};
use crate::ui::movie_pages::{AVAILABILITY, movie_profiles};
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_select_pages::{RenameLibrary, RenamePreviews, RenameRow, rename_previews};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// The footer's actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Action {
    Edit,
    Search,
    Tags,
    Rename,
    Delete,
}

impl Action {
    fn read(text: &str) -> Option<Self> {
        Some(match text {
            "edit" => Self::Edit,
            "search" => Self::Search,
            "tags" => Self::Tags,
            "rename" => Self::Rename,
            "delete" => Self::Delete,
            _ => return None,
        })
    }

    fn key(self) -> &'static str {
        match self {
            Self::Edit => "edit",
            Self::Search => "search",
            Self::Tags => "tags",
            Self::Rename => "rename",
            Self::Delete => "delete",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Edit => "Edit Selected Movies",
            Self::Search => "Search Selected Movies",
            Self::Tags => "Set Tags",
            Self::Rename => "Rename Files",
            Self::Delete => "Delete Selected Movies",
        }
    }
}

#[derive(Template)]
#[template(path = "movie_select.html")]
struct SelectPage {
    frame: PageFrame,
    back: String,
    apply: String,
    action: &'static str,
    /// The chosen movies: (id, title).
    movies: Vec<(i32, String)>,
    profiles: Vec<(i32, String)>,
    availability: &'static [(&'static str, &'static str)],
    root_folders: Vec<String>,
    /// Rename's preview (D191).
    renames: Vec<RenameRow>,
    /// The preview's rows past the ones shown, counted (D192).
    renames_more: usize,
    errors: Vec<String>,
}

#[derive(Deserialize)]
struct MovieTitle {
    id: i32,
    title: String,
}

#[derive(Deserialize)]
struct RootFolder {
    path: String,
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
    Redirect::to(&format!("{}/movies?select=1&notice={notice}", ui.url_base)).into_response()
}

async fn options_page(
    ui: &UiState,
    viewer: &Viewer,
    action: Action,
    ids: &[i32],
    errors: Vec<String>,
) -> Response {
    let wanted: HashSet<i32> = ids.iter().copied().collect();
    let movies: Vec<(i32, String)> = match ui.api().get::<Vec<MovieTitle>>("/api/v3/movie").await {
        Ok(all) => all
            .into_iter()
            .filter(|movie| wanted.contains(&movie.id))
            .map(|movie| (movie.id, movie.title))
            .collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles = match movie_profiles(ui).await {
        Ok(profiles) => profiles
            .into_iter()
            .map(|profile| (profile.id, profile.name))
            .collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let root_folders = match ui.api().get::<Vec<RootFolder>>("/api/v3/rootfolder").await {
        Ok(folders) => folders.into_iter().map(|folder| folder.path).collect(),
        Err(error) => return page_frame::server_error(&error),
    };
    let renames = if action == Action::Rename {
        match rename_previews(ui, RenameLibrary::Movies, &movies).await {
            Ok(renames) => renames,
            Err(error) => return page_frame::server_error(&error.summary()),
        }
    } else {
        RenamePreviews {
            rows: Vec::new(),
            more: 0,
        }
    };
    let page = SelectPage {
        frame: PageFrame::new(ui, viewer, action.title(), "/movies"),
        back: format!("{}/movies?select=1", ui.url_base),
        apply: format!("{}/movies/select/apply", ui.url_base),
        action: action.key(),
        movies,
        profiles,
        availability: AVAILABILITY,
        root_folders,
        renames: renames.rows,
        renames_more: renames.more,
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

/// `POST /movies/select`: the footer's button with the checked movies;
/// Search is queued at once, the others show their options (nothing
/// checked goes back with a notice).
pub async fn choose(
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
    if action == Action::Search {
        let request = json!({"name": command_names::MOVIES_SEARCH, "movieIds": ids});
        return match ui
            .api()
            .send(
                Method::POST,
                "/api/v3/command",
                Some(&request),
                Some(&client),
            )
            .await
        {
            Ok(_) => back_to_index(&ui, "searching"),
            Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
        };
    }
    options_page(&ui, &viewer, action, &ids, Vec::new()).await
}

/// `GET` of the select pages, as a reload after an action asks: back to
/// the list in select mode rather than a 405.
pub async fn reopen(State(ui): State<UiState>) -> Response {
    Redirect::to(&format!("{}/movies?select=1", ui.url_base)).into_response()
}

/// A select's value unless it is "no change" (empty).
fn changed<'a>(posted: &'a [(String, String)], name: &str) -> Option<&'a str> {
    field(posted, name).filter(|value| !value.is_empty())
}

/// `PUT /api/v3/movie/editor`'s body for Edit: only what was changed.
fn edit_body(ids: &[i32], posted: &[(String, String)]) -> Value {
    let mut body = json!({"movieIds": ids});
    if let Some(monitored) = changed(posted, "monitored") {
        body["monitored"] = json!(monitored == "true");
    }
    if let Some(profile) = changed(posted, "qualityProfileId").and_then(|v| v.parse::<i32>().ok()) {
        body["qualityProfileId"] = json!(profile);
    }
    if let Some(availability) = changed(posted, "minimumAvailability")
        .filter(|value| AVAILABILITY.iter().any(|(key, _)| key == value))
    {
        body["minimumAvailability"] = json!(availability);
    }
    if let Some(root) = changed(posted, "rootFolderPath") {
        body["rootFolderPath"] = json!(root);
        body["moveFiles"] = json!(field(posted, "moveFiles") == Some("on"));
    }
    body
}

/// `POST /movies/select/apply`: carries out the action on `ids`, then
/// back to the list (still selecting) with a notice.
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
    let editor = "/api/v3/movie/editor";
    let (method, path, request, notice) = match action {
        Action::Edit | Action::Search => (Method::PUT, editor, edit_body(&ids, &posted), "edited"),
        Action::Rename => (
            Method::POST,
            "/api/v3/command",
            json!({"name": command_names::RENAME_MOVIE, "movieIds": ids}),
            "renaming",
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
                editor,
                json!({"movieIds": ids, "tags": tags, "applyTags": mode}),
                "tagged",
            )
        }
        Action::Delete => (
            Method::DELETE,
            editor,
            json!({
                "movieIds": ids,
                "deleteFiles": field(&posted, "deleteFiles") == Some("on"),
                "addImportExclusion": field(&posted, "addImportExclusion") == Some("on"),
            }),
            "deleted",
        ),
    };
    match ui
        .api()
        .send(method, path, Some(&request), Some(&client))
        .await
    {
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
            ("minimumAvailability", "inCinemas"),
            ("rootFolderPath", "/movies"),
        ]);
        let ids = chosen_ids(&posted);
        assert_eq!(ids, [3, 1]);
        assert_eq!(
            edit_body(&ids, &posted),
            json!({"movieIds": [3, 1], "qualityProfileId": 4,
                   "minimumAvailability": "inCinemas", "rootFolderPath": "/movies",
                   "moveFiles": false})
        );
        let bogus = form(&[("ids", "2"), ("minimumAvailability", "tomorrow")]);
        assert_eq!(edit_body(&[2], &bogus), json!({"movieIds": [2]}));
    }
}
