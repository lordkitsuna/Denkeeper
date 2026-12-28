//! TMDB API v3 response shapes: only the fields Denkeeper uses.
//!
//! Field names follow TMDB's published OpenAPI document and API reference.
//! Everything except ids and numbers is optional, lists treat `null` as empty,
//! and unknown fields are ignored, so TMDB adding or nulling fields doesn't
//! break parsing.

use serde::{Deserialize, Deserializer};

/// `null` as the type's default (TMDB sends `null` for some empty lists).
fn null_as_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// `GET /tv/{id}?append_to_response=external_ids,episode_groups,aggregate_credits`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TvDetails {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    /// "Returning Series", "Ended", "Canceled", "In Production", "Planned", "Pilot".
    #[serde(default)]
    pub status: Option<String>,
    /// `YYYY-MM-DD`; may be empty.
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub last_air_date: Option<String>,
    /// Minutes.
    #[serde(default, deserialize_with = "null_as_default")]
    pub episode_run_time: Vec<i32>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub genres: Vec<Named>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub networks: Vec<Named>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub origin_country: Vec<String>,
    #[serde(default)]
    pub original_language: Option<String>,
    /// Path to append to an image base URL (`/abc.jpg`).
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<i64>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub seasons: Vec<SeasonSummary>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub external_ids: Option<ExternalIds>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub episode_groups: Option<EpisodeGroupList>,
    /// Present when requested through `append_to_response`: everyone who
    /// was in any season (D73).
    #[serde(default)]
    pub aggregate_credits: Option<AggregateCredits>,
}

#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct AggregateCredits {
    #[serde(default, deserialize_with = "null_as_default")]
    pub cast: Vec<CastMember>,
}

/// A cast member across the series, in billing order.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CastMember {
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub profile_path: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub roles: Vec<CastRole>,
    #[serde(default)]
    pub order: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CastRole {
    #[serde(default)]
    pub character: Option<String>,
    #[serde(default)]
    pub episode_count: Option<i32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Named {
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct SeasonSummary {
    pub season_number: i32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub episode_count: Option<i32>,
}

/// `GET /tv/{id}/season/{n}`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SeasonDetails {
    pub season_number: i32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub episodes: Vec<Episode>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Episode {
    /// TMDB's episode id: stable across renumbering, so a refresh matches
    /// episodes on it first. An id no stored episode has pairs with one TMDB
    /// no longer lists at the same aired season and episode number (TMDB
    /// re-created it), which takes the new id (D213).
    pub id: i64,
    pub season_number: i32,
    pub episode_number: i32,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub air_date: Option<String>,
    /// Minutes.
    #[serde(default)]
    pub runtime: Option<i32>,
    /// "standard", "finale", "mid_season".
    #[serde(default)]
    pub episode_type: Option<String>,
    #[serde(default)]
    pub still_path: Option<String>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ExternalIds {
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub tvdb_id: Option<i64>,
    #[serde(default)]
    pub tvrage_id: Option<i64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct EpisodeGroupList {
    #[serde(default, deserialize_with = "null_as_default")]
    pub results: Vec<EpisodeGroupSummary>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EpisodeGroupSummary {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    /// See [`EpisodeGroup::kind`].
    #[serde(rename = "type")]
    pub group_type: i32,
}

/// `GET /tv/episode_group/{id}`: an alternative ordering of a show's episodes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct EpisodeGroup {
    pub id: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(rename = "type")]
    pub group_type: i32,
    #[serde(default, deserialize_with = "null_as_default")]
    pub groups: Vec<GroupSeason>,
}

/// One season of an episode group; `order` is its season number.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GroupSeason {
    #[serde(default)]
    pub name: Option<String>,
    pub order: i32,
    #[serde(default, deserialize_with = "null_as_default")]
    pub episodes: Vec<GroupEpisode>,
}

/// A TMDB episode placed in a group season; `order` is its 0-based position.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct GroupEpisode {
    pub id: i64,
    pub order: i32,
}

impl EpisodeGroup {
    /// The ordering kind (API v5's season type) for TMDB's group type:
    /// 1 original air date, 2 absolute, 3 DVD, 4 digital, 5 story arc,
    /// 6 production, 7 TV.
    #[must_use]
    pub fn kind(group_type: i32) -> &'static str {
        match group_type {
            1 => "original",
            2 => "absolute",
            3 => "dvd",
            4 => "digital",
            5 => "storyarc",
            6 => "production",
            7 => "tv",
            _ => "alternate",
        }
    }
}

/// `GET /search/tv`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchResults {
    #[serde(default)]
    pub page: u32,
    #[serde(default)]
    pub total_pages: u32,
    #[serde(default, deserialize_with = "null_as_default")]
    pub results: Vec<SearchResult>,
}

/// `GET /find/{external_id}`: the series and movie parts.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct FindResults {
    #[serde(default, deserialize_with = "null_as_default")]
    pub tv_results: Vec<SearchResult>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub movie_results: Vec<MovieSearchResult>,
}

/// `GET /movie/{id}?append_to_response=alternative_titles,release_dates,videos,keywords,translations,credits`
/// (D99, D127, D147).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MovieDetails {
    pub id: i64,
    #[serde(default)]
    pub imdb_id: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    /// `YYYY-MM-DD`; may be empty.
    #[serde(default)]
    pub release_date: Option<String>,
    /// Minutes.
    #[serde(default)]
    pub runtime: Option<i32>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub popularity: Option<f64>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<i64>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub genres: Vec<Named>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub production_companies: Vec<Named>,
    #[serde(default)]
    pub belongs_to_collection: Option<CollectionSummary>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub alternative_titles: Option<AlternativeTitles>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub release_dates: Option<ReleaseDatesByCountry>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub videos: Option<Videos>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub keywords: Option<Keywords>,
    /// Present when requested through `append_to_response`.
    #[serde(default)]
    pub translations: Option<Translations>,
    /// Present when requested through `append_to_response` (D147).
    #[serde(default)]
    pub credits: Option<MovieCredits>,
}

/// A movie's `credits`: cast in billing order, crew as TMDB lists it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct MovieCredits {
    #[serde(default, deserialize_with = "null_as_default")]
    pub cast: Vec<MovieCreditEntry>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub crew: Vec<MovieCreditEntry>,
}

/// One role: the cast's `character` and `order`, the crew's `department`
/// and `job`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct MovieCreditEntry {
    /// The person's TMDB id.
    pub id: i64,
    #[serde(default)]
    pub credit_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub profile_path: Option<String>,
    #[serde(default)]
    pub character: Option<String>,
    #[serde(default)]
    pub order: Option<i32>,
    #[serde(default)]
    pub department: Option<String>,
    #[serde(default)]
    pub job: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Translations {
    #[serde(default, deserialize_with = "null_as_default")]
    pub translations: Vec<Translation>,
}

/// One of TMDB's translations: a language (`pt`) in a country (`BR`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Translation {
    #[serde(default)]
    pub iso_639_1: Option<String>,
    #[serde(default)]
    pub iso_3166_1: Option<String>,
    #[serde(default)]
    pub data: Option<TranslationData>,
}

/// Often holds only some fields: a title may be empty where the overview
/// is translated.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct TranslationData {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CollectionSummary {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct AlternativeTitles {
    #[serde(default, deserialize_with = "null_as_default")]
    pub titles: Vec<AlternativeTitle>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct AlternativeTitle {
    #[serde(default)]
    pub iso_3166_1: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct ReleaseDatesByCountry {
    #[serde(default, deserialize_with = "null_as_default")]
    pub results: Vec<CountryReleaseDates>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct CountryReleaseDates {
    pub iso_3166_1: String,
    #[serde(default, deserialize_with = "null_as_default")]
    pub release_dates: Vec<ReleaseDate>,
}

/// One release in a country.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ReleaseDate {
    #[serde(default)]
    pub certification: Option<String>,
    /// ISO 8601 date and time.
    #[serde(default)]
    pub release_date: Option<String>,
    /// 1 premiere, 2 limited theatrical, 3 theatrical, 4 digital,
    /// 5 physical, 6 TV.
    #[serde(rename = "type")]
    pub release_type: i32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Videos {
    #[serde(default, deserialize_with = "null_as_default")]
    pub results: Vec<Video>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Video {
    #[serde(default)]
    pub key: Option<String>,
    #[serde(default)]
    pub site: Option<String>,
    #[serde(rename = "type", default)]
    pub video_type: Option<String>,
    #[serde(default)]
    pub official: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
pub struct Keywords {
    #[serde(default, deserialize_with = "null_as_default")]
    pub keywords: Vec<Named>,
}

/// `GET /search/movie`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MovieSearchResults {
    #[serde(default, deserialize_with = "null_as_default")]
    pub results: Vec<MovieSearchResult>,
}

/// `/collection/{id}`: a collection and its movies, each as a search
/// result gives one (D157).
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct CollectionDetails {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default, deserialize_with = "null_as_default")]
    pub parts: Vec<MovieSearchResult>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct MovieSearchResult {
    pub id: i64,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub original_title: Option<String>,
    #[serde(default)]
    pub original_language: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub release_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
    #[serde(default)]
    pub backdrop_path: Option<String>,
    #[serde(default)]
    pub popularity: Option<f64>,
    #[serde(default)]
    pub vote_average: Option<f64>,
    #[serde(default)]
    pub vote_count: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct SearchResult {
    pub id: i64,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub original_name: Option<String>,
    #[serde(default)]
    pub overview: Option<String>,
    #[serde(default)]
    pub first_air_date: Option<String>,
    #[serde(default)]
    pub poster_path: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn details_parse_with_nulls_and_unknown_fields() {
        let details: TvDetails = serde_json::from_str(
            r#"{"id": 1, "name": "X", "genres": null, "networks": [{"id": 2, "name": "N", "logo_path": null}],
                "seasons": [{"season_number": 1, "episode_count": 3, "air_date": "2020-01-01"}],
                "brand_new_field": {"anything": true},
                "external_ids": {"tvdb_id": 81, "imdb_id": "tt1", "facebook_id": null},
                "episode_groups": {"results": [{"id": "g1", "name": "DVD", "type": 3, "episode_count": 3}]}}"#,
        )
        .unwrap();
        assert!(details.genres.is_empty(), "null list is empty");
        assert_eq!(details.networks[0].name.as_deref(), Some("N"));
        assert_eq!(details.external_ids.unwrap().tvdb_id, Some(81));
        assert_eq!(details.episode_groups.unwrap().results[0].group_type, 3);
    }

    #[test]
    fn group_kinds_map_to_season_types() {
        assert_eq!(EpisodeGroup::kind(2), "absolute");
        assert_eq!(EpisodeGroup::kind(3), "dvd");
        assert_eq!(EpisodeGroup::kind(42), "alternate");
    }
}
