//! `/settings/customformats`: custom formats and their conditions, through
//! `/api/v5/customformat` (step 8e4); the movies' (D104) and music's (D177)
//! through Radarr's and Lidarr's. Upstream:
//! `frontend/src/Settings/CustomFormats`. Conditions are added and removed
//! by submitting the form (no script): the whole form is its state.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::field_form::{self, FormField, Posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame, SettingsTabs, Tab};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which library's formats a page edits: the API it calls and where it lives.
pub struct Library {
    api: &'static str,
    page: &'static str,
    title: &'static str,
    tab: Tab,
}

pub const SHOWS: Library = Library {
    api: "/api/v5",
    page: "/settings/customformats",
    title: "Custom Formats",
    tab: Tab::Series,
};

pub const MOVIES: Library = Library {
    api: "/api/v3",
    page: "/settings/movies/customformats",
    title: "Movie Custom Formats",
    tab: Tab::Movies,
};

pub const MUSIC: Library = Library {
    api: "/api/v1",
    page: "/settings/music/customformats",
    title: "Music Custom Formats",
    tab: Tab::Music,
};

fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "saved" => "Custom format saved.",
        "deleted" => "Custom format removed.",
        _ => return None,
    })
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

#[derive(Debug, Deserialize)]
pub struct NoticeQuery {
    notice: Option<String>,
}

// ---- List ----

#[derive(Template)]
#[template(path = "settings_custom_formats.html")]
struct CustomFormatsPage {
    frame: PageFrame,
    here: String,
    notice: Option<&'static str>,
    error: Option<String>,
    rows: Vec<(i64, String, Vec<String>)>,
}

/// A condition's badge: its name, `!` when negated, `*` when required.
fn condition_label(specification: &Value) -> String {
    let mut label = text(&specification["name"]);
    if specification["negate"] == true {
        label.insert(0, '!');
    }
    if specification["required"] == true {
        label.push('*');
    }
    label
}

async fn list_page(
    ui: &UiState,
    viewer: &Viewer,
    library: &Library,
    notice: Option<&'static str>,
    error: Option<String>,
) -> Response {
    let formats: Vec<Value> = match ui.api().get(&format!("{}/customformat", library.api)).await {
        Ok(formats) => formats,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = formats
        .iter()
        .map(|format| {
            (
                format["id"].as_i64().unwrap_or_default(),
                text(&format["name"]),
                format["specifications"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(condition_label)
                    .collect(),
            )
        })
        .collect();
    let status = if error.is_some() {
        StatusCode::BAD_REQUEST
    } else {
        StatusCode::OK
    };
    let page = CustomFormatsPage {
        frame: PageFrame::new(ui, viewer, library.title, library.page)
            .with_tabs(SettingsTabs::CustomFormats, library.tab),
        here: format!("{}{}", ui.url_base, library.page),
        notice,
        error,
        rows,
    };
    page_frame::render(&page, status)
}

pub async fn list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    list_page(&ui, &viewer, &SHOWS, notice(query.notice.as_deref()), None).await
}

pub async fn movie_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    list_page(&ui, &viewer, &MOVIES, notice(query.notice.as_deref()), None).await
}

/// `GET /settings/music/customformats`.
pub async fn music_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NoticeQuery>,
) -> Response {
    list_page(&ui, &viewer, &MUSIC, notice(query.notice.as_deref()), None).await
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_custom_format_form.html")]
struct CustomFormatFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    name: String,
    include_when_renaming: bool,
    conditions: Vec<ConditionForm>,
    implementations: Vec<(String, String)>,
    errors: Vec<String>,
}

struct ConditionForm {
    index: usize,
    implementation: String,
    implementation_name: String,
    name: String,
    negate: bool,
    required: bool,
    fields: Vec<FormField>,
}

async fn schema(ui: &UiState, library: &Library) -> Result<Vec<Value>, ApiCallError> {
    ui.api()
        .get(&format!("{}/customformat/schema", library.api))
        .await
}

async fn form_page(
    ui: &UiState,
    viewer: &Viewer,
    library: &Library,
    format: &Value,
    errors: Vec<String>,
) -> Response {
    let templates = match schema(ui, library).await {
        Ok(templates) => templates,
        Err(error) => return page_frame::server_error(&error),
    };
    let id = format["id"].as_i64().unwrap_or_default();
    let conditions = format["specifications"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, specification)| {
            let implementation = text(&specification["implementation"]);
            let implementation_name = templates
                .iter()
                .find(|template| {
                    template["implementation"].as_str() == Some(implementation.as_str())
                })
                .map_or_else(
                    || implementation.clone(),
                    |template| text(&template["implementationName"]),
                );
            let fields: Vec<Value> = specification["fields"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            ConditionForm {
                index,
                implementation,
                implementation_name,
                name: text(&specification["name"]),
                negate: specification["negate"] == true,
                required: specification["required"] == true,
                fields: field_form::form_fields(&fields, &format!("spec.{index}.field.")),
            }
        })
        .collect();
    let path = format!(
        "{}/{}",
        library.page,
        if id > 0 {
            id.to_string()
        } else {
            "new".to_owned()
        }
    );
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = CustomFormatFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Custom Format"
            } else {
                "Add Custom Format"
            },
            &path,
        ),
        back: format!("{}{}", ui.url_base, library.page),
        action: format!("{}{}/save", ui.url_base, library.page),
        id,
        name: text(&format["name"]),
        include_when_renaming: format["includeCustomFormatWhenRenaming"] == true,
        conditions,
        implementations: templates
            .iter()
            .map(|template| {
                (
                    text(&template["implementation"]),
                    text(&template["implementationName"]),
                )
            })
            .collect(),
        errors,
    };
    page_frame::render(&page, status)
}

async fn new_format_in(ui: &UiState, viewer: &Viewer, library: &Library) -> Response {
    let empty = json!({"id": 0, "name": "", "includeCustomFormatWhenRenaming": false, "specifications": []});
    form_page(ui, viewer, library, &empty, Vec::new()).await
}

pub async fn new_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_format_in(&ui, &viewer, &SHOWS).await
}

pub async fn new_movie_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_format_in(&ui, &viewer, &MOVIES).await
}

/// `GET /settings/music/customformats/new`.
pub async fn new_music_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_format_in(&ui, &viewer, &MUSIC).await
}

async fn edit_format_in(ui: &UiState, viewer: &Viewer, library: &Library, id: i32) -> Response {
    match ui
        .api()
        .get::<Value>(&format!("{}/customformat/{id}", library.api))
        .await
    {
        Ok(format) => form_page(ui, viewer, library, &format, Vec::new()).await,
        Err(ApiCallError::NotFound) => other_pages::not_found_page(ui, viewer, library.page),
        Err(error) => page_frame::server_error(&error),
    }
}

pub async fn edit_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_format_in(&ui, &viewer, &SHOWS, id).await
}

pub async fn edit_movie_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_format_in(&ui, &viewer, &MOVIES, id).await
}

/// `GET /settings/music/customformats/{id}`.
pub async fn edit_music_format(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_format_in(&ui, &viewer, &MUSIC, id).await
}

/// A fresh condition of `implementation`, from the schema.
fn new_condition(templates: &[Value], implementation: &str) -> Option<Value> {
    let template = templates
        .iter()
        .find(|template| template["implementation"].as_str() == Some(implementation))?;
    Some(json!({
        "name": template["implementationName"],
        "implementation": implementation,
        "negate": false,
        "required": false,
        "fields": template["fields"],
    }))
}

/// The format the form describes: its conditions rebuilt from the posted
/// ones (each over its schema fields), less the ticked "remove" ones, plus
/// one of `add` when asked.
fn read_form(posted: &Posted, templates: &[Value], add: Option<&str>) -> Value {
    let count: usize = posted
        .first("conditionCount")
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    let mut specifications = Vec::with_capacity(count + 1);
    for index in 0..count {
        let prefix = format!("spec.{index}.");
        if posted.first(&format!("{prefix}remove")).is_some() {
            continue;
        }
        let implementation = posted
            .first(&format!("{prefix}implementation"))
            .unwrap_or_default();
        let Some(mut specification) = new_condition(templates, implementation) else {
            continue;
        };
        specification["name"] = Value::String(
            posted
                .first(&format!("{prefix}name"))
                .unwrap_or_default()
                .trim()
                .to_owned(),
        );
        specification["negate"] = Value::Bool(posted.first(&format!("{prefix}negate")).is_some());
        specification["required"] =
            Value::Bool(posted.first(&format!("{prefix}required")).is_some());
        if let Some(fields) = specification["fields"].as_array_mut() {
            field_form::apply_fields(fields, posted, &format!("{prefix}field."));
        }
        specifications.push(specification);
    }
    if let Some(added) = add.and_then(|implementation| new_condition(templates, implementation)) {
        specifications.push(added);
    }
    json!({
        "id": posted.first("id").and_then(|id| id.parse::<i64>().ok()).unwrap_or(0),
        "name": posted.first("name").unwrap_or_default().trim(),
        "includeCustomFormatWhenRenaming": posted.first("includeCustomFormatWhenRenaming").is_some(),
        "specifications": specifications,
    })
}

/// `POST /settings/customformats/save`: `intent=add` adds a condition and
/// shows the form again; `intent=save` posts or puts the format.
pub async fn save(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &SHOWS, &body).await
}

/// `POST /settings/movies/customformats/save`.
pub async fn save_movie(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &MOVIES, &body).await
}

/// `POST /settings/music/customformats/save`.
pub async fn save_music(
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
    let posted = Posted(form_urlencoded::parse(body).into_owned().collect());
    let templates = match schema(ui, library).await {
        Ok(templates) => templates,
        Err(error) => return page_frame::server_error(&error),
    };
    let adding = posted.first("intent") == Some("add");
    let format = read_form(
        &posted,
        &templates,
        adding.then(|| posted.first("addImplementation").unwrap_or_default()),
    );
    if adding || posted.first("intent") == Some("refresh") {
        return form_page(ui, viewer, library, &format, Vec::new()).await;
    }
    let id = format["id"].as_i64().unwrap_or_default();
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{}/customformat/{id}", library.api))
    } else {
        (Method::POST, format!("{}/customformat", library.api))
    };
    match ui
        .api()
        .send(method, &path, Some(&format), Some(client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}{}?notice=saved", ui.url_base, library.page)).into_response()
        }
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form_page(ui, viewer, library, &format, messages).await
        }
        Err(error) => form_page(ui, viewer, library, &format, vec![error.summary()]).await,
    }
}

async fn delete_in(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    library: &Library,
    id: i32,
) -> Response {
    let path = format!("{}/customformat/{id}", library.api);
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}{}?notice=deleted", ui.url_base, library.page)).into_response()
        }
        Err(error) => list_page(ui, viewer, library, None, Some(error.summary())).await,
    }
}

/// `POST /settings/customformats/{id}/delete`.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &viewer, &client, &SHOWS, id).await
}

/// `POST /settings/movies/customformats/{id}/delete`.
pub async fn delete_movie(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &viewer, &client, &MOVIES, id).await
}

/// `POST /settings/music/customformats/{id}/delete`.
pub async fn delete_music(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &viewer, &client, &MUSIC, id).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn templates() -> Vec<Value> {
        vec![
            json!({"implementation": "ReleaseTitleSpecification", "implementationName": "Release Title",
                   "fields": [{"name": "value", "type": "textbox", "value": null}]}),
            json!({"implementation": "SizeSpecification", "implementationName": "Size",
                   "fields": [{"name": "min", "type": "number", "isFloat": true, "value": 0},
                              {"name": "max", "type": "number", "isFloat": true, "value": 0}]}),
        ]
    }

    fn posted(pairs: &[(&str, &str)]) -> Posted {
        Posted(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn the_form_keeps_adds_and_removes_conditions() {
        let form = posted(&[
            ("id", "7"),
            ("name", "x265"),
            ("conditionCount", "2"),
            ("spec.0.implementation", "ReleaseTitleSpecification"),
            ("spec.0.name", "x265"),
            ("spec.0.required", "on"),
            ("spec.0.field.value", r"(x|h)\.?265"),
            ("spec.1.implementation", "SizeSpecification"),
            ("spec.1.name", "Small"),
            ("spec.1.remove", "on"),
        ]);
        let format = read_form(&form, &templates(), Some("SizeSpecification"));
        assert_eq!(format["id"], 7);
        let specifications = format["specifications"].as_array().unwrap();
        assert_eq!(specifications.len(), 2, "one removed, one added");
        assert_eq!(specifications[0]["required"], true);
        assert_eq!(specifications[0]["negate"], false);
        assert_eq!(specifications[0]["fields"][0]["value"], r"(x|h)\.?265");
        assert_eq!(specifications[1]["implementation"], "SizeSpecification");
        assert_eq!(
            specifications[1]["name"], "Size",
            "a new condition is named after its kind"
        );
    }

    #[test]
    fn labels_mark_negated_and_required() {
        assert_eq!(
            condition_label(&json!({"name": "HDR", "negate": true, "required": true})),
            "!HDR*"
        );
    }
}
