//! `/series/{titleSlug}/edit` and `/delete`: upstream's edit and delete
//! modals as pages.

use askama::Template;
use axum::Extension;
use axum::Form;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::api_client::{ApiCallError, FieldError};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_summary::{self, NamedItem, SeasonTypeSummary, SeriesSummary};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// A `<select>` option.
pub struct Choice {
    pub value: String,
    pub label: String,
    pub selected: bool,
}

pub fn choices(options: &[(&str, &str)], selected: &str) -> Vec<Choice> {
    options
        .iter()
        .map(|(value, label)| Choice {
            value: (*value).to_owned(),
            label: (*label).to_owned(),
            selected: *value == selected,
        })
        .collect()
}

pub fn profile_choices(profiles: Vec<NamedItem>, selected: i32) -> Vec<Choice> {
    profiles
        .into_iter()
        .map(|profile| Choice {
            selected: profile.id == selected,
            value: profile.id.to_string(),
            label: profile.name,
        })
        .collect()
}

pub const SERIES_TYPES: &[(&str, &str)] = &[
    ("standard", "Standard"),
    ("daily", "Daily / Date"),
    ("anime", "Anime / Absolute"),
];

const NEW_ITEMS: &[(&str, &str)] = &[("all", "All Seasons"), ("none", "None")];

/// The picker's value for the aired order shown but not picked (D246):
/// files the numberings read differently wait for a review.
const NOT_PICKED: &str = "notPicked";

/// The orderings to pick the display ordering from, one per kind, as v5's
/// `seasonType` picks by kind (D239). Orderings sharing a kind are named
/// together; the counts are the first one's, which is the one displayed.
fn numbering_choices(types: &[SeasonTypeSummary], selected: &str) -> Vec<Choice> {
    let mut choices: Vec<Choice> = Vec::new();
    for season_type in types {
        if let Some(choice) = choices.iter_mut().find(|c| c.value == season_type.kind) {
            choice.label = format!("{} / {}", choice.label, season_type.name);
            continue;
        }
        let seasons = season_type
            .season_numbers
            .iter()
            .filter(|number| **number > 0)
            .count();
        let plural = |count: usize, one: &str| {
            if count == 1 {
                format!("{count} {one}")
            } else {
                format!("{count} {one}s")
            }
        };
        let episodes = usize::try_from(season_type.episode_count).unwrap_or_default();
        choices.push(Choice {
            value: season_type.kind.clone(),
            label: format!(
                "{} ({}, {})",
                season_type.name,
                plural(seasons, "season"),
                plural(episodes, "episode")
            ),
            selected: season_type.kind == selected,
        });
    }
    if choices.len() > 1 && choices.iter().any(|choice| choice.value == "official") {
        choices.insert(
            0,
            Choice {
                value: NOT_PICKED.to_owned(),
                label: "Not picked: the aired order, with files the numberings read differently left for Manual Import".to_owned(),
                selected: selected == NOT_PICKED,
            },
        );
    }
    choices
}

#[derive(Template)]
#[template(path = "series_edit.html")]
struct SeriesEditPage {
    frame: PageFrame,
    here: String,
    title: String,
    monitored: bool,
    season_folder: bool,
    path: String,
    new_items: Vec<Choice>,
    profiles: Vec<Choice>,
    series_types: Vec<Choice>,
    /// Empty unless the series has more than one ordering kind.
    numberings: Vec<Choice>,
    errors: Vec<FieldError>,
}

#[derive(Template)]
#[template(path = "series_delete.html")]
struct SeriesDeletePage {
    frame: PageFrame,
    here: String,
    title: String,
    path: String,
    files: i32,
    error: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct EditForm {
    monitored: Option<String>,
    #[serde(rename = "seasonFolder")]
    season_folder: Option<String>,
    #[serde(rename = "monitorNewItems")]
    monitor_new_items: String,
    #[serde(rename = "qualityProfileId")]
    quality_profile_id: i32,
    #[serde(rename = "seriesType")]
    series_type: String,
    /// The display ordering's kind (v5's `seasonType`); absent when the
    /// page offered no choice.
    #[serde(default, rename = "seasonType")]
    season_type: Option<String>,
    path: String,
    /// A checkbox: move the folder to a changed path (D49).
    #[serde(default, rename = "moveFiles")]
    move_files: Option<String>,
}

async fn edit_page(
    ui: &UiState,
    viewer: &Viewer,
    series: &SeriesSummary,
    form: Option<&EditForm>,
    errors: Vec<FieldError>,
) -> Response {
    let profiles: Vec<NamedItem> = match ui.api().get("/api/v5/qualityprofile").await {
        Ok(profiles) => profiles,
        Err(error) => return page_frame::server_error(&error),
    };
    let chosen = match ui.pool.acquire().await {
        Ok(mut connection) => {
            match denkeeper_db::library::numbering_chosen(&mut connection, series.id).await {
                Ok(chosen) => chosen,
                Err(error) => return page_frame::server_error(&error),
            }
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let path = format!("/series/{}/edit", series.title_slug);
    let page = SeriesEditPage {
        frame: PageFrame::new(ui, viewer, &format!("Edit - {}", series.title), &path),
        here: format!("{}/series/{}", ui.url_base, series.title_slug),
        title: series.title.clone(),
        monitored: form.map_or(series.monitored, |form| form.monitored.is_some()),
        season_folder: form.map_or(series.season_folder, |form| form.season_folder.is_some()),
        path: form.map_or_else(
            || series.path.clone().unwrap_or_default(),
            |form| form.path.clone(),
        ),
        new_items: choices(
            NEW_ITEMS,
            form.map_or(&series.monitor_new_items, |form| &form.monitor_new_items),
        ),
        profiles: profile_choices(
            profiles,
            form.map_or(series.quality_profile_id, |form| form.quality_profile_id),
        ),
        series_types: choices(
            SERIES_TYPES,
            form.map_or(&series.series_type, |form| &form.series_type),
        ),
        numberings: {
            let shown = series.season_type.as_deref().unwrap_or_default();
            let selected = form.and_then(|form| form.season_type.as_deref()).unwrap_or(
                if shown == "official" && !chosen {
                    NOT_PICKED
                } else {
                    shown
                },
            );
            let choices = numbering_choices(&series.season_types, selected);
            if choices.len() > 1 {
                choices
            } else {
                Vec::new()
            }
        },
        errors,
    };
    let status = if page.errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

pub async fn show_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
) -> Response {
    match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => edit_page(&ui, &viewer, &series, None, Vec::new()).await,
        Ok(None) => other_pages::not_found_page(&ui, &viewer, &format!("/series/{slug}/edit")),
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /series/{slug}/edit`: the changed series to `PUT /api/v5/series`;
/// its validation messages come back on the form.
pub async fn save_edit(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<EditForm>,
) -> Response {
    let api = ui.api();
    let (series, mut raw) = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some(found)) => found,
        Ok(None) => {
            return other_pages::not_found_page(&ui, &viewer, &format!("/series/{slug}/edit"));
        }
        Err(error) => return page_frame::server_error(&error),
    };
    raw["monitored"] = Value::Bool(form.monitored.is_some());
    raw["seasonFolder"] = Value::Bool(form.season_folder.is_some());
    raw["monitorNewItems"] = Value::String(form.monitor_new_items.clone());
    raw["qualityProfileId"] = Value::from(form.quality_profile_id);
    raw["seriesType"] = Value::String(form.series_type.clone());
    // Any pick but "Not picked" is the user's, the aired order too
    // (D246); `numberingChosen` is Denkeeper's own field.
    if let Some(season_type) = &form.season_type {
        let picked = season_type != NOT_PICKED;
        raw["seasonType"] = Value::String(if picked {
            season_type.clone()
        } else {
            "official".to_owned()
        });
        raw["numberingChosen"] = Value::Bool(picked);
    }
    raw["path"] = Value::String(form.path.trim().to_owned());
    let mut path = format!("/api/v5/series/{}", series.id);
    if form.move_files.is_some() {
        path.push_str("?moveFiles=true");
    }
    match api
        .send(Method::PUT, &path, Some(&raw), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/series/{}?notice=saved",
            ui.url_base, series.title_slug
        ))
        .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            edit_page(&ui, &viewer, &series, Some(&form), errors).await
        }
        Err(error) => {
            let errors = vec![FieldError {
                property: String::new(),
                message: error.summary(),
            }];
            edit_page(&ui, &viewer, &series, Some(&form), errors).await
        }
    }
}

fn delete_page(
    ui: &UiState,
    viewer: &Viewer,
    series: &SeriesSummary,
    error: Option<String>,
) -> Response {
    let path = format!("/series/{}/delete", series.title_slug);
    let page = SeriesDeletePage {
        frame: PageFrame::new(ui, viewer, &format!("Delete - {}", series.title), &path),
        here: format!("{}/series/{}", ui.url_base, series.title_slug),
        title: series.title.clone(),
        path: series.path.clone().unwrap_or_default(),
        files: series.statistics.episode_file_count,
        error,
    };
    page_frame::render(&page, StatusCode::OK)
}

pub async fn show_delete(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
) -> Response {
    match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => delete_page(&ui, &viewer, &series, None),
        Ok(None) => other_pages::not_found_page(&ui, &viewer, &format!("/series/{slug}/delete")),
        Err(error) => page_frame::server_error(&error),
    }
}

/// The delete page's form.
#[derive(Debug, Default, Deserialize)]
pub struct DeleteForm {
    /// A checkbox: present when ticked.
    #[serde(default, rename = "addImportListExclusion")]
    add_import_list_exclusion: Option<String>,
    /// A checkbox: delete the series folder too (D49).
    #[serde(default, rename = "deleteFiles")]
    delete_files: Option<String>,
}

/// `POST /series/{slug}/delete`: removes the series, excluding it from
/// import lists (D46) and deleting its folder (D49) when asked.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    Form(form): Form<DeleteForm>,
) -> Response {
    let api = ui.api();
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => {
            return other_pages::not_found_page(&ui, &viewer, &format!("/series/{slug}/delete"));
        }
        Err(error) => return page_frame::server_error(&error),
    };
    let path = format!(
        "/api/v5/series/{}?addImportListExclusion={}&deleteFiles={}",
        series.id,
        form.add_import_list_exclusion.is_some(),
        form.delete_files.is_some()
    );
    match api.send(Method::DELETE, &path, None, Some(&client)).await {
        Ok(_) => Redirect::to(&format!("{}/series", ui.url_base)).into_response(),
        Err(error) => delete_page(&ui, &viewer, &series, Some(error.summary())),
    }
}
