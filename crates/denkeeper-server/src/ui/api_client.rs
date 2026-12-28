//! [`ApiClient`]: the UI's way to the API v5 routes, in process (D30).

use std::fmt;
use std::sync::Arc;

use axum::Router;
use axum::body::{self, Body};
use axum::http::{Extensions, Method, Request, StatusCode, header};
use denkeeper_db::Secret;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tower::ServiceExt;

use crate::api::limited_key::LimitedKey;
use crate::client_info::ClientInfo;
use crate::search::release_cache::ReleaseCache;

/// Largest API answer read (a big library's series list is well under it).
const MAX_BODY: usize = 64 * 1024 * 1024;

#[derive(Clone)]
pub struct ApiClient {
    router: Router,
    key: Arc<Secret>,
    /// The limited key (D199), which Settings > General shows and replaces.
    limited_key: LimitedKey,
    /// The API's release cache: the pages that search for what the API
    /// doesn't show (a movie's extra versions, D186) keep their results
    /// where grabs look for them.
    releases: Arc<ReleaseCache>,
}

impl fmt::Debug for ApiClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApiClient").finish_non_exhaustive()
    }
}

/// Why an API call didn't give the page what it wanted.
#[derive(Debug, thiserror::Error)]
pub enum ApiCallError {
    /// 400 with upstream's `ValidationFailure` list: shown on the form.
    #[error("validation failed")]
    Validation(Vec<FieldError>),
    #[error("not found")]
    NotFound,
    /// Any other refusal, with the API's message when it gave one.
    #[error("{status}: {message}")]
    Refused { status: StatusCode, message: String },
    #[error("the API's answer didn't read: {0}")]
    Unreadable(String),
}

/// One `ValidationFailure`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FieldError {
    /// Upstream's `propertyName` (`Path`, `QualityProfileId`, ...).
    pub property: String,
    pub message: String,
}

impl ApiCallError {
    /// A line for the page: the validation messages joined, or the message.
    pub fn summary(&self) -> String {
        match self {
            Self::Validation(errors) => errors
                .iter()
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>()
                .join(" "),
            Self::NotFound => "Not found.".to_owned(),
            Self::Refused { message, .. } => message.clone(),
            Self::Unreadable(message) => message.clone(),
        }
    }
}

impl ApiClient {
    pub fn new(
        router: Router,
        key: Arc<Secret>,
        limited_key: LimitedKey,
        releases: Arc<ReleaseCache>,
    ) -> Self {
        Self {
            router,
            key,
            limited_key,
            releases,
        }
    }

    pub fn limited_key(&self) -> &LimitedKey {
        &self.limited_key
    }

    pub fn releases(&self) -> &ReleaseCache {
        &self.releases
    }

    /// The key the API accepts (stored or configured), for the general
    /// settings page.
    pub fn api_key(&self) -> &Secret {
        &self.key
    }

    /// `GET path` read as `T`.
    ///
    /// # Errors
    /// See [`ApiCallError`].
    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, ApiCallError> {
        let value = self.send(Method::GET, path, None, None).await?;
        serde_json::from_value(value).map_err(|error| ApiCallError::Unreadable(error.to_string()))
    }

    /// A request with an optional JSON body; the answer's JSON (`Null` when
    /// empty). `client` is the browser's, so the API sees who asked.
    ///
    /// # Errors
    /// See [`ApiCallError`].
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        client: Option<&ClientInfo>,
    ) -> Result<Value, ApiCallError> {
        self.send_with(method, path, body, client, Extensions::new())
            .await
    }

    /// [`Self::send`] with request extensions only the UI can give, for
    /// what the API's wire has no field for (a movie's chosen title).
    ///
    /// # Errors
    /// See [`ApiCallError`].
    pub async fn send_with(
        &self,
        method: Method,
        path: &str,
        body: Option<&Value>,
        client: Option<&ClientInfo>,
        extensions: Extensions,
    ) -> Result<Value, ApiCallError> {
        let mut request = Request::builder()
            .method(method)
            .uri(path)
            .header("X-Api-Key", self.key.expose())
            .header(header::USER_AGENT, "Denkeeper web UI");
        let body = match body {
            Some(json) => {
                request = request.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let mut request = request
            .body(body)
            .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
        request.extensions_mut().extend(extensions);
        if let Some(client) = client {
            request.extensions_mut().insert(client.clone());
        }
        let response = self
            .router
            .clone()
            .oneshot(request)
            .await
            // A router's error type is `Infallible`.
            .unwrap_or_else(|never| match never {});
        let status = response.status();
        let bytes = body::to_bytes(response.into_body(), MAX_BODY)
            .await
            .map_err(|error| ApiCallError::Unreadable(error.to_string()))?;
        let value: Value = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        if status.is_success() {
            return Ok(value);
        }
        Err(refusal(status, &value))
    }
}

fn refusal(status: StatusCode, value: &Value) -> ApiCallError {
    if status == StatusCode::NOT_FOUND {
        return ApiCallError::NotFound;
    }
    if let Some(list) = value.as_array() {
        let errors: Vec<FieldError> = list
            .iter()
            .map(|failure| FieldError {
                property: failure["propertyName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                message: failure["errorMessage"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
            })
            .collect();
        if !errors.is_empty() {
            return ApiCallError::Validation(errors);
        }
    }
    let message = value["message"]
        .as_str()
        .map_or_else(|| format!("The API refused ({status})"), str::to_owned);
    ApiCallError::Refused { status, message }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn refusals_read_as_upstreams_error_shapes() {
        let failures = json!([{"propertyName": "Path", "errorMessage": "Path is required"}]);
        let ApiCallError::Validation(errors) = refusal(StatusCode::BAD_REQUEST, &failures) else {
            panic!("a ValidationFailure list");
        };
        assert_eq!(errors[0].property, "Path");
        let error = refusal(
            StatusCode::SERVICE_UNAVAILABLE,
            &json!({"message": "No TMDB key"}),
        );
        assert_eq!(error.summary(), "No TMDB key");
        assert!(
            matches!(
                refusal(StatusCode::NOT_FOUND, &Value::Null),
                ApiCallError::NotFound
            ),
            "a 404 without a body reads as not found"
        );
    }
}
