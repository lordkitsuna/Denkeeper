//! `/settings/indexers` and `/settings/downloadclients`: upstream's provider
//! settings, with each kind's form built from its API field list (step 8e2).

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde::Deserialize;
use serde_json::Value;

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which provider list a page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Indexers,
    DownloadClients,
}

impl ProviderKind {
    fn api(self) -> &'static str {
        match self {
            Self::Indexers => "/api/v5/indexer",
            Self::DownloadClients => "/api/v5/downloadclient",
        }
    }

    fn page(self) -> &'static str {
        match self {
            Self::Indexers => "/settings/indexers",
            Self::DownloadClients => "/settings/downloadclients",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Indexers => "Indexers",
            Self::DownloadClients => "Download Clients",
        }
    }

    fn singular(self) -> &'static str {
        match self {
            Self::Indexers => "Indexer",
            Self::DownloadClients => "Download Client",
        }
    }

    /// The kind's own switches (upstream's resource properties outside
    /// `fields`), as (JSON name, label).
    fn switches(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::Indexers => &[
                ("enableRss", "Enable RSS"),
                ("enableAutomaticSearch", "Enable Automatic Search"),
                ("enableInteractiveSearch", "Enable Interactive Search"),
            ],
            Self::DownloadClients => &[
                ("enable", "Enable"),
                ("removeCompletedDownloads", "Remove Completed"),
                ("removeFailedDownloads", "Remove Failed"),
            ],
        }
    }
}

/// Messages a redirect may ask for.
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "saved" => "Saved.",
        "deleted" => "Removed.",
        _ => return None,
    })
}

#[derive(Debug, Deserialize)]
pub struct ListQuery {
    notice: Option<String>,
}

// ---- List ----

#[derive(Template)]
#[template(path = "settings_providers.html")]
struct ProvidersPage {
    frame: PageFrame,
    here: String,
    singular: &'static str,
    notice: Option<&'static str>,
    rows: Vec<ProviderRow>,
    implementations: Vec<(String, String)>,
}

struct ProviderRow {
    id: i64,
    name: String,
    implementation: String,
    protocol: String,
    /// The switches that are on, as labels.
    enabled: Vec<&'static str>,
    priority: i64,
}

async fn list(ui: &UiState, viewer: &Viewer, kind: ProviderKind, query: ListQuery) -> Response {
    let api = ui.api();
    let providers: Vec<Value> = match api.get(kind.api()).await {
        Ok(providers) => providers,
        Err(error) => return page_frame::server_error(&error),
    };
    let schema: Vec<Value> = match api.get(&format!("{}/schema", kind.api())).await {
        Ok(schema) => schema,
        Err(error) => return page_frame::server_error(&error),
    };
    let rows = providers
        .iter()
        .map(|provider| ProviderRow {
            id: provider["id"].as_i64().unwrap_or_default(),
            name: text(&provider["name"]),
            implementation: text(&provider["implementationName"]),
            protocol: text(&provider["protocol"]),
            enabled: kind
                .switches()
                .iter()
                .filter(|(key, _)| provider[*key] == true)
                .map(|(_, label)| *label)
                .collect(),
            priority: provider["priority"].as_i64().unwrap_or_default(),
        })
        .collect();
    let implementations = schema
        .iter()
        .map(|template| {
            (
                text(&template["implementation"]),
                text(&template["implementationName"]),
            )
        })
        .collect();
    let page = ProvidersPage {
        frame: PageFrame::new(ui, viewer, kind.title(), kind.page()),
        here: format!("{}{}", ui.url_base, kind.page()),
        singular: kind.singular(),
        notice: notice(query.notice.as_deref()),
        rows,
        implementations,
    };
    page_frame::render(&page, StatusCode::OK)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

pub async fn indexers(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::Indexers, query).await
}

pub async fn download_clients(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::DownloadClients, query).await
}

// ---- Form ----

#[derive(Template)]
#[template(path = "settings_provider_form.html")]
struct ProviderFormPage {
    frame: PageFrame,
    /// The list page, with the URL base.
    back: String,
    /// Where the form posts.
    action: String,
    singular: &'static str,
    id: i64,
    implementation: String,
    implementation_name: String,
    info_link: String,
    name: String,
    priority: i64,
    switches: Vec<(&'static str, &'static str, bool)>,
    /// Indexers only: the client choices (id, name, selected).
    clients: Option<Vec<(i64, String, bool)>>,
    fields: Vec<FormField>,
    errors: Vec<String>,
    /// A test that passed.
    tested: bool,
}

struct FormField {
    /// The input's name: `field.` and the API's field name.
    input: String,
    label: String,
    help: String,
    /// `text`, `password`, `number`, `checkbox`, `select`, `multiselect` or
    /// `list` (comma-separated numbers or words).
    control: &'static str,
    value: String,
    checked: bool,
    advanced: bool,
    options: Vec<(String, String, bool)>,
    step: &'static str,
}

/// The form's controls for the API's fields.
fn form_fields(fields: &[Value]) -> Vec<FormField> {
    let mut controls = Vec::with_capacity(fields.len());
    for field in fields {
        if field["hidden"].as_str() == Some("hidden") {
            continue;
        }
        let kind = field["type"].as_str().unwrap_or("textbox");
        let value = &field["value"];
        let private = field["privacy"]
            .as_str()
            .is_some_and(|privacy| privacy != "normal");
        let options: Vec<(String, String, bool)> = field["selectOptions"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|option| {
                let option_value = &option["value"];
                let selected = match value {
                    Value::Array(chosen) => chosen.contains(option_value),
                    other => other == option_value,
                };
                (option_value.to_string(), text(&option["name"]), selected)
            })
            .collect();
        let control = match (kind, value, options.is_empty()) {
            ("checkbox", _, _) => "checkbox",
            ("select", Value::Array(_), false) => "multiselect",
            ("select", _, false) => "select",
            ("select" | "tag", _, true) => "list",
            ("number", _, _) => "number",
            _ if private || kind == "password" => "password",
            _ => "text",
        };
        let shown = match value {
            Value::Null => String::new(),
            Value::String(text) => text.clone(),
            Value::Array(items) => items
                .iter()
                .map(|item| {
                    item.as_str()
                        .map_or_else(|| item.to_string(), str::to_owned)
                })
                .collect::<Vec<_>>()
                .join(", "),
            other => other.to_string(),
        };
        controls.push(FormField {
            input: format!("field.{}", text(&field["name"])),
            label: text(&field["label"]),
            help: text(&field["helpText"]),
            control,
            checked: value == &Value::Bool(true),
            value: shown,
            advanced: field["advanced"] == true,
            options,
            step: if field["isFloat"] == true { "any" } else { "1" },
        });
    }
    controls
}

async fn form_page(
    ui: &UiState,
    viewer: &Viewer,
    kind: ProviderKind,
    resource: &Value,
    errors: Vec<String>,
    tested: bool,
) -> Response {
    let id = resource["id"].as_i64().unwrap_or_default();
    let clients = if kind == ProviderKind::Indexers {
        let clients: Vec<Value> = match ui.api().get(ProviderKind::DownloadClients.api()).await {
            Ok(clients) => clients,
            Err(error) => return page_frame::server_error(&error),
        };
        let chosen = resource["downloadClientId"].as_i64().unwrap_or_default();
        let mut choices = vec![(0, "Any".to_owned(), chosen == 0)];
        for client in clients {
            let client_id = client["id"].as_i64().unwrap_or_default();
            choices.push((client_id, text(&client["name"]), client_id == chosen));
        }
        Some(choices)
    } else {
        None
    };
    let fields: Vec<Value> = resource["fields"].as_array().cloned().unwrap_or_default();
    let path = format!(
        "{}/{}",
        kind.page(),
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
    let page = ProviderFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            &format!(
                "{} - {}",
                kind.singular(),
                text(&resource["implementationName"])
            ),
            &path,
        ),
        back: format!("{}{}", ui.url_base, kind.page()),
        action: format!("{}{}/save", ui.url_base, kind.page()),
        singular: kind.singular(),
        id,
        implementation: text(&resource["implementation"]),
        implementation_name: text(&resource["implementationName"]),
        info_link: text(&resource["infoLink"]),
        name: text(&resource["name"]),
        priority: resource["priority"].as_i64().unwrap_or(25),
        switches: kind
            .switches()
            .iter()
            .map(|(key, label)| (*key, *label, resource[*key] == true))
            .collect(),
        clients,
        fields: form_fields(&fields),
        errors,
        tested,
    };
    page_frame::render(&page, status)
}

/// The schema entry for `implementation`, as upstream's "add" starts from.
async fn template(
    ui: &UiState,
    kind: ProviderKind,
    implementation: &str,
) -> Result<Option<Value>, ApiCallError> {
    let schema: Vec<Value> = ui.api().get(&format!("{}/schema", kind.api())).await?;
    Ok(schema
        .into_iter()
        .find(|entry| entry["implementation"].as_str() == Some(implementation)))
}

#[derive(Debug, Deserialize)]
pub struct NewQuery {
    implementation: String,
}

async fn new(ui: &UiState, viewer: &Viewer, kind: ProviderKind, implementation: &str) -> Response {
    match template(ui, kind, implementation).await {
        Ok(Some(mut resource)) => {
            // Upstream enables a new provider's switches by default.
            for (key, _) in kind.switches() {
                if matches!(
                    *key,
                    "enable" | "enableRss" | "enableAutomaticSearch" | "enableInteractiveSearch"
                ) {
                    resource[*key] = Value::Bool(true);
                }
            }
            form_page(ui, viewer, kind, &resource, Vec::new(), false).await
        }
        Ok(None) => other_pages::not_found_page(ui, viewer, kind.page()),
        Err(error) => page_frame::server_error(&error),
    }
}

async fn edit(ui: &UiState, viewer: &Viewer, kind: ProviderKind, id: i32) -> Response {
    match ui.api().get::<Value>(&format!("{}/{id}", kind.api())).await {
        Ok(resource) => form_page(ui, viewer, kind, &resource, Vec::new(), false).await,
        Err(ApiCallError::NotFound) => other_pages::not_found_page(ui, viewer, kind.page()),
        Err(error) => page_frame::server_error(&error),
    }
}

pub async fn new_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(&ui, &viewer, ProviderKind::Indexers, &query.implementation).await
}

pub async fn new_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(
        &ui,
        &viewer,
        ProviderKind::DownloadClients,
        &query.implementation,
    )
    .await
}

pub async fn edit_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::Indexers, id).await
}

pub async fn edit_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::DownloadClients, id).await
}

/// The posted form, read by hand: multi-selects repeat their name, which
/// `Form` into a struct can't hold.
struct Posted(Vec<(String, String)>);

impl Posted {
    fn first(&self, name: &str) -> Option<&str> {
        self.0
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    fn all(&self, name: &str) -> Vec<&str> {
        self.0
            .iter()
            .filter(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
            .collect()
    }
}

/// A number from a form, as the field expects it; empty is `null`.
fn number(text: &str, float: bool) -> Value {
    let text = text.trim();
    if text.is_empty() {
        return Value::Null;
    }
    if float {
        text.parse::<f64>()
            .ok()
            .map_or(Value::String(text.to_owned()), Value::from)
    } else {
        text.parse::<i64>()
            .map_or_else(|_| Value::String(text.to_owned()), Value::from)
    }
}

/// A list entry: a number when it reads as one (categories), else text.
fn list_item(text: &str) -> Value {
    text.parse::<i64>()
        .map_or_else(|_| Value::String(text.to_owned()), Value::from)
}

/// Writes the posted values into `resource`, field by field as each field's
/// type reads them.
fn apply_form(resource: &mut Value, kind: ProviderKind, posted: &Posted) {
    if let Some(name) = posted.first("name") {
        resource["name"] = Value::String(name.trim().to_owned());
    }
    if let Some(priority) = posted.first("priority") {
        resource["priority"] = number(priority, false);
    }
    for (key, _) in kind.switches() {
        resource[*key] = Value::Bool(posted.first(key).is_some());
    }
    if kind == ProviderKind::Indexers
        && let Some(client) = posted.first("downloadClientId")
    {
        resource["downloadClientId"] = number(client, false);
    }
    let Some(fields) = resource["fields"].as_array_mut() else {
        return;
    };
    for field in fields {
        let input = format!("field.{}", text(&field["name"]));
        let kind = field["type"].as_str().unwrap_or("textbox").to_owned();
        let has_options = field["selectOptions"]
            .as_array()
            .is_some_and(|options| !options.is_empty());
        let is_list = field["value"].is_array() || (kind == "tag");
        let new_value = match kind.as_str() {
            "checkbox" => Value::Bool(posted.first(&input).is_some()),
            "select" if has_options && is_list => {
                Value::Array(posted.all(&input).into_iter().map(list_item).collect())
            }
            "select" if has_options => number(posted.first(&input).unwrap_or_default(), false),
            "select" | "tag" => Value::Array(
                posted
                    .first(&input)
                    .unwrap_or_default()
                    .split(',')
                    .map(str::trim)
                    .filter(|item| !item.is_empty())
                    .map(list_item)
                    .collect(),
            ),
            "number" => number(
                posted.first(&input).unwrap_or_default(),
                field["isFloat"] == true,
            ),
            _ => match posted.first(&input) {
                Some(value) => Value::String(value.to_owned()),
                None => continue,
            },
        };
        field["value"] = new_value;
    }
}

async fn save(
    ui: &UiState,
    viewer: &Viewer,
    client: &ClientInfo,
    kind: ProviderKind,
    body: &Bytes,
) -> Response {
    let posted = Posted(form_urlencoded::parse(body).into_owned().collect());
    let id: i32 = posted
        .first("id")
        .and_then(|id| id.parse().ok())
        .unwrap_or(0);
    let base = if id > 0 {
        ui.api()
            .get::<Value>(&format!("{}/{id}", kind.api()))
            .await
            .map(Some)
    } else {
        template(ui, kind, posted.first("implementation").unwrap_or_default()).await
    };
    let mut resource = match base {
        Ok(Some(resource)) => resource,
        Ok(None) | Err(ApiCallError::NotFound) => {
            return other_pages::not_found_page(ui, viewer, kind.page());
        }
        Err(error) => return page_frame::server_error(&error),
    };
    apply_form(&mut resource, kind, &posted);
    if let Value::Object(map) = &mut resource {
        // Presets are part of the schema entry, not of a provider.
        map.remove("presets");
    }
    let testing = posted.first("intent") == Some("test");
    let (method, path) = match (testing, id) {
        (true, _) => (Method::POST, format!("{}/test", kind.api())),
        (false, 0) => (Method::POST, kind.api().to_owned()),
        (false, id) => (Method::PUT, format!("{}/{id}", kind.api())),
    };
    match ui
        .api()
        .send(method, &path, Some(&resource), Some(client))
        .await
    {
        Ok(_) if testing => form_page(ui, viewer, kind, &resource, Vec::new(), true).await,
        Ok(_) => {
            Redirect::to(&format!("{}{}?notice=saved", ui.url_base, kind.page())).into_response()
        }
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form_page(ui, viewer, kind, &resource, messages, false).await
        }
        Err(error) => form_page(ui, viewer, kind, &resource, vec![error.summary()], false).await,
    }
}

/// `POST /settings/indexers/save`: add, update or (with `intent=test`) test.
pub async fn save_indexer(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::Indexers, &body).await
}

/// `POST /settings/downloadclients/save`.
pub async fn save_download_client(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::DownloadClients, &body).await
}

async fn delete(ui: &UiState, client: &ClientInfo, kind: ProviderKind, id: i32) -> Response {
    let path = format!("{}/{id}", kind.api());
    match ui
        .api()
        .send(Method::DELETE, &path, None, Some(client))
        .await
    {
        Ok(_) => {
            Redirect::to(&format!("{}{}?notice=deleted", ui.url_base, kind.page())).into_response()
        }
        Err(error) => (StatusCode::BAD_REQUEST, error.summary()).into_response(),
    }
}

pub async fn delete_indexer(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::Indexers, id).await
}

pub async fn delete_download_client(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::DownloadClients, id).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn form_values_become_the_fields_types() {
        let mut resource = json!({
            "name": "old", "priority": 25, "enableRss": true,
            "fields": [
                {"name": "baseUrl", "type": "textbox", "value": "http://a"},
                {"name": "apiKey", "type": "textbox", "privacy": "apiKey", "value": "********"},
                {"name": "categories", "type": "select", "value": [5030]},
                {"name": "minimumSeeders", "type": "number", "value": 1},
                {"name": "seedCriteria.seedRatio", "type": "number", "isFloat": true, "value": null},
                {"name": "addPaused", "type": "checkbox", "value": true},
                {"name": "olderTvPriority", "type": "select", "value": 0,
                 "selectOptions": [{"value": 0, "name": "Last"}, {"value": 1, "name": "First"}]}
            ]
        });
        let posted = Posted(
            [
                ("name", "Jackett"),
                ("priority", "10"),
                ("enableAutomaticSearch", "on"),
                ("field.baseUrl", "http://jackett:9117/api"),
                ("field.apiKey", "********"),
                ("field.categories", "5030, 5040"),
                ("field.minimumSeeders", ""),
                ("field.seedCriteria.seedRatio", "1.5"),
                ("field.olderTvPriority", "1"),
            ]
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value.to_owned()))
            .collect(),
        );
        apply_form(&mut resource, ProviderKind::Indexers, &posted);
        assert_eq!(resource["name"], "Jackett");
        assert_eq!(resource["priority"], 10);
        assert_eq!(resource["enableRss"], false, "an unticked box is off");
        assert_eq!(resource["enableAutomaticSearch"], true);
        let fields = &resource["fields"];
        assert_eq!(fields[0]["value"], "http://jackett:9117/api");
        assert_eq!(
            fields[1]["value"], "********",
            "the mask goes back, so the key stays"
        );
        assert_eq!(fields[2]["value"], json!([5030, 5040]));
        assert_eq!(fields[3]["value"], Value::Null);
        assert_eq!(fields[4]["value"], 1.5);
        assert_eq!(fields[5]["value"], false);
        assert_eq!(fields[6]["value"], 1);
    }

    #[test]
    fn fields_get_their_controls() {
        let fields = form_fields(&[
            json!({"name": "apiKey", "label": "API Key", "type": "textbox", "privacy": "apiKey", "value": "********"}),
            json!({"name": "categories", "type": "select", "value": [5030, 5040]}),
            json!({"name": "addPaused", "type": "checkbox", "value": true}),
        ]);
        let controls: Vec<&str> = fields.iter().map(|field| field.control).collect();
        assert_eq!(controls, ["password", "list", "checkbox"]);
        assert_eq!(fields[1].value, "5030, 5040");
        assert!(fields[2].checked);
    }
}
