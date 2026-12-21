//! Movie collections from TMDB (D157): Radarr's `MapCollection` over
//! TMDB's collection, its movies mapped as search results are.

use chrono::{DateTime, Utc};
use denkeeper_db::movies::{CollectionInfo, CollectionPartInfo};
use denkeeper_parser::movie_title_parser::clean_movie_title;
use serde_json::{Value, json};

use crate::movie_metadata::{search_metadata, sort_title};
use crate::refresh::IMAGE_BASE;
use crate::tmdb::models::CollectionDetails;
use crate::tmdb::{TmdbClient, TmdbError};

/// Radarr's `MapCollection`: the name (or `Collection <id>` without one)
/// with its clean and sort forms, overview, poster and fanart, and the
/// movies; `now` decides each movie's status.
#[must_use]
pub fn collection_info(details: &CollectionDetails, now: DateTime<Utc>) -> CollectionInfo {
    let title = details
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("Collection {}", details.id));
    let mut images = Vec::new();
    if let Some(path) = &details.poster_path {
        images.push(json!({"coverType": "poster", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    if let Some(path) = &details.backdrop_path {
        images.push(json!({"coverType": "fanart", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    let parts = details
        .parts
        .iter()
        .filter(|part| part.id > 0)
        .map(|part| {
            let meta = search_metadata(part, now);
            CollectionPartInfo {
                tmdb_id: meta.tmdb_id,
                title: meta.title,
                clean_title: meta.clean_title,
                sort_title: meta.sort_title,
                status: meta.status,
                overview: meta.overview,
                year: meta.year,
                images: meta.images,
                ratings: meta.ratings,
            }
        })
        .collect();
    CollectionInfo {
        tmdb_id: i32::try_from(details.id).unwrap_or_default(),
        clean_title: clean_movie_title(&title),
        sort_title: sort_title(&title, details.id),
        overview: details.overview.clone().filter(|text| !text.is_empty()),
        images: Value::Array(images),
        parts,
        title,
    }
}

/// Radarr's `GetCollectionInfo`; `None` when TMDB doesn't have it.
///
/// # Errors
/// TMDB's, but for an unknown collection.
pub async fn fetch_collection(
    tmdb: &TmdbClient,
    tmdb_id: i32,
) -> Result<Option<CollectionInfo>, TmdbError> {
    match tmdb.collection_details(i64::from(tmdb_id)).await {
        Ok(details) => Ok(Some(collection_info(&details, Utc::now()))),
        Err(TmdbError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_collection_maps_as_radarr_maps_it() {
        let details: CollectionDetails = serde_json::from_value(json!({
            "id": 10,
            "name": "The Heist Collection",
            "overview": "",
            "poster_path": "/p.jpg",
            "backdrop_path": null,
            "parts": [
                {"id": 1, "title": "The Heist", "release_date": "2020-05-01"},
                {"id": 2, "title": "The Heist 2", "release_date": ""}
            ]
        }))
        .unwrap();
        let now = "2026-12-20T00:00:00Z".parse().unwrap();
        let info = collection_info(&details, now);
        assert_eq!(info.tmdb_id, 10);
        assert_eq!(info.title, "The Heist Collection");
        assert_eq!(info.sort_title, "heist collection");
        assert_eq!(info.clean_title, "theheistcollection");
        assert_eq!(info.overview, None);
        assert_eq!(info.images.as_array().unwrap().len(), 1);
        assert_eq!(info.parts.len(), 2);
        assert_eq!(info.parts[0].year, 2020);
        assert_eq!(info.parts[0].status, "released", "90 days after cinemas");
        assert_eq!(info.parts[1].year, 0);
        assert_eq!(info.parts[1].status, "announced");
    }
}
