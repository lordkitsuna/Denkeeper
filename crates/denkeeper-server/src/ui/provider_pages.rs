//! `/settings/indexers`, `/settings/downloadclients`, `/settings/connect`,
//! `/settings/importlists` and `/settings/metadata`: upstream's provider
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
use crate::ui::field_form::{self, FormField, Posted, number};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// Which provider list a page is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderKind {
    Indexers,
    DownloadClients,
    Connections,
    ImportLists,
    /// Metadata consumers (D72): one per implementation, edited only.
    Metadata,
}

impl ProviderKind {
    fn api(self) -> &'static str {
        match self {
            Self::Indexers => "/api/v5/indexer",
            Self::DownloadClients => "/api/v5/downloadclient",
            Self::Connections => "/api/v5/connection",
            Self::ImportLists => "/api/v5/importlist",
            Self::Metadata => "/api/v5/metadata",
        }
    }

    fn page(self) -> &'static str {
        match self {
            Self::Indexers => "/settings/indexers",
            Self::DownloadClients => "/settings/downloadclients",
            Self::Connections => "/settings/connect",
            Self::ImportLists => "/settings/importlists",
            Self::Metadata => "/settings/metadata",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Indexers => "Indexers",
            Self::DownloadClients => "Download Clients",
            Self::Connections => "Connect",
            Self::ImportLists => "Import Lists",
            Self::Metadata => "Metadata",
        }
    }

    fn singular(self) -> &'static str {
        match self {
            Self::Indexers => "Indexer",
            Self::DownloadClients => "Download Client",
            Self::Connections => "Connection",
            Self::ImportLists => "Import List",
            Self::Metadata => "Metadata",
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
            Self::Metadata => &[("enable", "Enable")],
            Self::ImportLists => &[
                ("enableAutomaticAdd", "Enable Automatic Add"),
                ("searchForMissingEpisodes", "Search for Missing Episodes"),
                ("seasonFolder", "Season Folder"),
            ],
            // Upstream's notification triggers, in its order and words.
            Self::Connections => &[
                ("onGrab", "On Grab"),
                ("onDownload", "On File Import"),
                ("onUpgrade", "On File Upgrade"),
                ("onImportComplete", "On Import Complete"),
                ("onRename", "On Rename"),
                ("onSeriesAdd", "On Series Add"),
                ("onSeriesDelete", "On Series Delete"),
                ("onEpisodeFileDelete", "On Episode File Delete"),
                (
                    "onEpisodeFileDeleteForUpgrade",
                    "On Episode File Delete For Upgrade",
                ),
                ("onHealthIssue", "On Health Issue"),
                ("includeHealthWarnings", "Include Health Warnings"),
                ("onHealthRestored", "On Health Restored"),
                ("onApplicationUpdate", "On Application Update"),
                (
                    "onManualInteractionRequired",
                    "On Manual Interaction Required",
                ),
            ],
        }
    }

    /// Indexers and download clients have a protocol and a priority;
    /// connections neither.
    fn has_priority(self) -> bool {
        matches!(self, Self::Indexers | Self::DownloadClients)
    }

    /// Upstream keeps one metadata consumer per implementation: nothing to
    /// add or remove.
    fn fixed(self) -> bool {
        self == Self::Metadata
    }
}

/// Messages a redirect may ask for.
fn notice(key: Option<&str>) -> Option<&'static str> {
    Some(match key? {
        "saved" => "Saved.",
        "deleted" => "Removed.",
        "synctag" => "Not saved: Keep and Tag needs a tag.",
        "syncing" => {
            "Import list sync queued. Lists synced within their minimum refresh interval wait for it."
        }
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
    /// Protocol and priority columns.
    has_priority: bool,
    here: String,
    singular: &'static str,
    /// No adding or removing.
    fixed: bool,
    notice: Option<&'static str>,
    rows: Vec<ProviderRow>,
    implementations: Vec<(String, String)>,
    /// Download clients only (D41).
    mappings: Option<Vec<crate::ui::remote_path_pages::MappingRow>>,
    /// Import lists only (D46).
    exclusions: Option<Vec<crate::ui::exclusion_pages::ExclusionRow>>,
    /// Import lists only (D47).
    list_sync: Option<crate::ui::list_sync_pages::ListSyncSection>,
    /// Indexers and download clients: their options page (D92).
    options: Option<String>,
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
    let mappings = if matches!(kind, ProviderKind::DownloadClients) {
        match crate::ui::remote_path_pages::mapping_rows(ui).await {
            Ok(rows) => Some(rows),
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        None
    };
    let exclusions = if matches!(kind, ProviderKind::ImportLists) {
        match crate::ui::exclusion_pages::exclusion_rows(ui).await {
            Ok(rows) => Some(rows),
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        None
    };
    let list_sync = if matches!(kind, ProviderKind::ImportLists) {
        match crate::ui::list_sync_pages::list_sync_section(ui).await {
            Ok(section) => Some(section),
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        None
    };
    let options = matches!(kind, ProviderKind::Indexers | ProviderKind::DownloadClients)
        .then(|| format!("{}{}/options", ui.url_base, kind.page()));
    let page = ProvidersPage {
        options,
        list_sync,
        mappings,
        exclusions,
        frame: PageFrame::new(ui, viewer, kind.title(), kind.page()),
        has_priority: kind.has_priority(),
        here: format!("{}{}", ui.url_base, kind.page()),
        singular: kind.singular(),
        fixed: kind.fixed(),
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

pub async fn connections(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::Connections, query).await
}

pub async fn import_lists(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::ImportLists, query).await
}

pub async fn metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<ListQuery>,
) -> Response {
    list(&ui, &viewer, ProviderKind::Metadata, query).await
}

pub async fn edit_metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::Metadata, id).await
}

/// `POST /settings/metadata/save`: update or test; there is no adding.
pub async fn save_metadata(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::Metadata, &body).await
}

pub async fn new_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(
        &ui,
        &viewer,
        ProviderKind::ImportLists,
        &query.implementation,
    )
    .await
}

pub async fn edit_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::ImportLists, id).await
}

/// `POST /settings/importlists/save`.
pub async fn save_import_list(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::ImportLists, &body).await
}

pub async fn delete_import_list(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::ImportLists, id).await
}

pub async fn new_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Query(query): Query<NewQuery>,
) -> Response {
    new(
        &ui,
        &viewer,
        ProviderKind::Connections,
        &query.implementation,
    )
    .await
}

pub async fn edit_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    edit(&ui, &viewer, ProviderKind::Connections, id).await
}

/// `POST /settings/connect/save`.
pub async fn save_connection(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    save(&ui, &viewer, &client, ProviderKind::Connections, &body).await
}

pub async fn delete_connection(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    delete(&ui, &client, ProviderKind::Connections, id).await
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
    has_priority: bool,
    switches: Vec<(&'static str, &'static str, bool)>,
    /// Indexers only: the client choices (id, name, selected).
    clients: Option<Vec<(i64, String, bool)>>,
    /// Import lists: the series options as selects.
    selects: Vec<SelectField>,
    fields: Vec<FormField>,
    errors: Vec<String>,
    /// A test that passed.
    tested: bool,
}

/// A select among a kind's own properties.
struct SelectField {
    name: &'static str,
    label: &'static str,
    /// (value, label, selected).
    options: Vec<(String, String, bool)>,
}

/// Upstream's choices for an import list's series options (D45).
const MONITOR_CHOICES: &[(&str, &str)] = &[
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
const NEW_ITEM_CHOICES: &[(&str, &str)] = &[("all", "All Seasons"), ("none", "None")];
const SERIES_TYPE_CHOICES: &[(&str, &str)] = &[
    ("standard", "Standard"),
    ("daily", "Daily"),
    ("anime", "Anime"),
];
const TAG_EXISTING_CHOICES: &[(&str, &str)] = &[
    ("none", "Don't tag existing series"),
    ("add", "Add the list's tags"),
    ("sync", "Sync the list's tags"),
];

fn fixed_select(
    name: &'static str,
    label: &'static str,
    choices: &[(&str, &str)],
    resource: &Value,
) -> SelectField {
    let chosen = resource[name].as_str().unwrap_or_default();
    SelectField {
        name,
        label,
        options: choices
            .iter()
            .map(|(value, text)| ((*value).to_owned(), (*text).to_owned(), *value == chosen))
            .collect(),
    }
}

/// An import list's selects: root folder and quality profile from the API,
/// the rest upstream's choices.
async fn import_list_selects(
    ui: &UiState,
    resource: &Value,
) -> Result<Vec<SelectField>, ApiCallError> {
    let folders: Vec<Value> = ui.api().get("/api/v5/rootfolder").await?;
    let profiles: Vec<Value> = ui.api().get("/api/v5/qualityprofile").await?;
    let root = resource["rootFolderPath"].as_str().unwrap_or_default();
    let profile = resource["qualityProfileId"].as_i64().unwrap_or_default();
    Ok(vec![
        SelectField {
            name: "rootFolderPath",
            label: "Root Folder",
            options: folders
                .iter()
                .map(|folder| {
                    let path = text(&folder["path"]);
                    let selected = path == root;
                    (path.clone(), path, selected)
                })
                .collect(),
        },
        SelectField {
            name: "qualityProfileId",
            label: "Quality Profile",
            options: profiles
                .iter()
                .map(|found| {
                    let id = found["id"].as_i64().unwrap_or_default();
                    (id.to_string(), text(&found["name"]), id == profile)
                })
                .collect(),
        },
        fixed_select("shouldMonitor", "Monitor", MONITOR_CHOICES, resource),
        fixed_select(
            "monitorNewItems",
            "Monitor New Seasons",
            NEW_ITEM_CHOICES,
            resource,
        ),
        fixed_select("seriesType", "Series Type", SERIES_TYPE_CHOICES, resource),
        fixed_select(
            "tagExisting",
            "Tag Existing Series",
            TAG_EXISTING_CHOICES,
            resource,
        ),
    ])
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
    let selects = if kind == ProviderKind::ImportLists {
        match import_list_selects(ui, resource).await {
            Ok(selects) => selects,
            Err(error) => return page_frame::server_error(&error),
        }
    } else {
        Vec::new()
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
        has_priority: kind.has_priority(),
        switches: kind
            .switches()
            .iter()
            .map(|(key, label)| (*key, *label, resource[*key] == true))
            .collect(),
        clients,
        selects,
        fields: field_form::form_fields(&fields, "field."),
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
                    "enable"
                        | "enableRss"
                        | "enableAutomaticSearch"
                        | "enableInteractiveSearch"
                        | "enableAutomaticAdd"
                ) {
                    resource[*key] = Value::Bool(true);
                }
            }
            if kind == ProviderKind::ImportLists {
                // Upstream's add modal's starting values.
                resource["shouldMonitor"] = Value::String("all".to_owned());
                resource["searchForMissingEpisodes"] = Value::Bool(true);
                resource["seasonFolder"] = Value::Bool(true);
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
    if kind == ProviderKind::ImportLists {
        for key in [
            "rootFolderPath",
            "shouldMonitor",
            "monitorNewItems",
            "seriesType",
            "tagExisting",
        ] {
            if let Some(value) = posted.first(key) {
                resource[key] = Value::String(value.to_owned());
            }
        }
        if let Some(profile) = posted.first("qualityProfileId") {
            resource["qualityProfileId"] = number(profile, false);
        }
    }
    if let Some(fields) = resource["fields"].as_array_mut() {
        field_form::apply_fields(fields, posted, "field.");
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
        let fields = field_form::form_fields(
            &[
                json!({"name": "apiKey", "label": "API Key", "type": "textbox", "privacy": "apiKey", "value": "********"}),
                json!({"name": "categories", "type": "select", "value": [5030, 5040]}),
                json!({"name": "addPaused", "type": "checkbox", "value": true}),
            ],
            "field.",
        );
        let controls: Vec<&str> = fields.iter().map(|field| field.control).collect();
        assert_eq!(controls, ["password", "list", "checkbox"]);
        assert_eq!(fields[1].value, "5030, 5040");
        assert!(fields[2].checked);
    }
}
