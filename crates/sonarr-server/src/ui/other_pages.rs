//! The home redirect, sidebar pages not built yet, and the UI's 404.

use askama::Template;
use axum::Extension;
use axum::extract::State;
use axum::http::{StatusCode, Uri};
use axum::response::{IntoResponse, Redirect, Response};

use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

#[derive(Template)]
#[template(path = "not_built.html")]
struct NotBuiltPage {
    frame: PageFrame,
}

#[derive(Template)]
#[template(path = "not_found.html")]
struct NotFoundPage {
    frame: PageFrame,
}

/// `GET /`: the series index until upstream's home page exists here.
pub async fn home(State(ui): State<UiState>) -> Response {
    Redirect::to(&format!("{}/series", ui.url_base)).into_response()
}

/// A sidebar page from a later step.
pub async fn not_built(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    uri: Uri,
) -> Response {
    let path = uri.path();
    let title = page_frame::nav_pages()
        .find(|(_, page)| *page == path)
        .map_or("Not built yet", |(title, _)| title);
    let frame = PageFrame::new(&ui, &viewer, title, path);
    page_frame::render(&NotBuiltPage { frame }, StatusCode::OK)
}

pub async fn not_found(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    uri: Uri,
) -> Response {
    not_found_page(&ui, &viewer, uri.path())
}

/// The 404 page, for handlers whose thing doesn't exist.
pub fn not_found_page(ui: &UiState, viewer: &Viewer, path: &str) -> Response {
    let frame = PageFrame::new(ui, viewer, "Page not found", path);
    page_frame::render(&NotFoundPage { frame }, StatusCode::NOT_FOUND)
}
