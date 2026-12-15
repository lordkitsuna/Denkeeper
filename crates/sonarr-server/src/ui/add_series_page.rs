//! `/add/new`: upstream's "Add New" (`AddSeries/AddNewSeries`): a TMDB
//! lookup, then an add form per result.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::json;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::series_summary::{self, NamedItem};
use crate::ui::ui_access::{self, Viewer};
use crate::ui::ui_state::UiState;

/// Upstream's `monitorOptions`, in its order.
pub(crate) const MONITOR_OPTIONS: &[(&str, &str)] = &[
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
];

#[derive(Template)]
#[template(path = "add_series.html")]
struct AddSeriesPage {
    frame: PageFrame,
    action: String,
    term: String,
    /// The lookup failed or found nothing: why.
    message: Option<String>,
    results: Vec<LookupRow>,
    root_folders: Vec<Choice>,
    profiles: Vec<Choice>,
    monitor_options: Vec<Choice>,
    series_types: Vec<Choice>,
}

struct LookupRow {
    tmdb_id: i32,
    title: String,
    year: i32,
    network: String,
    overview: String,
    poster: Option<String>,
    /// Link to the series when it's already in the library.
    existing: Option<String>,
    /// The add form failed for this result: the API's messages.
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LookupResult {
    #[serde(default)]
    id: i32,
    title: String,
    #[serde(default)]
    title_slug: String,
    #[serde(default)]
    year: i32,
    tmdb_id: i32,
    network: Option<String>,
    overview: Option<String>,
    remote_poster: Option<String>,
}

#[derive(Debug, Deserialize)]
struct RootFolder {
    path: String,
}

#[derive(Debug, Deserialize)]
pub struct AddQuery {
    term: Option<String>,
}

pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<AddQuery>,
) -> Response {
    let term = query.term.unwrap_or_default().trim().to_owned();
    page(&ui, &viewer, &term, None).await
}

/// The page for `term`; `failed` is a result's TMDB id and the API's
/// refusal when adding it went wrong.
async fn page(
    ui: &UiState,
    viewer: &Viewer,
    term: &str,
    failed: Option<(i32, String)>,
) -> Response {
    let api = ui.api();
    let mut message = None;
    let mut results = Vec::new();
    if !term.is_empty() {
        let path = format!(
            "/api/v5/series/lookup?term={}",
            ui_access::percent_encode(term)
        );
        match api.get::<Vec<LookupResult>>(&path).await {
            Ok(found) if found.is_empty() => {
                message = Some(format!("No results for \u{201c}{term}\u{201d}."));
            }
            Ok(found) => {
                for result in found {
                    let error = failed
                        .as_ref()
                        .filter(|(id, _)| *id == result.tmdb_id)
                        .map(|(_, error)| error.clone());
                    results.push(LookupRow {
                        tmdb_id: result.tmdb_id,
                        existing: (result.id > 0)
                            .then(|| format!("{}/series/{}", ui.url_base, result.title_slug)),
                        poster: series_summary::small_poster(result.remote_poster.as_deref()),
                        network: result.network.unwrap_or_default(),
                        overview: result.overview.unwrap_or_default(),
                        title: result.title,
                        year: result.year,
                        error,
                    });
                }
            }
            Err(error) => message = Some(error.summary()),
        }
    }
    let roots: Vec<RootFolder> = match api.get("/api/v5/rootfolder").await {
        Ok(roots) => roots,
        Err(error) => return page_frame::server_error(&error),
    };
    let profiles: Vec<NamedItem> = match api.get("/api/v5/qualityprofile").await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let first_profile = profiles.first().map_or(0, |profile| profile.id);
    let root_folders = roots
        .into_iter()
        .enumerate()
        .map(|(index, root)| Choice {
            selected: index == 0,
            label: root.path.clone(),
            value: root.path,
        })
        .collect();
    let page = AddSeriesPage {
        frame: PageFrame::new(ui, viewer, "Add New Series", "/add/new"),
        action: format!("{}/add/new", ui.url_base),
        term: term.to_owned(),
        message,
        results,
        root_folders,
        profiles: series_edit_page::profile_choices(profiles, first_profile),
        monitor_options: series_edit_page::choices(MONITOR_OPTIONS, "all"),
        series_types: series_edit_page::choices(series_edit_page::SERIES_TYPES, "standard"),
    };
    let status = if failed.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    page_frame::render(&page, status)
}

#[derive(Debug, Deserialize)]
pub struct AddForm {
    term: String,
    #[serde(rename = "tmdbId")]
    tmdb_id: i32,
    title: String,
    #[serde(rename = "rootFolderPath", default)]
    root_folder_path: String,
    monitor: String,
    #[serde(rename = "qualityProfileId")]
    quality_profile_id: i32,
    #[serde(rename = "seriesType")]
    series_type: String,
    #[serde(rename = "seasonFolder")]
    season_folder: Option<String>,
    search: Option<String>,
}

/// `POST /add/new`: `POST /api/v5/series` with the form's choices, then the
/// new series' page.
pub async fn add(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Form(form): Form<AddForm>,
) -> Response {
    let body = json!({
        "title": form.title,
        "tmdbId": form.tmdb_id,
        "rootFolderPath": form.root_folder_path,
        "qualityProfileId": form.quality_profile_id,
        "seriesType": form.series_type,
        // Upstream's add form starts on the official ordering too.
        "seasonType": "official",
        "seasonFolder": form.season_folder.is_some(),
        "monitored": form.monitor != "none",
        "addOptions": {
            "monitor": form.monitor,
            "searchForMissingEpisodes": form.search.is_some(),
        },
    });
    let sent = ui
        .api()
        .send(Method::POST, "/api/v5/series", Some(&body), Some(&client))
        .await;
    match sent {
        Ok(created) => {
            let slug = created["titleSlug"].as_str().unwrap_or_default();
            Redirect::to(&format!("{}/series/{slug}?notice=added", ui.url_base)).into_response()
        }
        Err(error @ (ApiCallError::Validation(_) | ApiCallError::Refused { .. })) => {
            page(
                &ui,
                &viewer,
                &form.term,
                Some((form.tmdb_id, error.summary())),
            )
            .await
        }
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lookup_results_read_with_or_without_a_library_id() {
        let found: LookupResult = serde_json::from_value(json!({
            "title": "T", "tmdbId": 5, "year": 2001, "network": null,
            "overview": "o", "remotePoster": null, "images": []
        }))
        .unwrap();
        assert_eq!((found.id, found.tmdb_id), (0, 5));
    }
}
