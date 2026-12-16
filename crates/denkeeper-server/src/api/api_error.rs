//! [`ApiError`]: how API handlers fail, in Sonarr's response shapes.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use denkeeper_api::{ErrorModel, ValidationFailure};

#[derive(Debug)]
pub enum ApiError {
    /// 404 with an empty body (upstream's `NotFound`).
    NotFound,
    /// 404 with an `ErrorModel` (upstream's `NzbDroneClientException` with
    /// `NotFound`).
    Missing(String),
    /// 400 with an `ErrorModel`.
    BadRequest(String),
    /// 400 with a `ValidationFailure` array (upstream's `ValidationException`).
    Validation(Vec<ValidationFailure>),
    /// 405 with an `ErrorModel` (upstream's `MethodNotAllowedException`).
    MethodNotAllowed(String),
    /// 409 with an `ErrorModel`.
    Conflict(String),
    /// 415: the body isn't JSON (upstream's `[Consumes("application/json")]`).
    UnsupportedMediaType,
    /// 503 with an `ErrorModel`: a service the request needs (TMDB) isn't
    /// configured or isn't answering.
    Unavailable(String),
    /// Status 500; the detail goes to the log, never to the client
    /// (FINDINGS.md: upstream sends stack traces).
    Database(denkeeper_db::sqlx::Error),
    /// Status 500 for another server-side failure (files); the detail goes
    /// to the log only.
    Internal(String),
}

impl From<denkeeper_db::sqlx::Error> for ApiError {
    fn from(error: denkeeper_db::sqlx::Error) -> Self {
        ApiError::Database(error)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        match self {
            ApiError::NotFound => StatusCode::NOT_FOUND.into_response(),
            ApiError::Missing(message) => {
                (StatusCode::NOT_FOUND, Json(ErrorModel::new(message))).into_response()
            }
            ApiError::BadRequest(message) => {
                (StatusCode::BAD_REQUEST, Json(ErrorModel::new(message))).into_response()
            }
            ApiError::Validation(failures) => {
                (StatusCode::BAD_REQUEST, Json(failures)).into_response()
            }
            ApiError::MethodNotAllowed(message) => (
                StatusCode::METHOD_NOT_ALLOWED,
                Json(ErrorModel::new(message)),
            )
                .into_response(),
            ApiError::Conflict(message) => {
                (StatusCode::CONFLICT, Json(ErrorModel::new(message))).into_response()
            }
            ApiError::Unavailable(message) => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ErrorModel::new(message)),
            )
                .into_response(),
            ApiError::UnsupportedMediaType => StatusCode::UNSUPPORTED_MEDIA_TYPE.into_response(),
            ApiError::Database(error) => {
                tracing::error!(%error, "API request failed on the database");
                let model = ErrorModel::new("Database error; see the server log".to_owned());
                (StatusCode::INTERNAL_SERVER_ERROR, Json(model)).into_response()
            }
            ApiError::Internal(detail) => {
                tracing::error!(%detail, "API request failed");
                let model = ErrorModel::new("Server error; see the server log".to_owned());
                (StatusCode::INTERNAL_SERVER_ERROR, Json(model)).into_response()
            }
        }
    }
}
