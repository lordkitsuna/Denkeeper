//! `/api/v5/command`: list, get, queue and cancel commands (upstream's
//! `Sonarr.Api.V5/Commands/CommandController.cs`).

use std::time::Duration;

use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::Response;
use denkeeper_api::{CommandRequest, CommandRequestError, CommandResource, ValidationFailure};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, CancelError, Trigger};
use serde_json::Value;

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;

/// How long ended commands stay in the list; upstream's in-memory queue drops
/// them after about five minutes (`CommandQueueManager.CleanCommands`).
const LIST_ENDED_FOR: Duration = Duration::from_secs(5 * 60);

pub async fn list(State(api): State<ApiState>) -> Result<Json<Vec<CommandResource>>, ApiError> {
    let mut recent = commands::list_recent(&api.pool, LIST_ENDED_FOR).await?;
    denkeeper_api::sort_for_listing(&mut recent);
    let mut resources = Vec::with_capacity(recent.len());
    for command in &recent {
        resources.push(CommandResource::from_command(command));
    }
    Ok(Json(resources))
}

pub async fn get(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<Json<CommandResource>, ApiError> {
    match commands::get(&api.pool, id).await? {
        Some(command) => Ok(Json(CommandResource::from_command(&command))),
        None => Err(ApiError::NotFound),
    }
}

/// Queues a command, or returns the identical one already queued or running;
/// 201 with a `Location` header either way, as upstream.
pub async fn create(
    state: State<ApiState>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    create_in(state, None, headers, body).await
}

/// [`create`] for Radarr's (`library` "movies") or Lidarr's ("music")
/// API.
///
/// # Errors
/// As [`create`].
pub async fn create_in(
    State(api): State<ApiState>,
    library: Option<&'static str>,
    headers: HeaderMap,
    body: Bytes,
) -> Result<Response, ApiError> {
    use axum::response::IntoResponse;

    if !is_json(&headers) {
        return Err(ApiError::UnsupportedMediaType);
    }
    let body = serde_json::from_slice::<Value>(&body)
        .map_err(|error| ApiError::BadRequest(format!("Invalid JSON: {error}")))?;
    let request = CommandRequest::parse(body).map_err(|error| match error {
        CommandRequestError::NameBlank(sent) => {
            ApiError::Validation(vec![ValidationFailure::not_blank("Name", sent)])
        }
        CommandRequestError::Invalid(message) => {
            ApiError::BadRequest(format!("Invalid command body: {message}"))
        }
    })?;

    let arguments = with_library(&request.name, request.arguments, library);
    let mut new = api
        .registry
        .new_command(&request.name, arguments, request.priority, Trigger::Manual)
        .map_err(|unknown| ApiError::BadRequest(format!("Unknown command: {}", unknown.0)))?;
    // Upstream: commands from the API always report progress, and the client's
    // own wish decides whether messages are suppressed.
    new.send_updates_to_client = true;
    new.suppress_messages = !request.send_updates_to_client;
    // Upstream reads a header called "UserAgent", which never exists, so this is
    // always empty there (FINDINGS.md). The real header is read here.
    new.client_user_agent = headers
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);

    let pushed = commands::push(&api.pool, &new).await?;
    let command = pushed.command();
    let location = format!("{}/api/v5/command/{}", api.url_base, command.id);
    let resource = CommandResource::from_command(command);
    Ok((
        StatusCode::CREATED,
        [(header::LOCATION, location)],
        Json(resource),
    )
        .into_response())
}

/// `ClearBlocklist` empties the blocklist of the API it was sent to, as
/// each upstream app's does: Radarr's and Lidarr's get a `library`
/// argument naming theirs; the shows' need none.
fn with_library(name: &str, mut arguments: Value, library: Option<&str>) -> Value {
    if let Some(library) = library
        && name.eq_ignore_ascii_case(command_names::CLEAR_BLOCKLIST)
        && let Some(object) = arguments.as_object_mut()
    {
        object.insert("library".to_owned(), Value::from(library));
    }
    arguments
}

/// 204 when cancelled; 409 when it already started or ended (upstream's
/// "Unable to cancel task"); 404 when there is no such command, where upstream
/// answers 409 too (D12).
pub async fn cancel(
    State(api): State<ApiState>,
    Path(id): Path<i32>,
) -> Result<StatusCode, ApiError> {
    match commands::cancel(&api.pool, id).await {
        Ok(_) => Ok(StatusCode::NO_CONTENT),
        Err(CancelError::NotQueued(_)) => {
            Err(ApiError::Conflict("Unable to cancel task".to_owned()))
        }
        Err(CancelError::NotFound(_)) => Err(ApiError::NotFound),
        Err(CancelError::Sqlx(error)) => Err(ApiError::Database(error)),
    }
}

/// JSON or no content type at all; some API clients omit it, and accepting a
/// missing header costs nothing.
pub(crate) fn is_json(headers: &HeaderMap) -> bool {
    let Some(value) = headers.get(header::CONTENT_TYPE) else {
        return true;
    };
    let Ok(text) = value.to_str() else {
        return false;
    };
    let essence = text.split(';').next().unwrap_or_default().trim();
    essence.eq_ignore_ascii_case("application/json")
        || essence.to_ascii_lowercase().ends_with("+json")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn clear_blocklist_names_the_api_it_was_sent_to() {
        let sent = |name: &str, library| with_library(name, json!({}), library);
        assert_eq!(
            sent("ClearBlocklist", Some("movies")),
            json!({"library": "movies"}),
            "Radarr's"
        );
        assert_eq!(
            sent("clearBlocklist", Some("music")),
            json!({"library": "music"}),
            "Lidarr's, the name in any case"
        );
        assert_eq!(
            sent("ClearBlocklist", None),
            json!({}),
            "the shows' need none"
        );
        assert_eq!(
            sent("RssSync", Some("movies")),
            json!({}),
            "other commands are left as sent"
        );
    }
}
