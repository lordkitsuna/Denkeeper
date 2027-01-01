//! `/settings/metadata`: the metadata consumers (D72), each library's own
//! (D148), listed once per kind with a checkbox for each library that has
//! one and that library's settings below it (D229).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use denkeeper_profiles::Library;
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::field_form::{self, FormField, Posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::series_edit_page::{self, Choice};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PAGE: &str = "/settings/metadata";

/// The libraries in the order the page lists them.
const LIBRARIES: [Library; 3] = [Library::Series, Library::Movies, Library::Music];

fn api(library: Library) -> &'static str {
    match library {
        Library::Series => "/api/v5/metadata",
        Library::Movies => "/api/v3/metadata",
        Library::Music => "/api/v1/metadata",
    }
}

/// The library's name in a form's input names.
fn key(library: Library) -> &'static str {
    match library {
        Library::Series => "series",
        Library::Movies => "movies",
        Library::Music => "music",
    }
}

fn label(library: Library) -> &'static str {
    match library {
        Library::Series => "Shows",
        Library::Movies => "Movies",
        Library::Music => "Music",
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Every library's consumers, the shows' first, each in its API's order.
async fn consumers(ui: &UiState) -> Result<Vec<(Library, Value)>, ApiCallError> {
    let mut all = Vec::new();
    for library in LIBRARIES {
        let listed: Vec<Value> = ui.api().get(api(library)).await?;
        all.extend(listed.into_iter().map(|consumer| (library, consumer)));
    }
    Ok(all)
}

/// The consumers of `implementation`, one per library that has it.
fn of_kind(all: Vec<(Library, Value)>, implementation: &str) -> Vec<(Library, Value)> {
    let mut group: Vec<(Library, Value)> = Vec::new();
    for (library, consumer) in all {
        if consumer["implementation"].as_str() == Some(implementation)
            && !group.iter().any(|(known, _)| *known == library)
        {
            group.push((library, consumer));
        }
    }
    group
}

// ---- List ----

#[derive(Template)]
#[template(path = "settings_metadata.html")]
struct MetadataPage {
    frame: PageFrame,
    here: String,
    notice: Option<&'static str>,
    error: Option<String>,
    rows: Vec<MetadataRow>,
    /// The movies' own metadata option (D155), here since D269: Radarr's
    /// certification countries, the saved one selected.
    countries: Vec<Choice>,
    /// The music's: whether and how tags are written into audio files
    /// (D181), here since D269.
    write_tags: Vec<Choice>,
    embed_cover_art: bool,
    scrub_audio_tags: bool,
}

/// One kind of consumer, all libraries' together.
struct MetadataRow {
    /// The first library's consumer: its form edits them all.
    id: i64,
    name: String,
    /// The libraries it is on for.
    on: Vec<&'static str>,
    /// The libraries that have it.
    available: Vec<&'static str>,
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    notice: Option<String>,
}

/// `GET /settings/metadata`.
pub async fn metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    page(&ui, &viewer, query.notice.as_deref(), None).await
}

/// The page with `notice`'s message, or with `error` (a refused save of
/// the movies' or the music's option, D269) and a 400.
pub async fn page(
    ui: &UiState,
    viewer: &Viewer,
    notice: Option<&str>,
    error: Option<String>,
) -> Response {
    let all = match consumers(ui).await {
        Ok(all) => all,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut rows: Vec<(String, MetadataRow)> = Vec::new();
    for (library, consumer) in all {
        let implementation = text(&consumer["implementation"]);
        let index = match rows.iter().position(|(known, _)| *known == implementation) {
            Some(index) => index,
            None => {
                rows.push((
                    implementation,
                    MetadataRow {
                        id: consumer["id"].as_i64().unwrap_or_default(),
                        name: text(&consumer["implementationName"]),
                        on: Vec::new(),
                        available: Vec::new(),
                    },
                ));
                rows.len() - 1
            }
        };
        let row = &mut rows[index].1;
        if !row.available.contains(&label(library)) {
            row.available.push(label(library));
            if consumer["enable"] == true {
                row.on.push(label(library));
            }
        }
    }
    let (movies, tags): (Value, Value) = match (
        ui.api().get("/api/v3/config/metadata").await,
        ui.api().get("/api/v1/config/metadataprovider").await,
    ) {
        (Ok(movies), Ok(tags)) => (movies, tags),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    let page = MetadataPage {
        frame: PageFrame::new(ui, viewer, "Metadata", PAGE),
        here: format!("{}{PAGE}", ui.url_base),
        notice: match notice {
            Some("saved") => Some("Saved."),
            Some("movies") => Some("Certification country saved."),
            Some("music") => Some("Audio tag settings saved."),
            _ => None,
        },
        error,
        rows: rows.into_iter().map(|(_, row)| row).collect(),
        countries: series_edit_page::choices(
            crate::ui::movie_pages::COUNTRIES,
            movies["certificationCountry"].as_str().unwrap_or("us"),
        ),
        write_tags: series_edit_page::choices(
            crate::ui::music_pages::WRITE_AUDIO_TAGS,
            tags["writeAudioTags"].as_str().unwrap_or("no"),
        ),
        embed_cover_art: tags["embedCoverArt"] == true,
        scrub_audio_tags: tags["scrubAudioTags"] == true,
    };
    let status = if page.error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    page_frame::render(&page, status)
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_metadata_form.html")]
struct MetadataFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    implementation: String,
    implementation_name: String,
    info_link: String,
    sections: Vec<LibrarySection>,
    errors: Vec<String>,
}

/// One library's consumer on the form: its checkbox and its settings.
struct LibrarySection {
    id: i64,
    /// `series`, `movies` or `music`: the inputs are `enable.<key>`,
    /// `id.<key>` and `<key>.field.<name>`.
    key: &'static str,
    label: &'static str,
    enabled: bool,
    fields: Vec<FormField>,
}

fn form_page(
    ui: &UiState,
    viewer: &Viewer,
    group: &[(Library, Value)],
    errors: Vec<String>,
) -> Response {
    let Some((_, first)) = group.first() else {
        return other_pages::not_found_page(ui, viewer, PAGE);
    };
    let id = first["id"].as_i64().unwrap_or_default();
    let implementation_name = text(&first["implementationName"]);
    let sections = group
        .iter()
        .map(|(library, consumer)| {
            let fields: Vec<Value> = consumer["fields"].as_array().cloned().unwrap_or_default();
            LibrarySection {
                id: consumer["id"].as_i64().unwrap_or_default(),
                key: key(*library),
                label: label(*library),
                enabled: consumer["enable"] == true,
                fields: field_form::form_fields(&fields, &format!("{}.field.", key(*library))),
            }
        })
        .collect();
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = MetadataFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            &format!("Metadata - {implementation_name}"),
            &format!("{PAGE}/{id}"),
        ),
        back: format!("{}{PAGE}", ui.url_base),
        action: format!("{}{PAGE}/save", ui.url_base),
        implementation: text(&first["implementation"]),
        implementation_name,
        info_link: text(&first["infoLink"]),
        sections,
        errors,
    };
    page_frame::render(&page, status)
}

/// `GET /settings/metadata/{id}`: the form for `id`'s kind, every
/// library's consumer of it.
pub async fn edit_metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i64>,
) -> Response {
    let all = match consumers(&ui).await {
        Ok(all) => all,
        Err(error) => return page_frame::server_error(&error),
    };
    let Some(implementation) = all
        .iter()
        .find(|(_, consumer)| consumer["id"].as_i64() == Some(id))
        .map(|(_, consumer)| text(&consumer["implementation"]))
    else {
        return other_pages::not_found_page(&ui, &viewer, PAGE);
    };
    form_page(&ui, &viewer, &of_kind(all, &implementation), Vec::new())
}

/// `POST /settings/metadata/save`: each library's consumer posted
/// (`id.<library>`) is saved through its own API, on when its box is
/// ticked, with its own settings; there is nothing to add or remove.
pub async fn save_metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = Posted(form_urlencoded::parse(&body).into_owned().collect());
    let implementation = posted.first("implementation").unwrap_or_default();
    let all = match consumers(&ui).await {
        Ok(all) => all,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut group = of_kind(all, implementation);
    if group.is_empty() {
        return other_pages::not_found_page(&ui, &viewer, PAGE);
    }
    let mut errors = Vec::new();
    for (library, consumer) in &mut group {
        let library = *library;
        let id = consumer["id"].as_i64().unwrap_or_default();
        // Only the consumers the form showed are changed.
        if posted
            .first(&format!("id.{}", key(library)))
            .and_then(|posted| posted.parse::<i64>().ok())
            != Some(id)
        {
            continue;
        }
        consumer["enable"] =
            Value::Bool(posted.first(&format!("enable.{}", key(library))).is_some());
        if let Some(fields) = consumer["fields"].as_array_mut() {
            field_form::apply_fields(fields, &posted, &format!("{}.field.", key(library)));
        }
        if let Value::Object(map) = consumer {
            map.remove("presets");
        }
        let path = format!("{}/{id}", api(library));
        match ui
            .api()
            .send(Method::PUT, &path, Some(consumer), Some(&client))
            .await
        {
            Ok(_) => {}
            Err(ApiCallError::Validation(failures)) => errors.extend(
                failures
                    .into_iter()
                    .map(|failure| format!("{}: {}", label(library), failure.message)),
            ),
            Err(error) => errors.push(format!("{}: {}", label(library), error.summary())),
        }
    }
    if errors.is_empty() {
        Redirect::to(&format!("{}{PAGE}?notice=saved", ui.url_base)).into_response()
    } else {
        form_page(&ui, &viewer, &group, errors)
    }
}
