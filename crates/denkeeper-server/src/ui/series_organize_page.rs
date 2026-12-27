//! `/series/{slug}/organize`: what renaming would change, and renaming the
//! chosen files (upstream's Organize modal: `/api/v5/rename` and the
//! `RenameFiles` command; D44).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_db::commands::command_names;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::form::posted;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_summary;
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

struct PreviewRow {
    file_id: i64,
    existing_path: String,
    new_path: String,
}

#[derive(Template)]
#[template(path = "series_organize.html")]
struct OrganizePage {
    frame: PageFrame,
    back: String,
    action: String,
    renaming: bool,
    rows: Vec<PreviewRow>,
}

/// `?season=` limits the preview to one season (upstream's per-season
/// Preview Rename).
#[derive(Debug, serde::Deserialize)]
pub struct OrganizeQuery {
    season: Option<i32>,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub async fn show(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(slug): Path<String>,
    Query(query): Query<OrganizeQuery>,
) -> Response {
    let api = ui.api();
    let here = format!("/series/{slug}/organize");
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return other_pages::not_found_page(&ui, &viewer, &here),
        Err(error) => return page_frame::server_error(&error),
    };
    let season = query
        .season
        .map(|number| format!("&seasonNumber={number}"))
        .unwrap_or_default();
    let previews: Vec<Value> = match api
        .get(&format!("/api/v5/rename?seriesId={}{season}", series.id))
        .await
    {
        Ok(previews) => previews,
        Err(error) => return page_frame::server_error(&error),
    };
    let naming: Value = match api.get("/api/v5/settings/naming").await {
        Ok(naming) => naming,
        Err(error) => return page_frame::server_error(&error),
    };
    let page = OrganizePage {
        frame: PageFrame::new(
            &ui,
            &viewer,
            &match query.season {
                Some(0) => format!("Organize {}: Specials", series.title),
                Some(number) => format!("Organize {}: Season {number}", series.title),
                None => format!("Organize {}", series.title),
            },
            &here,
        ),
        back: format!("{}/series/{slug}", ui.url_base),
        action: format!("{}{here}", ui.url_base),
        renaming: naming["renameEpisodes"] == true,
        rows: previews
            .iter()
            .map(|preview| PreviewRow {
                file_id: preview["episodeFileId"].as_i64().unwrap_or_default(),
                existing_path: text(&preview["existingPath"]),
                new_path: text(&preview["newPath"]),
            })
            .collect(),
    };
    page_frame::render(&page, StatusCode::OK)
}

/// `POST /series/{slug}/organize`: the checked files' `RenameFiles`.
pub async fn rename(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(slug): Path<String>,
    body: Bytes,
) -> Response {
    let api = ui.api();
    let series = match series_summary::series_by_slug(&ui, &slug).await {
        Ok(Some((series, _))) => series,
        Ok(None) => return StatusCode::NOT_FOUND.into_response(),
        Err(error) => return page_frame::server_error(&error),
    };
    let files: Vec<i64> = posted(&body)
        .into_iter()
        .filter(|(key, _)| key == "files")
        .filter_map(|(_, value)| value.parse().ok())
        .collect();
    let command =
        json!({"name": command_names::RENAME_FILES, "seriesId": series.id, "files": files});
    match api
        .send(
            Method::POST,
            "/api/v5/command",
            Some(&command),
            Some(&client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{}/series/{slug}?notice=RenameFiles", ui.url_base))
            .into_response(),
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}
