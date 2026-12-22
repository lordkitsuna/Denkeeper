//! Auto tagging rules on Settings > Tags (D122), through
//! `/api/v5/autotagging`. Upstream: `frontend/src/Settings/Tags/AutoTagging`.
//! Conditions are added and removed by submitting the form, as the custom
//! formats' are; the quality profile, root folder and tag fields become
//! selects filled here, as upstream's inputs fill them. The movies' rules
//! (D173) have their own forms over `/api/v3/autotagging` (D174), the
//! music's over `/api/v1/autotagging` (D177).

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
use crate::ui::field_form::{self, FormField, Posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

const PAGE: &str = "/settings/tags";

/// Whose rules a page shows: the API, the forms' path, the tag field's
/// type, what the rules tag (with its article) and whether its
/// conditions name metadata profiles.
pub struct RuleLibrary {
    api: &'static str,
    form: &'static str,
    tag_kind: &'static str,
    thing: &'static str,
    metadata_profiles: bool,
}

pub const SHOWS: RuleLibrary = RuleLibrary {
    api: "/api/v5",
    form: "/settings/tags/autotagging",
    tag_kind: "seriesTag",
    thing: "A series",
    metadata_profiles: false,
};

pub const MOVIES: RuleLibrary = RuleLibrary {
    api: "/api/v3",
    form: "/settings/tags/movieautotagging",
    tag_kind: "movieTag",
    thing: "A movie",
    metadata_profiles: false,
};

pub const MUSIC: RuleLibrary = RuleLibrary {
    api: "/api/v1",
    form: "/settings/tags/musicautotagging",
    tag_kind: "artistTag",
    thing: "An artist",
    metadata_profiles: true,
};

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// A condition's label on a rule's card, upstream's kinds: `danger` when
/// negated, `success` when required, else plain.
pub struct ConditionLabel {
    pub name: String,
    pub kind: &'static str,
}

/// One rule's card on the Tags page.
pub struct AutoTagCard {
    pub id: i64,
    /// The rule's form, without the URL base.
    pub href: String,
    pub name: String,
    pub tags: Vec<String>,
    pub conditions: Vec<ConditionLabel>,
}

/// A library's rules' cards, by id, with tag labels from `labels`.
///
/// # Errors
/// The API's answer.
pub async fn auto_tag_cards(
    ui: &UiState,
    labels: &HashMap<i64, String>,
    library: &RuleLibrary,
) -> Result<Vec<AutoTagCard>, ApiCallError> {
    let rules: Vec<Value> = ui
        .api()
        .get(&format!("{}/autotagging", library.api))
        .await?;
    Ok(rules
        .iter()
        .map(|rule| AutoTagCard {
            id: rule["id"].as_i64().unwrap_or_default(),
            href: format!(
                "{}/{}",
                library.form,
                rule["id"].as_i64().unwrap_or_default()
            ),
            name: text(&rule["name"]),
            tags: rule["tags"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_i64)
                .map(|id| labels.get(&id).cloned().unwrap_or_else(|| id.to_string()))
                .collect(),
            conditions: rule["specifications"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|condition| ConditionLabel {
                    name: text(&condition["name"]),
                    kind: if condition["negate"] == true {
                        "danger"
                    } else if condition["required"] == true {
                        "success"
                    } else {
                        "muted"
                    },
                })
                .collect(),
        })
        .collect())
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_auto_tag_form.html")]
struct AutoTagFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    /// The rule's delete action, URL base included.
    delete_action: String,
    /// What the rules tag: `series` or `movie`.
    thing: &'static str,
    id: i64,
    name: String,
    remove_tags_automatically: bool,
    tags: String,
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

/// Options for upstream's input types the API leaves for the page to
/// fill: quality profiles, root folders and tags, as `{value, name}`.
struct Choices {
    profiles: Vec<Value>,
    metadata_profiles: Vec<Value>,
    root_folders: Vec<Value>,
    tags: Vec<Value>,
}

async fn choices(ui: &UiState, library: &RuleLibrary) -> Result<Choices, ApiCallError> {
    let named = |items: Vec<Value>, value: &str, name: &str| -> Vec<Value> {
        items
            .iter()
            .map(|item| json!({"value": item[value], "name": item[name]}))
            .collect()
    };
    let profiles: Vec<Value> = ui
        .api()
        .get(&format!("{}/qualityprofile", library.api))
        .await?;
    let root_folders: Vec<Value> = ui.api().get(&format!("{}/rootfolder", library.api)).await?;
    let metadata_profiles: Vec<Value> = if library.metadata_profiles {
        ui.api()
            .get(&format!("{}/metadataprofile", library.api))
            .await?
    } else {
        Vec::new()
    };
    let tags: Vec<Value> = ui.api().get("/api/v5/tag").await?;
    Ok(Choices {
        profiles: named(profiles, "id", "name"),
        metadata_profiles: named(metadata_profiles, "id", "name"),
        root_folders: named(root_folders, "path", "path"),
        tags: named(tags, "id", "label"),
    })
}

/// The schema with the page's own inputs: those field types as selects.
async fn schema(ui: &UiState, library: &RuleLibrary) -> Result<Vec<Value>, ApiCallError> {
    let mut templates: Vec<Value> = ui
        .api()
        .get(&format!("{}/autotagging/schema", library.api))
        .await?;
    let choices = choices(ui, library).await?;
    for template in &mut templates {
        for field in template["fields"].as_array_mut().into_iter().flatten() {
            let options = match field["type"].as_str() {
                Some("qualityProfile") => &choices.profiles,
                Some("metadataProfile") => &choices.metadata_profiles,
                Some("rootFolder") => &choices.root_folders,
                Some(kind) if kind == library.tag_kind => &choices.tags,
                _ => continue,
            };
            field["selectOptions"] = Value::from(options.clone());
            field["type"] = json!("select");
        }
    }
    Ok(templates)
}

/// `rule`'s conditions over the schema's fields, so each has the page's
/// inputs whatever the API sent.
fn with_schema_fields(rule: &mut Value, templates: &[Value]) {
    for condition in rule["specifications"].as_array_mut().into_iter().flatten() {
        let Some(template) = templates
            .iter()
            .find(|template| template["implementation"] == condition["implementation"])
        else {
            continue;
        };
        let mut fields = template["fields"].clone();
        for field in fields.as_array_mut().into_iter().flatten() {
            if let Some(sent) = condition["fields"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|sent| sent["name"] == field["name"])
            {
                field["value"] = sent["value"].clone();
            }
        }
        condition["fields"] = fields;
    }
}

fn form_page(
    ui: &UiState,
    viewer: &Viewer,
    library: &RuleLibrary,
    templates: &[Value],
    rule: &Value,
    tags: String,
    errors: Vec<String>,
) -> Response {
    let id = rule["id"].as_i64().unwrap_or_default();
    let conditions = rule["specifications"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(index, condition)| {
            let implementation = text(&condition["implementation"]);
            let implementation_name = templates
                .iter()
                .find(|template| {
                    template["implementation"].as_str() == Some(implementation.as_str())
                })
                .map_or_else(
                    || implementation.clone(),
                    |template| text(&template["implementationName"]),
                );
            let fields: Vec<Value> = condition["fields"].as_array().cloned().unwrap_or_default();
            ConditionForm {
                index,
                implementation,
                implementation_name,
                name: text(&condition["name"]),
                negate: condition["negate"] == true,
                required: condition["required"] == true,
                fields: field_form::form_fields(&fields, &format!("spec.{index}.field.")),
            }
        })
        .collect();
    let form = library.form;
    let path = if id > 0 {
        format!("{form}/{id}")
    } else {
        format!("{form}/new")
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    let page = AutoTagFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Auto Tag"
            } else {
                "Add Auto Tag"
            },
            &path,
        ),
        back: format!("{}{PAGE}", ui.url_base),
        action: format!("{}{form}/save", ui.url_base),
        delete_action: format!("{}{form}/{id}/delete", ui.url_base),
        thing: library.thing,
        id,
        name: text(&rule["name"]),
        remove_tags_automatically: rule["removeTagsAutomatically"] == true,
        tags,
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

/// `GET /settings/tags/autotagging/new`.
pub async fn new_rule(State(ui): State<UiState>, Extension(viewer): Extension<Viewer>) -> Response {
    new_in(&ui, &viewer, &SHOWS).await
}

/// `GET /settings/tags/movieautotagging/new`.
pub async fn new_movie_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_in(&ui, &viewer, &MOVIES).await
}

/// `GET /settings/tags/musicautotagging/new`.
pub async fn new_music_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    new_in(&ui, &viewer, &MUSIC).await
}

async fn new_in(ui: &UiState, viewer: &Viewer, library: &RuleLibrary) -> Response {
    let templates = match schema(ui, library).await {
        Ok(templates) => templates,
        Err(error) => return page_frame::server_error(&error),
    };
    let empty = json!({"id": 0, "name": "", "removeTagsAutomatically": false, "tags": [], "specifications": []});
    form_page(
        ui,
        viewer,
        library,
        &templates,
        &empty,
        String::new(),
        Vec::new(),
    )
}

/// `GET /settings/tags/autotagging/{id}`.
pub async fn edit_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &SHOWS, id).await
}

/// `GET /settings/tags/movieautotagging/{id}`.
pub async fn edit_movie_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MOVIES, id).await
}

/// `GET /settings/tags/musicautotagging/{id}`.
pub async fn edit_music_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit_in(&ui, &viewer, &MUSIC, id).await
}

async fn edit_in(ui: &UiState, viewer: &Viewer, library: &RuleLibrary, id: i32) -> Response {
    let mut rule = match ui
        .api()
        .get::<Value>(&format!("{}/autotagging/{id}", library.api))
        .await
    {
        Ok(rule) => rule,
        Err(ApiCallError::NotFound) => return other_pages::not_found_page(ui, viewer, PAGE),
        Err(error) => return page_frame::server_error(&error),
    };
    let (templates, labels) = match (schema(ui, library).await, tag_labels(ui).await) {
        (Ok(templates), Ok(labels)) => (templates, labels),
        (Err(error), _) | (_, Err(error)) => return page_frame::server_error(&error),
    };
    with_schema_fields(&mut rule, &templates);
    let tags = rule["tags"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .filter_map(|id| labels.get(&id).cloned())
        .collect::<Vec<_>>()
        .join(", ");
    form_page(ui, viewer, library, &templates, &rule, tags, Vec::new())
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

/// The rule the form describes (tags not yet read): conditions rebuilt
/// over their schema fields, less the ticked "remove" ones, plus one of
/// `add` when asked.
fn read_form(posted: &Posted, templates: &[Value], add: Option<&str>) -> Value {
    let count: usize = posted
        .first("conditionCount")
        .and_then(|count| count.parse().ok())
        .unwrap_or(0);
    let mut conditions = Vec::with_capacity(count + 1);
    for index in 0..count {
        let prefix = format!("spec.{index}.");
        if posted.first(&format!("{prefix}remove")).is_some() {
            continue;
        }
        let implementation = posted
            .first(&format!("{prefix}implementation"))
            .unwrap_or_default();
        let Some(mut condition) = new_condition(templates, implementation) else {
            continue;
        };
        condition["name"] = Value::String(
            posted
                .first(&format!("{prefix}name"))
                .unwrap_or_default()
                .trim()
                .to_owned(),
        );
        condition["negate"] = Value::Bool(posted.first(&format!("{prefix}negate")).is_some());
        condition["required"] = Value::Bool(posted.first(&format!("{prefix}required")).is_some());
        if let Some(fields) = condition["fields"].as_array_mut() {
            field_form::apply_fields(fields, posted, &format!("{prefix}field."));
        }
        conditions.push(condition);
    }
    if let Some(added) = add.and_then(|implementation| new_condition(templates, implementation)) {
        conditions.push(added);
    }
    json!({
        "id": posted.first("id").and_then(|id| id.parse::<i64>().ok()).unwrap_or(0),
        "name": posted.first("name").unwrap_or_default().trim(),
        "removeTagsAutomatically": posted.first("removeTagsAutomatically").is_some(),
        "tags": [],
        "specifications": conditions,
    })
}

/// `POST /settings/tags/autotagging/save`: `intent=add` adds a condition
/// and shows the form again; `intent=save` posts or puts the rule, its
/// tags typed as labels (new ones created).
pub async fn save(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &SHOWS, &body).await
}

/// `POST /settings/tags/movieautotagging/save`.
pub async fn save_movie_rule(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save_in(&ui, &viewer, &client, &MOVIES, &body).await
}

/// `POST /settings/tags/musicautotagging/save`.
pub async fn save_music_rule(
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
    library: &RuleLibrary,
    body: &Bytes,
) -> Response {
    let posted = Posted(form_urlencoded::parse(body).into_owned().collect());
    let templates = match schema(ui, library).await {
        Ok(templates) => templates,
        Err(error) => return page_frame::server_error(&error),
    };
    let tags = posted.first("tags").unwrap_or_default().trim().to_owned();
    let adding = posted.first("intent") == Some("add");
    let mut rule = read_form(
        &posted,
        &templates,
        adding.then(|| posted.first("addImplementation").unwrap_or_default()),
    );
    if adding {
        return form_page(ui, viewer, library, &templates, &rule, tags, Vec::new());
    }
    match tag_ids_for(ui, client, &tags).await {
        Ok(ids) => rule["tags"] = Value::from(ids),
        Err(errors) => return form_page(ui, viewer, library, &templates, &rule, tags, errors),
    }
    let id = rule["id"].as_i64().unwrap_or_default();
    let api = library.api;
    let (method, path) = if id > 0 {
        (Method::PUT, format!("{api}/autotagging/{id}"))
    } else {
        (Method::POST, format!("{api}/autotagging"))
    };
    match ui
        .api()
        .send(method, &path, Some(&rule), Some(client))
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{PAGE}?notice=ruleSaved", ui.url_base)).into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form_page(ui, viewer, library, &templates, &rule, tags, messages)
        }
        Err(error) => form_page(
            ui,
            viewer,
            library,
            &templates,
            &rule,
            tags,
            vec![error.summary()],
        ),
    }
}

/// `POST /settings/tags/autotagging/{id}/delete`.
pub async fn delete(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &SHOWS, id).await
}

/// `POST /settings/tags/movieautotagging/{id}/delete`.
pub async fn delete_movie_rule(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MOVIES, id).await
}

/// `POST /settings/tags/musicautotagging/{id}/delete`.
pub async fn delete_music_rule(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete_in(&ui, &client, &MUSIC, id).await
}

async fn delete_in(ui: &UiState, client: &ClientInfo, library: &RuleLibrary, id: i32) -> Response {
    match ui
        .api()
        .send(
            Method::DELETE,
            &format!("{}/autotagging/{id}", library.api),
            None,
            Some(client),
        )
        .await
    {
        Ok(_) => Redirect::to(&format!("{}{PAGE}?notice=ruleDeleted", ui.url_base)).into_response(),
        Err(error) => page_frame::server_error(&error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn templates() -> Vec<Value> {
        vec![
            json!({"implementation": "GenreSpecification", "implementationName": "Genre",
                   "fields": [{"name": "value", "type": "tag"}]}),
            json!({"implementation": "RootFolderSpecification", "implementationName": "Root Folder",
                   "fields": [{"name": "value", "type": "select",
                               "selectOptions": [{"value": "/tv", "name": "/tv"}]}]}),
        ]
    }

    #[test]
    fn the_form_reads_conditions_and_their_fields() {
        let form = Posted(
            [
                ("id", "3"),
                ("name", "Dramas"),
                ("removeTagsAutomatically", "on"),
                ("conditionCount", "2"),
                ("spec.0.implementation", "GenreSpecification"),
                ("spec.0.name", "Drama"),
                ("spec.0.negate", "on"),
                ("spec.0.field.value", "Drama, Crime"),
                ("spec.1.implementation", "RootFolderSpecification"),
                ("spec.1.name", "TV"),
                ("spec.1.field.value", "/tv"),
            ]
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect(),
        );
        let rule = read_form(&form, &templates(), Some("GenreSpecification"));
        assert_eq!(rule["id"], 3);
        assert_eq!(rule["removeTagsAutomatically"], true);
        let conditions = rule["specifications"].as_array().unwrap();
        assert_eq!(conditions.len(), 3);
        assert_eq!(conditions[0]["negate"], true);
        assert_eq!(
            conditions[0]["fields"][0]["value"],
            json!(["Drama", "Crime"])
        );
        assert_eq!(conditions[1]["fields"][0]["value"], "/tv");
        assert_eq!(conditions[2]["name"], "Genre");
    }

    #[test]
    fn stored_values_go_into_the_pages_fields() {
        let mut rule = json!({"specifications": [{
            "implementation": "RootFolderSpecification",
            "fields": [{"name": "value", "type": "rootFolder", "value": "/tv"}],
        }]});
        with_schema_fields(&mut rule, &templates());
        let field = &rule["specifications"][0]["fields"][0];
        assert_eq!(
            (field["type"].as_str(), field["value"].as_str()),
            (Some("select"), Some("/tv"))
        );
    }
}
