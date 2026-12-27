//! Remote path mappings under Settings > Download Clients (D41), through
//! `/api/v5/remotepathmapping`. Upstream:
//! `frontend/src/Settings/DownloadClients/RemotePathMappings`.

use askama::Template;
use axum::Extension;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{Method, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use serde_json::{Value, json};

use crate::client_info::ClientInfo;
use crate::ui::api_client::ApiCallError;
use crate::ui::delay_profile_pages::{field, number, posted};
use crate::ui::other_pages;
use crate::ui::page_frame::{self, PageFrame};
use crate::ui::ui_access::Viewer;
use crate::ui::ui_state::UiState;

/// One row of the download clients page's mapping table.
pub struct MappingRow {
    pub id: i64,
    pub host: String,
    pub remote_path: String,
    pub local_path: String,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// The rows, by id.
///
/// # Errors
/// The API's answer.
pub async fn mapping_rows(ui: &UiState) -> Result<Vec<MappingRow>, ApiCallError> {
    let mappings: Vec<Value> = ui.api().get("/api/v5/remotepathmapping").await?;
    Ok(mappings
        .iter()
        .map(|mapping| MappingRow {
            id: mapping["id"].as_i64().unwrap_or_default(),
            host: text(&mapping["host"]),
            remote_path: text(&mapping["remotePath"]),
            local_path: text(&mapping["localPath"]),
        })
        .collect())
}

#[derive(Template)]
#[template(path = "settings_remote_path_form.html")]
struct MappingFormPage {
    frame: PageFrame,
    back: String,
    action: String,
    id: i64,
    host: String,
    remote_path: String,
    local_path: String,
    /// The download clients' hosts, offered as suggestions.
    hosts: Vec<String>,
    errors: Vec<String>,
}

async fn form(ui: &UiState, viewer: &Viewer, mapping: &Value, errors: Vec<String>) -> Response {
    let id = mapping["id"].as_i64().unwrap_or_default();
    let path = if id > 0 {
        format!("/settings/downloadclients/remotepath/{id}")
    } else {
        "/settings/downloadclients/remotepath/new".to_owned()
    };
    let clients: Vec<Value> = match ui.api().get("/api/v5/downloadclient").await {
        Ok(clients) => clients,
        Err(error) => return page_frame::server_error(&error),
    };
    let mut hosts: Vec<String> = clients
        .iter()
        .flat_map(|client| client["fields"].as_array().into_iter().flatten())
        .filter(|field| field["name"] == "host")
        .filter_map(|field| field["value"].as_str())
        .filter(|host| !host.is_empty())
        .map(str::to_owned)
        .collect();
    hosts.sort();
    hosts.dedup();
    let page = MappingFormPage {
        frame: PageFrame::new(
            ui,
            viewer,
            if id > 0 {
                "Edit Remote Path Mapping"
            } else {
                "Add Remote Path Mapping"
            },
            &path,
        ),
        back: format!("{}/settings/downloadclients", ui.url_base),
        action: format!("{}/settings/downloadclients/remotepath/save", ui.url_base),
        id,
        host: text(&mapping["host"]),
        remote_path: text(&mapping["remotePath"]),
        local_path: text(&mapping["localPath"]),
        hosts,
        errors: errors.clone(),
    };
    let status = if errors.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::BAD_REQUEST
    };
    page_frame::render(&page, status)
}

pub async fn new_mapping(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
) -> Response {
    let blank = json!({"id": 0, "host": "", "remotePath": "", "localPath": ""});
    form(&ui, &viewer, &blank, Vec::new()).await
}

pub async fn edit_mapping(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Path(id): Path<i32>,
) -> Response {
    match ui
        .api()
        .get::<Value>(&format!("/api/v5/remotepathmapping/{id}"))
        .await
    {
        Ok(mapping) => form(&ui, &viewer, &mapping, Vec::new()).await,
        Err(ApiCallError::NotFound) => {
            other_pages::not_found_page(&ui, &viewer, "/settings/downloadclients")
        }
        Err(error) => page_frame::server_error(&error),
    }
}

/// `POST /settings/downloadclients/remotepath/save`.
pub async fn save_mapping(
    State(ui): State<UiState>,
    Extension(viewer): Extension<Viewer>,
    Extension(client): Extension<ClientInfo>,
    body: Bytes,
) -> Response {
    let posted = posted(&body);
    let id = number(&posted, "id");
    let mapping = json!({
        "id": id,
        "host": field(&posted, "host").unwrap_or_default().trim(),
        "remotePath": field(&posted, "remotePath").unwrap_or_default(),
        "localPath": field(&posted, "localPath").unwrap_or_default().trim(),
    });
    let (method, path) = if id > 0 {
        (Method::PUT, format!("/api/v5/remotepathmapping/{id}"))
    } else {
        (Method::POST, "/api/v5/remotepathmapping".to_owned())
    };
    match ui
        .api()
        .send(method, &path, Some(&mapping), Some(&client))
        .await
    {
        Ok(_) => Redirect::to(&format!(
            "{}/settings/downloadclients?notice=saved",
            ui.url_base
        ))
        .into_response(),
        Err(ApiCallError::Validation(errors)) => {
            let messages = errors.into_iter().map(|error| error.message).collect();
            form(&ui, &viewer, &mapping, messages).await
        }
        Err(error) => form(&ui, &viewer, &mapping, vec![error.summary()]).await,
    }
}

/// `POST /settings/downloadclients/remotepath/{id}/delete`.
pub async fn delete_mapping(
    State(ui): State<UiState>,
    Extension(client): Extension<ClientInfo>,
    Path(id): Path<i32>,
) -> Response {
    let path = format!("/api/v5/remotepathmapping/{id}");
    // As the providers' delete on the same page: a refusal is shown, not
    // "Removed.".
    if let Err(error) = ui
        .api()
        .send(Method::DELETE, &path, None, Some(&client))
        .await
    {
        return (StatusCode::BAD_REQUEST, error.summary()).into_response();
    }
    Redirect::to(&format!(
        "{}/settings/downloadclients?notice=deleted",
        ui.url_base
    ))
    .into_response()
}
