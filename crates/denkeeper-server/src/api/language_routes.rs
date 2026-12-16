//! `/api/v5/language` (upstream's v5 `LanguageController`; D58): the
//! languages releases and profiles name.

use axum::Json;
use axum::extract::Path;
use denkeeper_api::LanguageResource;
use denkeeper_parser::language::Language;

use crate::api::api_error::ApiError;

/// Unknown and Original first, then by name (upstream's order).
pub async fn list() -> Json<Vec<LanguageResource>> {
    let mut languages: Vec<Language> = Language::ALL.to_vec();
    languages.sort_by_key(|language| (language.id > 0, language.name.to_lowercase()));
    Json(languages.into_iter().map(LanguageResource::from).collect())
}

/// Upstream throws on an id it doesn't know (a 500); 404 here.
pub async fn get(Path(id): Path<i32>) -> Result<Json<LanguageResource>, ApiError> {
    Language::by_id(id)
        .map(|language| Json(LanguageResource::from(language)))
        .ok_or(ApiError::NotFound)
}
