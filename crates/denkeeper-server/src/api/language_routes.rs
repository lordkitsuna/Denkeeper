//! `/api/v5/language` (upstream's v5 `LanguageController`; D58): the
//! languages releases and profiles name; Radarr's `/api/v3/language` and
//! `/api/v3/indexerflag` (D170).

use axum::Json;
use axum::extract::Path;
use denkeeper_api::LanguageResource;
use denkeeper_parser::language::Language;
use denkeeper_parser::movie_language::MovieLanguage;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;

/// Unknown and Original first, then by name (upstream's order).
pub async fn list() -> Json<Vec<LanguageResource>> {
    let mut languages: Vec<Language> = Language::ALL.to_vec();
    languages.sort_by_key(|language| (language.id > 0, language.name.to_lowercase()));
    Json(languages.into_iter().map(LanguageResource::from).collect())
}

fn movie_resource(language: MovieLanguage) -> LanguageResource {
    LanguageResource {
        id: language.id,
        name: language.name.to_owned(),
        name_lower: language.name.to_lowercase(),
    }
}

/// Radarr's languages, ordered as v5's.
pub async fn list_movies() -> Json<Vec<LanguageResource>> {
    let mut languages: Vec<MovieLanguage> = MovieLanguage::ALL.to_vec();
    languages.sort_by_key(|language| (language.id > 0, language.name.to_lowercase()));
    Json(languages.into_iter().map(movie_resource).collect())
}

pub async fn get_movie(Path(id): Path<i32>) -> Result<Json<LanguageResource>, ApiError> {
    MovieLanguage::by_id(id)
        .map(|language| Json(movie_resource(language)))
        .ok_or(ApiError::NotFound)
}

/// Lidarr's `IndexerFlags`, by value (D177).
pub async fn music_indexer_flags() -> Json<Vec<Value>> {
    const FLAGS: [(i32, &str); 7] = [
        (1, "Freeleech"),
        (2, "Halfleech"),
        (4, "DoubleUpload"),
        (8, "Internal"),
        (16, "Scene"),
        (32, "Freeleech75"),
        (64, "Freeleech25"),
    ];
    Json(
        FLAGS
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name, "nameLower": name.to_lowercase()}))
            .collect(),
    )
}

/// Radarr's `IndexerFlags` but the obsolete ones (`AHD_Internal`,
/// `AHD_UserRelease`), by value.
pub async fn indexer_flags() -> Json<Vec<Value>> {
    const FLAGS: [(i32, &str); 10] = [
        (1, "G_Freeleech"),
        (2, "G_Halfleech"),
        (4, "G_DoubleUpload"),
        (8, "PTP_Golden"),
        (16, "PTP_Approved"),
        (32, "G_Internal"),
        (128, "G_Scene"),
        (256, "G_Freeleech75"),
        (512, "G_Freeleech25"),
        (2048, "Nuked"),
    ];
    Json(
        FLAGS
            .iter()
            .map(|(id, name)| json!({"id": id, "name": name, "nameLower": name.to_lowercase()}))
            .collect(),
    )
}

/// Upstream throws on an id it doesn't know (a 500); 404 here.
pub async fn get(Path(id): Path<i32>) -> Result<Json<LanguageResource>, ApiError> {
    Language::by_id(id)
        .map(|language| Json(LanguageResource::from(language)))
        .ok_or(ApiError::NotFound)
}
