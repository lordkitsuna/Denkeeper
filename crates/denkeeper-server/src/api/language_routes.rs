//! `/api/v5/language` (upstream's v5 `LanguageController`; D58): the
//! languages releases and profiles name; Radarr's `/api/v3/language` and
//! `/api/v3/indexerflag` (D170); Lidarr's `/api/v1/language` (D177).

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

/// Lidarr's `Language.All`: Sonarr v3's short list, which Lidarr kept.
const MUSIC_LANGUAGES: [(i32, &str); 34] = [
    (0, "Unknown"),
    (1, "English"),
    (2, "French"),
    (3, "Spanish"),
    (4, "German"),
    (5, "Italian"),
    (6, "Danish"),
    (7, "Dutch"),
    (8, "Japanese"),
    (9, "Icelandic"),
    (10, "Chinese"),
    (11, "Russian"),
    (12, "Polish"),
    (13, "Vietnamese"),
    (14, "Swedish"),
    (15, "Norwegian"),
    (16, "Finnish"),
    (17, "Turkish"),
    (18, "Portuguese"),
    (19, "Flemish"),
    (20, "Greek"),
    (21, "Korean"),
    (22, "Hungarian"),
    (23, "Hebrew"),
    (24, "Lithuanian"),
    (25, "Czech"),
    (27, "Romanian"),
    (26, "Hindi"),
    (28, "Thai"),
    (29, "Bulgarian"),
    (30, "Portuguese (Brazil)"),
    (31, "Arabic"),
    (-1, "Any"),
    (-2, "Original"),
];

fn music_resource((id, name): (i32, &str)) -> LanguageResource {
    LanguageResource {
        id,
        name: name.to_owned(),
        name_lower: name.to_lowercase(),
    }
}

/// Lidarr's languages by name, as its `LanguageController` orders them.
pub async fn list_music() -> Json<Vec<LanguageResource>> {
    let mut languages = MUSIC_LANGUAGES.to_vec();
    languages.sort_by_key(|(_, name)| name.to_lowercase());
    Json(languages.into_iter().map(music_resource).collect())
}

/// One of Lidarr's languages; Lidarr fails on an unknown id, 404 here.
pub async fn get_music(Path(id): Path<i32>) -> Result<Json<LanguageResource>, ApiError> {
    MUSIC_LANGUAGES
        .into_iter()
        .find(|(known, _)| *known == id)
        .map(|language| Json(music_resource(language)))
        .ok_or(ApiError::NotFound)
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
