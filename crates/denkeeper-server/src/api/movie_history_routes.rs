//! Radarr's `/api/v3/history` (`HistoryController`; D136): paged, since a
//! date and per movie, with each row's custom formats in its movie's
//! profile; marking a row failed (D139).

use std::collections::HashMap;

use axum::Json;
use axum::extract::{RawQuery, State};
use chrono::{DateTime, Utc};
use denkeeper_api::{
    MovieHistoryResource, MovieResource, PagingResource, movie_history_event_type,
};
use denkeeper_db::movies::{
    self, MovieFileRow, MovieHistoryFilter, MovieHistoryRow, MovieHistorySort, MovieRow,
};
use denkeeper_db::profiles;
use denkeeper_parser::movie_language::MovieLanguage;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::movie_profiles::as_quality_model;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::{Value, json};

use crate::api::api_error::ApiError;
use crate::api::api_state::ApiState;
use crate::api::movie_release_routes::quality_json;
use crate::api::movie_routes;
use crate::api::query::Query;
use crate::movie_search::movie_decision::{
    Recording, file_formats, recorded_formats, stored_quality,
};
use crate::movie_search::movie_release_search::{
    history_flags, history_size, movie_facts, movie_profile,
};
use crate::movie_search::movie_specs::MovieFacts;

/// What rows of several movies are shown with: each movie, its profile in
/// the shared shape, and the movies' custom formats.
pub(crate) struct RecordedMovies {
    movies: HashMap<i32, (MovieRow, MovieFacts, Option<QualityProfile>)>,
    formats: Vec<CustomFormat>,
}

impl RecordedMovies {
    /// Loads `ids` (repeats are fine; unknown ones are skipped), in one
    /// query.
    pub(crate) async fn load(api: &ApiState, ids: &[i32]) -> Result<Self, ApiError> {
        let mut ids = ids.to_vec();
        ids.sort_unstable();
        ids.dedup();
        let rows = movies::movies_by_ids(&api.pool, &ids).await?;
        Self::from_rows(api, rows).await
    }

    /// As [`Self::load`], for rows the caller already has.
    pub(crate) async fn from_rows(api: &ApiState, rows: Vec<MovieRow>) -> Result<Self, ApiError> {
        let profiles = movies::movie_quality_profiles(&api.pool).await?;
        let definitions = movies::movie_quality_definitions(&api.pool).await?;
        let mut shared: HashMap<i32, Option<QualityProfile>> = HashMap::new();
        let mut loaded = HashMap::with_capacity(rows.len());
        for row in rows {
            let profile = shared
                .entry(row.quality_profile_id)
                .or_insert_with(|| {
                    profiles
                        .iter()
                        .find(|profile| profile.id == row.quality_profile_id)
                        .map(|profile| movie_profile(profile, &definitions))
                })
                .clone();
            let facts = movie_facts(&row);
            loaded.insert(row.id, (row, facts, profile));
        }
        Ok(Self {
            movies: loaded,
            formats: profiles::formats_in(&api.pool, Library::Movies).await?,
        })
    }

    /// The rows' movies as resources, by id.
    pub(crate) async fn resources(
        &self,
        api: &ApiState,
    ) -> Result<HashMap<i32, MovieResource>, ApiError> {
        let rows: Vec<MovieRow> = self.movies.values().map(|(row, ..)| row.clone()).collect();
        Ok(movie_routes::resources(api, &rows)
            .await?
            .into_iter()
            .map(|resource| (resource.id, resource))
            .collect())
    }

    /// The formats (`{id, name}`) and their score for a recorded release
    /// of `movie_id`; none for a movie or profile that is gone.
    pub(crate) fn formats(&self, movie_id: i32, recording: &Recording<'_>) -> (Vec<Value>, i32) {
        let Some((_, facts, Some(profile))) = self.movies.get(&movie_id) else {
            return (Vec::new(), 0);
        };
        let (formats, score) = recorded_formats(profile, &self.formats, facts, recording);
        (
            formats
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect(),
            score,
        )
    }

    pub(crate) fn movie(&self, movie_id: i32) -> Option<&MovieRow> {
        self.movies.get(&movie_id).map(|(row, ..)| row)
    }

    pub(crate) fn facts(&self, movie_id: i32) -> Option<&MovieFacts> {
        self.movies.get(&movie_id).map(|(_, facts, _)| facts)
    }

    /// The movie's profile in the shared shape.
    pub(crate) fn profile(&self, movie_id: i32) -> Option<&QualityProfile> {
        self.movies
            .get(&movie_id)
            .and_then(|(_, _, profile)| profile.as_ref())
    }

    /// A movie file's formats (`{id, name}`) and their score in its movie's
    /// profile, and Radarr's `QualityCutoffNotMet` for its quality.
    pub(crate) fn file_formats(&self, file: &MovieFileRow) -> (Vec<Value>, i32, bool) {
        let Some((_, facts, Some(profile))) = self.movies.get(&file.movie_id) else {
            return (Vec::new(), 0, false);
        };
        let (formats, score) = file_formats(profile, &self.formats, facts, file);
        let quality = stored_quality(
            file.quality_id,
            file.revision_version,
            file.revision_real,
            file.revision_is_repack,
        );
        (
            formats
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect(),
            score,
            profile.quality_cutoff_not_met(&as_quality_model(&quality), None),
        )
    }

    /// Radarr's `QualityCutoffNotMet` for the movie's profile.
    fn cutoff_not_met(&self, movie_id: i32, recording: &Recording<'_>) -> bool {
        self.movies
            .get(&movie_id)
            .and_then(|(_, _, profile)| profile.as_ref())
            .is_some_and(|profile| {
                profile.quality_cutoff_not_met(&as_quality_model(&recording.quality), None)
            })
    }
}

/// Radarr language ids as `{id, name}`.
pub(crate) fn languages_json(ids: &[i32]) -> Vec<Value> {
    ids.iter()
        .map(|id| {
            let language = MovieLanguage::by_id(*id).unwrap_or(MovieLanguage::UNKNOWN);
            json!({ "id": language.id, "name": language.name })
        })
        .collect()
}

/// Radarr's sort keys (case ignored); anything else is the date.
fn sort(key: Option<&str>) -> (MovieHistorySort, &'static str) {
    let key = key.map(str::trim).unwrap_or_default();
    [
        ("date", MovieHistorySort::Date),
        ("languages", MovieHistorySort::Languages),
        ("movieMetadata.sortTitle", MovieHistorySort::SortTitle),
        ("quality", MovieHistorySort::Quality),
    ]
    .into_iter()
    .find(|(name, _)| name.eq_ignore_ascii_case(key))
    .map_or((MovieHistorySort::Date, "date"), |(name, sort)| {
        (sort, name)
    })
}

/// One event type by name or number, as ASP.NET binds an enum.
fn event_type(query: &Query) -> Result<Option<String>, ApiError> {
    let Some(text) = query
        .text("eventType")
        .map(str::trim)
        .filter(|text| !text.is_empty())
    else {
        return Ok(None);
    };
    let found = match text.parse::<i32>() {
        Ok(number) => movie_history_event_type(number),
        Err(_) => (1..=9)
            .filter_map(movie_history_event_type)
            .find(|name| name.eq_ignore_ascii_case(text)),
    };
    found.map(|name| Some(name.to_owned())).ok_or_else(|| {
        ApiError::BadRequest(format!("The value '{text}' is not valid for eventType."))
    })
}

/// The paged history, newest first by default.
pub async fn list(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<PagingResource<MovieHistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let page = query.int("page")?.unwrap_or(1).max(1);
    let page_size = query.int("pageSize")?.unwrap_or(10).max(1);
    let (sort, sort_key) = sort(query.text("sortKey"));
    let ascending = query
        .text("sortDirection")
        .is_some_and(|direction| direction.trim().eq_ignore_ascii_case("ascending"));
    let filter = MovieHistoryFilter {
        event_types: query
            .ints("eventType")?
            .into_iter()
            .filter_map(movie_history_event_type)
            .map(str::to_owned)
            .collect(),
        download_id: query
            .text("downloadId")
            .filter(|id| !id.trim().is_empty())
            .map(str::to_owned),
        movie_ids: query.ints("movieIds")?,
        languages: query.ints("languages")?,
        qualities: query.ints("quality")?,
    };
    let total = movies::movie_history_count(&api.pool, &filter).await?;
    let rows = movies::movie_history_page(
        &api.pool,
        &filter,
        sort,
        ascending,
        i64::from(page_size),
        i64::from(page - 1) * i64::from(page_size),
    )
    .await?;
    let include = query.bool("includeMovie", false)?;
    Ok(Json(PagingResource {
        page,
        page_size,
        sort_key: Some(sort_key.to_owned()),
        sort_direction: if ascending { "ascending" } else { "descending" }.to_owned(),
        total_records: i32::try_from(total).unwrap_or(i32::MAX),
        records: resources(&api, rows, include).await?,
    }))
}

/// Everything since `date`, oldest first.
pub async fn since(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieHistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let date = query
        .text("date")
        .ok_or_else(|| ApiError::BadRequest("date is missing".to_owned()))?;
    let date: DateTime<Utc> = DateTime::parse_from_rfc3339(date.trim())
        .map(|date| date.with_timezone(&Utc))
        .map_err(|_| ApiError::BadRequest(format!("The value '{date}' is not valid for date.")))?;
    let event = event_type(&query)?;
    let include = query.bool("includeMovie", false)?;
    let rows = movies::movie_history_since(&api.pool, date, event.as_deref()).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// One movie's history, newest first.
pub async fn movie(
    State(api): State<ApiState>,
    RawQuery(raw): RawQuery,
) -> Result<Json<Vec<MovieHistoryResource>>, ApiError> {
    let query = Query::parse(raw.as_deref())?;
    let movie_id = query.int("movieId")?.unwrap_or(0);
    let event = event_type(&query)?;
    let include = query.bool("includeMovie", false)?;
    let rows = movies::movie_history_of(&api.pool, movie_id, event.as_deref()).await?;
    Ok(Json(resources(&api, rows, include).await?))
}

/// Radarr's `MapToResource`.
async fn resources(
    api: &ApiState,
    rows: Vec<MovieHistoryRow>,
    include: bool,
) -> Result<Vec<MovieHistoryResource>, ApiError> {
    let ids: Vec<i32> = rows.iter().map(|row| row.movie_id).collect();
    let movies = RecordedMovies::load(api, &ids).await?;
    let resources = if include {
        movies.resources(api).await?
    } else {
        HashMap::new()
    };
    Ok(rows
        .into_iter()
        .map(|row| {
            let quality = stored_quality(
                row.quality_id,
                row.revision_version,
                row.revision_real,
                row.revision_is_repack,
            );
            let recording = Recording {
                title: &row.source_title,
                quality,
                languages: &row.languages,
                size: history_size(&row),
                indexer_flags: history_flags(&row),
                indexer: row.data["indexer"].as_str(),
            };
            let (custom_formats, custom_format_score) = movies.formats(row.movie_id, &recording);
            let quality_cutoff_not_met = movies.cutoff_not_met(row.movie_id, &recording);
            let movie = if include {
                resources.get(&row.movie_id).cloned()
            } else {
                None
            };
            MovieHistoryResource {
                id: row.id,
                movie_id: row.movie_id,
                languages: languages_json(&row.languages),
                quality: quality_json(&quality),
                custom_formats,
                custom_format_score,
                quality_cutoff_not_met,
                date: row.date,
                download_id: row.download_id,
                event_type: row.event_type,
                data: row.data,
                source_title: row.source_title,
                movie,
            }
        })
        .collect())
}

/// `POST /api/v3/history/failed/{id}` (Radarr's `MarkAsFailed(historyId)`):
/// the row's release blocklisted, a `downloadFailed` row, and a search for
/// a replacement when the settings say so; a download of it still in the
/// queue leaves it as failed but stays in its client. 200 with `{}`; 404
/// for an unknown id.
pub async fn mark_failed(
    State(api): State<ApiState>,
    axum::extract::Path(id): axum::extract::Path<i32>,
) -> Result<Json<Value>, ApiError> {
    let event = movies::movie_history_entry(&api.pool, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    let failed_row = match event.download_id.as_deref() {
        Some(download_id) if !download_id.trim().is_empty() => {
            denkeeper_db::downloads::movie_queue_downloads(&api.pool)
                .await?
                .into_iter()
                .find(|row| row.view.download_id.eq_ignore_ascii_case(download_id))
                .map(|row| row.id)
        }
        _ => None,
    };
    crate::downloads::movie_failed::mark_movie_failed(
        &api.pool,
        &crate::downloads::movie_failed::FailedMovieDownload {
            event: &event,
            tracked: None,
            failed_row,
            message: "Manually marked as failed".to_owned(),
            skip_redownload: false,
            remove_from_client: false,
        },
    )
    .await?;
    Ok(Json(json!({})))
}
