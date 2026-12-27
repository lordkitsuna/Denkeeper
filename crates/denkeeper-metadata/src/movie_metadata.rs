//! Movies from TMDB (D99): upstream Radarr's `SkyHookProxy.MapMovie` over
//! TMDB's own movie details (Radarr asks its own metadata server, which
//! reads TMDB), the movie lookup and the movie refresh.

use chrono::{DateTime, Datelike, NaiveDate, NaiveTime, TimeDelta, TimeZone, Utc};
use denkeeper_db::movies::{self, MovieMetadata, MovieTranslation, NewMovieCredit};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_title_parser::clean_movie_title;
use serde_json::{Value, json};

use crate::refresh::IMAGE_BASE;
use crate::title_slug;
use crate::tmdb::models::{MovieCreditEntry, MovieDetails, MovieSearchResult, ReleaseDate};
use crate::tmdb::{TmdbClient, TmdbError};

/// Radarr's default `CertificationCountry`.
pub const DEFAULT_CERTIFICATION_COUNTRY: &str = "US";

/// Release types in TMDB's release dates.
const PREMIERE: i32 = 1;
const THEATRICAL_LIMITED: i32 = 2;
const THEATRICAL: i32 = 3;
const DIGITAL: i32 = 4;
const PHYSICAL: i32 = 5;

/// A movie TMDB knows, not necessarily in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct MovieCandidate {
    pub title_slug: String,
    pub metadata: MovieMetadata,
}

/// Upstream's `MapMovie` over TMDB's details. Release dates come from the
/// certification country, else the earliest anywhere: in cinemas from the
/// theatrical releases, digital and physical from theirs. `now` decides
/// the status, as upstream: announced, in cinemas once that date passed
/// (released 90 days on without a home release), released once the
/// digital or physical date passed.
#[must_use]
pub fn movie_metadata(
    details: &MovieDetails,
    certification_country: &str,
    now: DateTime<Utc>,
) -> MovieMetadata {
    let title = details
        .title
        .clone()
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| format!("TMDB {}", details.id));
    let dates: Vec<(&str, &ReleaseDate)> = details
        .release_dates
        .iter()
        .flat_map(|by_country| &by_country.results)
        .flat_map(|country| {
            country
                .release_dates
                .iter()
                .map(move |date| (country.iso_3166_1.as_str(), date))
        })
        .collect();
    let release = |types: &[i32]| -> Option<DateTime<Utc>> {
        let of = |in_country: bool| {
            dates
                .iter()
                .filter(|(country, date)| {
                    types.contains(&date.release_type)
                        && (!in_country || country.eq_ignore_ascii_case(certification_country))
                })
                .filter_map(|(_, date)| parse_moment(date.release_date.as_deref()))
                .min()
        };
        of(true).or_else(|| of(false))
    };
    let in_cinemas = release(&[THEATRICAL, THEATRICAL_LIMITED]);
    let digital_release = release(&[DIGITAL]);
    let physical_release = release(&[PHYSICAL]);
    let primary = parse_day(details.release_date.as_deref());
    let year = primary.map_or(0, |date| date.year());
    let premiere = dates
        .iter()
        .filter(|(_, date)| date.release_type == PREMIERE)
        .filter_map(|(_, date)| parse_moment(date.release_date.as_deref()))
        .min()
        .or(in_cinemas);
    let secondary_year = premiere
        .map(|date| date.year())
        .filter(|premiere_year| *premiere_year != year);
    let certification = dates
        .iter()
        .filter(|(country, _)| country.eq_ignore_ascii_case(certification_country))
        .filter_map(|(_, date)| date.certification.clone().filter(|text| !text.is_empty()))
        .next();
    let mut images = Vec::new();
    if let Some(path) = &details.poster_path {
        images.push(json!({"coverType": "poster", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    if let Some(path) = &details.backdrop_path {
        images.push(json!({"coverType": "fanart", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    let trailers: Vec<_> = details
        .videos
        .iter()
        .flat_map(|videos| &videos.results)
        .filter(|video| {
            video.site.as_deref() == Some("YouTube")
                && video.video_type.as_deref() == Some("Trailer")
                && video.key.is_some()
        })
        .collect();
    let youtube_trailer_id = trailers
        .iter()
        .find(|video| video.official)
        .or_else(|| trailers.first())
        .and_then(|video| video.key.clone());
    let original_title = details
        .original_title
        .clone()
        .filter(|text| !text.is_empty());
    let mut alternative_titles: Vec<(String, String)> = Vec::new();
    for found in details
        .alternative_titles
        .iter()
        .flat_map(|titles| &titles.titles)
        .filter_map(|found| found.title.clone())
    {
        let clean = clean_movie_title(&found);
        if !clean.is_empty()
            && clean != clean_movie_title(&title)
            && !alternative_titles.iter().any(|(_, seen)| *seen == clean)
        {
            alternative_titles.push((found, clean));
        }
    }
    MovieMetadata {
        tmdb_id: i32::try_from(details.id).unwrap_or_default(),
        imdb_id: details.imdb_id.clone().filter(|id| !id.is_empty()),
        sort_title: sort_title(&title, details.id),
        clean_title: clean_movie_title(&title),
        clean_original_title: original_title.as_deref().map(clean_movie_title),
        original_title,
        status: status(in_cinemas, digital_release, physical_release, now).to_owned(),
        overview: details.overview.clone().filter(|text| !text.is_empty()),
        year,
        secondary_year,
        in_cinemas,
        physical_release,
        digital_release,
        runtime: details.runtime.unwrap_or_default().max(0),
        certification,
        studio: details
            .production_companies
            .iter()
            .find_map(|company| company.name.clone()),
        website: details.homepage.clone().filter(|url| !url.is_empty()),
        youtube_trailer_id,
        genres: details
            .genres
            .iter()
            .filter_map(|genre| genre.name.clone())
            .collect(),
        keywords: details
            .keywords
            .iter()
            .flat_map(|keywords| &keywords.keywords)
            .filter_map(|keyword| keyword.name.clone())
            .collect(),
        original_language: details
            .original_language
            .clone()
            .filter(|code| !code.is_empty()),
        images: Value::Array(images),
        ratings: tmdb_rating(details.vote_count, details.vote_average),
        popularity: details.popularity.unwrap_or_default() as f32,
        collection_tmdb_id: details
            .belongs_to_collection
            .as_ref()
            .and_then(|collection| i32::try_from(collection.id).ok()),
        collection_title: details
            .belongs_to_collection
            .as_ref()
            .and_then(|collection| collection.name.clone()),
        title,
        alternative_titles,
        translations: translations(details),
    }
}

/// Radarr's `MapTranslation` over TMDB's translations (D127). The language
/// is Radarr's ISO table's entry for language and country (`pt-br`) where
/// it has one, else for the language alone; Unknown when neither. A
/// translation without a title can't match a release, so it is left out.
fn translations(details: &MovieDetails) -> Vec<MovieTranslation> {
    details
        .translations
        .iter()
        .flat_map(|translations| &translations.translations)
        .filter_map(|translation| {
            let data = translation.data.as_ref()?;
            let title = data
                .title
                .clone()
                .filter(|title| !title.trim().is_empty())?;
            let clean_title = clean_movie_title(&title);
            if clean_title.is_empty() {
                return None;
            }
            let code = translation
                .iso_639_1
                .as_deref()
                .unwrap_or_default()
                .to_lowercase();
            let country = translation
                .iso_3166_1
                .as_deref()
                .unwrap_or_default()
                .to_lowercase();
            let language = MovieIsoLanguage::find(&format!("{code}-{country}"))
                .or_else(|| MovieIsoLanguage::find(&code))
                .map_or(MovieLanguage::UNKNOWN, |iso| iso.language);
            Some(MovieTranslation {
                title,
                clean_title,
                overview: data.overview.clone().filter(|text| !text.is_empty()),
                language_id: language.id,
            })
        })
        .collect()
}

/// How long after its cinema release Radarr takes a movie with neither a
/// physical nor a digital release date to be released.
pub const RELEASE_AFTER_CINEMAS: TimeDelta = TimeDelta::days(90);

/// Radarr's `PhysicalReleaseDate()`: the physical release, else
/// [`RELEASE_AFTER_CINEMAS`] after the cinema one.
#[must_use]
pub fn physical_release_date(
    physical: Option<DateTime<Utc>>,
    in_cinemas: Option<DateTime<Utc>>,
) -> Option<DateTime<Utc>> {
    physical.or_else(|| in_cinemas.map(|date| date + RELEASE_AFTER_CINEMAS))
}

/// Upstream's status rule (`MapMovie`).
fn status(
    in_cinemas: Option<DateTime<Utc>>,
    digital: Option<DateTime<Utc>>,
    physical: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> &'static str {
    let mut status = "announced";
    if let Some(cinemas) = in_cinemas
        && now > cinemas
    {
        status = "inCinemas";
        if physical.is_none() && digital.is_none() && now > cinemas + RELEASE_AFTER_CINEMAS {
            status = "released";
        }
    }
    if physical.is_some_and(|date| now >= date) || digital.is_some_and(|date| now >= date) {
        status = "released";
    }
    status
}

/// API v3 `Ratings` with TMDB's votes.
fn tmdb_rating(votes: Option<i64>, value: Option<f64>) -> Value {
    json!({"tmdb": {"votes": votes.unwrap_or_default(), "value": value.unwrap_or_default(), "type": "user"}})
}

/// Upstream's `MovieTitleNormalizer`: `Parser.NormalizeTitle` lowered,
/// with its titles worked out by hand.
#[must_use]
pub fn sort_title(title: &str, tmdb_id: i64) -> String {
    match tmdb_id {
        387_354 | 1_212_922 => return "a to z".to_owned(),
        888_700 => return "a to z the first alphabet".to_owned(),
        101_273 => return "a to zeppelin the story of led zeppelin".to_owned(),
        _ => {}
    }
    // `[^\w\s]` removed, then a leading article, then runs of spaces.
    let stripped: String = title
        .chars()
        .filter(|c| c.is_alphanumeric() || *c == '_' || c.is_whitespace())
        .collect();
    let lower = stripped.to_lowercase();
    let without_article = ["a ", "an ", "the "]
        .iter()
        .find_map(|article| {
            lower
                .strip_prefix(article)
                .map(|rest| rest.trim_start_matches(char::is_whitespace).to_owned())
        })
        .unwrap_or(lower);
    without_article
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// A day TMDB gives as `YYYY-MM-DD`.
fn parse_day(text: Option<&str>) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text?.get(..10)?, "%Y-%m-%d").ok()
}

/// A release moment: ISO 8601 with a time, or a bare day at midnight UTC.
fn parse_moment(text: Option<&str>) -> Option<DateTime<Utc>> {
    let text = text?;
    DateTime::parse_from_rfc3339(text)
        .map(|moment| moment.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            parse_day(Some(text)).map(|day| Utc.from_utc_datetime(&day.and_time(NaiveTime::MIN)))
        })
}

/// What a movie lookup term asks for (interim until the movie parser,
/// 17e, reads titles as upstream does).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieTerm {
    Tmdb(i64),
    Imdb(String),
    Title { title: String, year: Option<i32> },
    Nothing,
}

/// Upstream's lookup terms: `tmdb:`/`tmdbid:`, `imdb:`/`imdbid:`, a bare
/// IMDb id, IMDb and TMDB links, or a title with an optional trailing year
/// (`Heat 1995`, `Heat (1995)`).
#[must_use]
pub fn parse_movie_term(term: &str) -> MovieTerm {
    let term = term.trim();
    if term.is_empty() {
        return MovieTerm::Nothing;
    }
    let lower = term.to_ascii_lowercase();
    if let Some(at) = lower.find("imdb.com/title/tt") {
        let id: String = lower[at + "imdb.com/title/".len()..]
            .chars()
            .take_while(char::is_ascii_alphanumeric)
            .collect();
        return imdb_term(&id);
    }
    if let Some(at) = lower.find("themoviedb.org/movie/") {
        let id: String = lower[at + "themoviedb.org/movie/".len()..]
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        return id
            .parse()
            .ok()
            .filter(|id| *id > 0)
            .map_or(MovieTerm::Nothing, MovieTerm::Tmdb);
    }
    if let Some((prefix, id)) = lower.split_once(':') {
        let id = id.trim();
        match prefix.trim() {
            "tmdb" | "tmdbid" => {
                return id
                    .parse()
                    .ok()
                    .filter(|id| *id > 0)
                    .map_or(MovieTerm::Nothing, MovieTerm::Tmdb);
            }
            "imdb" | "imdbid" => return imdb_term(id),
            _ => {}
        }
    }
    if lower.starts_with("tt") && lower.len() > 2 && lower[2..].chars().all(|c| c.is_ascii_digit())
    {
        return imdb_term(&lower);
    }
    let words: Vec<&str> = term.split_whitespace().collect();
    if let Some((last, rest)) = words.split_last()
        && !rest.is_empty()
    {
        let year = last.trim_start_matches('(').trim_end_matches(')');
        if year.len() == 4
            && let Ok(year) = year.parse::<i32>()
            && (1800..=2200).contains(&year)
        {
            return MovieTerm::Title {
                title: rest.join(" "),
                year: Some(year),
            };
        }
    }
    MovieTerm::Title {
        title: term.to_owned(),
        year: None,
    }
}

fn imdb_term(id: &str) -> MovieTerm {
    let valid =
        id.len() >= 9 && id.starts_with("tt") && id[2..].chars().all(|c| c.is_ascii_digit());
    if valid {
        MovieTerm::Imdb(id.to_owned())
    } else {
        MovieTerm::Nothing
    }
}

/// Candidates for `term`, best first as TMDB ranks them. An id TMDB
/// doesn't know gives an empty list, not an error. Ids give the full
/// details; title search results carry less (no release dates by country,
/// runtime, genres or alternative titles).
///
/// # Errors
/// TMDB's, but for an unknown id.
pub async fn lookup_movies(
    tmdb: &TmdbClient,
    term: &str,
    certification_country: &str,
) -> Result<Vec<MovieCandidate>, TmdbError> {
    let now = Utc::now();
    let results = match parse_movie_term(term) {
        MovieTerm::Nothing => return Ok(Vec::new()),
        MovieTerm::Tmdb(id) => {
            return match tmdb.movie_details(id).await {
                Ok(details) => Ok(vec![candidate(movie_metadata(
                    &details,
                    certification_country,
                    now,
                ))]),
                Err(TmdbError::NotFound(_)) => Ok(Vec::new()),
                Err(error) => Err(error),
            };
        }
        MovieTerm::Imdb(id) => {
            let found = tmdb.find(&id, "imdb_id").await?.movie_results;
            let Some(first) = found.first() else {
                return Ok(Vec::new());
            };
            return match tmdb.movie_details(first.id).await {
                Ok(details) => Ok(vec![candidate(movie_metadata(
                    &details,
                    certification_country,
                    now,
                ))]),
                Err(TmdbError::NotFound(_)) => Ok(Vec::new()),
                Err(error) => Err(error),
            };
        }
        MovieTerm::Title { title, year } => tmdb.search_movie(&title, year).await?.results,
    };
    Ok(results
        .iter()
        .map(|result| candidate(search_metadata(result, now)))
        .collect())
}

fn candidate(metadata: MovieMetadata) -> MovieCandidate {
    MovieCandidate {
        title_slug: movie_title_slug(&metadata.title, metadata.tmdb_id),
        metadata,
    }
}

/// Upstream's `TitleSlug` for movies: the title's slug and the TMDB id
/// (`the-matrix-603`), unique as TMDB ids are.
#[must_use]
pub fn movie_title_slug(title: &str, tmdb_id: i32) -> String {
    let slug = title_slug(title);
    if slug.is_empty() {
        tmdb_id.to_string()
    } else {
        format!("{slug}-{tmdb_id}")
    }
}

/// What Radarr's discover adds beside the lists' movies (D162): TMDB's
/// trending or popular movies, mapped as search results are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscoverSource {
    Trending,
    Popular,
}

/// TMDB's first page of `source`'s movies.
///
/// # Errors
/// TMDB's.
pub async fn discover_movies(
    tmdb: &TmdbClient,
    source: DiscoverSource,
) -> Result<Vec<MovieCandidate>, TmdbError> {
    let results = match source {
        DiscoverSource::Trending => tmdb.trending_movies().await?,
        DiscoverSource::Popular => tmdb.popular_movies().await?,
    };
    let now = Utc::now();
    Ok(results
        .results
        .iter()
        .map(|result| candidate(search_metadata(result, now)))
        .collect())
}

pub(crate) fn search_metadata(result: &MovieSearchResult, now: DateTime<Utc>) -> MovieMetadata {
    let title = result
        .title
        .clone()
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| format!("TMDB {}", result.id));
    let released = parse_day(result.release_date.as_deref());
    let in_cinemas = released.map(|day| Utc.from_utc_datetime(&day.and_time(NaiveTime::MIN)));
    let mut images = Vec::new();
    if let Some(path) = &result.poster_path {
        images.push(json!({"coverType": "poster", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    if let Some(path) = &result.backdrop_path {
        images.push(json!({"coverType": "fanart", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    let original_title = result
        .original_title
        .clone()
        .filter(|text| !text.is_empty());
    MovieMetadata {
        tmdb_id: i32::try_from(result.id).unwrap_or_default(),
        sort_title: sort_title(&title, result.id),
        clean_title: clean_movie_title(&title),
        clean_original_title: original_title.as_deref().map(clean_movie_title),
        original_title,
        status: status(in_cinemas, None, None, now).to_owned(),
        overview: result.overview.clone().filter(|text| !text.is_empty()),
        year: released.map_or(0, |day| day.year()),
        in_cinemas,
        original_language: result
            .original_language
            .clone()
            .filter(|code| !code.is_empty()),
        images: Value::Array(images),
        ratings: tmdb_rating(result.vote_count, result.vote_average),
        popularity: result.popularity.unwrap_or_default() as f32,
        title,
        ..MovieMetadata::default()
    }
}

/// Why a movie refresh didn't happen.
#[derive(Debug, thiserror::Error)]
pub enum MovieRefreshError {
    #[error(transparent)]
    Tmdb(#[from] TmdbError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
    #[error("movie {0} is not in the library")]
    MissingMovie(i32),
}

/// Radarr's `MapCast` and `MapCrew` over TMDB's credits (D147): the cast
/// in billing order, then the crew numbered as TMDB lists it; a role
/// without a `credit_id` or a name is dropped.
pub fn movie_credits(details: &MovieDetails) -> Vec<NewMovieCredit> {
    let Some(credits) = &details.credits else {
        return Vec::new();
    };
    let credit = |entry: &MovieCreditEntry, kind: &str, order: i32| {
        let credit_tmdb_id = entry.credit_id.clone().filter(|id| !id.is_empty())?;
        let name = entry.name.clone().filter(|name| !name.is_empty())?;
        Some(NewMovieCredit {
            credit_tmdb_id,
            person_tmdb_id: i32::try_from(entry.id).ok()?,
            name,
            kind: kind.to_owned(),
            character: entry.character.clone(),
            department: entry.department.clone(),
            job: entry.job.clone(),
            credit_order: order,
            headshot_url: entry
                .profile_path
                .as_ref()
                .map(|path| format!("{IMAGE_BASE}{path}")),
        })
    };
    let cast = credits
        .cast
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let order = entry
                .order
                .unwrap_or_else(|| i32::try_from(index).unwrap_or(i32::MAX));
            let mut cast = credit(entry, "cast", order)?;
            cast.department = None;
            cast.job = None;
            Some(cast)
        });
    let crew = credits
        .crew
        .iter()
        .enumerate()
        .filter_map(|(index, entry)| {
            let mut crew = credit(entry, "crew", i32::try_from(index).unwrap_or(i32::MAX))?;
            crew.character = None;
            Some(crew)
        });
    cast.chain(crew).collect()
}

/// Upstream's `RefreshMovieService` for one movie: TMDB's details written
/// in one transaction. A movie TMDB no longer has is marked `deleted`, as
/// upstream, and kept.
///
/// # Errors
/// TMDB's or the database's; the movie gone.
pub async fn refresh_movie(
    pool: &PgPool,
    tmdb: &TmdbClient,
    movie_id: i32,
    certification_country: &str,
) -> Result<(), MovieRefreshError> {
    let Some(movie) = movies::movie(pool, movie_id).await? else {
        return Err(MovieRefreshError::MissingMovie(movie_id));
    };
    let details = match tmdb.movie_details(i64::from(movie.tmdb_id)).await {
        Ok(details) => details,
        Err(TmdbError::NotFound(_)) => {
            tracing::warn!(
                movie_id,
                tmdb_id = movie.tmdb_id,
                "movie no longer on TMDB; marked deleted"
            );
            movies::set_movie_status(pool, movie_id, "deleted").await?;
            return Ok(());
        }
        Err(error) => return Err(error.into()),
    };
    let metadata = movie_metadata(&details, certification_country, Utc::now());
    let mut transaction = pool.begin().await?;
    if !movies::update_movie_metadata(&mut transaction, movie_id, &metadata).await? {
        return Err(MovieRefreshError::MissingMovie(movie_id));
    }
    movies::replace_movie_credits(&mut transaction, movie_id, &movie_credits(&details)).await?;
    transaction.commit().await?;
    tracing::info!(movie_id, title = %metadata.title, "movie refreshed");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmdb::models::{
        AlternativeTitle, AlternativeTitles, CountryReleaseDates, Named, ReleaseDatesByCountry,
        Video, Videos,
    };

    fn moment(text: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(text)
            .unwrap()
            .with_timezone(&Utc)
    }

    fn release(release_type: i32, date: &str, certification: &str) -> ReleaseDate {
        ReleaseDate {
            certification: Some(certification.to_owned()),
            release_date: Some(date.to_owned()),
            release_type,
        }
    }

    fn heat() -> MovieDetails {
        serde_json::from_value(json!({
            "id": 949, "imdb_id": "tt0113277", "title": "Heat", "original_title": "Heat",
            "original_language": "en", "overview": "Obsessive master thief...",
            "release_date": "1995-12-15", "runtime": 170, "homepage": "",
            "popularity": 12.5, "vote_average": 7.9, "vote_count": 7000,
            "poster_path": "/p.jpg", "backdrop_path": "/b.jpg",
            "genres": [{"id": 1, "name": "Action"}, {"id": 2, "name": "Crime"}],
            "production_companies": [{"name": "Regency"}, {"name": "Forward Pass"}],
            "belongs_to_collection": null
        }))
        .unwrap()
    }

    #[test]
    fn details_map_as_upstream() {
        let mut details = heat();
        details.release_dates = Some(ReleaseDatesByCountry {
            results: vec![
                CountryReleaseDates {
                    iso_3166_1: "DE".to_owned(),
                    release_dates: vec![release(THEATRICAL, "1995-11-01T00:00:00.000Z", "16")],
                },
                CountryReleaseDates {
                    iso_3166_1: "US".to_owned(),
                    release_dates: vec![
                        release(PREMIERE, "1994-12-06T00:00:00.000Z", ""),
                        release(THEATRICAL, "1995-12-15T00:00:00.000Z", "R"),
                        release(PHYSICAL, "1996-06-01T00:00:00.000Z", ""),
                    ],
                },
            ],
        });
        details.alternative_titles = Some(AlternativeTitles {
            titles: vec![
                AlternativeTitle {
                    iso_3166_1: Some("FR".to_owned()),
                    title: Some("Heat (1995)".to_owned()),
                },
                AlternativeTitle {
                    iso_3166_1: Some("DE".to_owned()),
                    title: Some("HEAT".to_owned()),
                },
            ],
        });
        details.videos = Some(Videos {
            results: vec![
                Video {
                    key: Some("fan".to_owned()),
                    site: Some("YouTube".to_owned()),
                    video_type: Some("Trailer".to_owned()),
                    official: false,
                },
                Video {
                    key: Some("tease".to_owned()),
                    site: Some("YouTube".to_owned()),
                    video_type: Some("Teaser".to_owned()),
                    official: true,
                },
                Video {
                    key: Some("real".to_owned()),
                    site: Some("YouTube".to_owned()),
                    video_type: Some("Trailer".to_owned()),
                    official: true,
                },
            ],
        });
        let meta = movie_metadata(&details, "US", moment("2026-01-01T00:00:00Z"));
        assert_eq!(meta.tmdb_id, 949);
        assert_eq!(meta.imdb_id.as_deref(), Some("tt0113277"));
        assert_eq!(
            (
                meta.title.as_str(),
                meta.sort_title.as_str(),
                meta.clean_title.as_str()
            ),
            ("Heat", "heat", "heat")
        );
        assert_eq!(meta.year, 1995);
        assert_eq!(meta.secondary_year, Some(1994), "the premiere's year");
        assert_eq!(
            meta.in_cinemas,
            Some(moment("1995-12-15T00:00:00Z")),
            "the country's, not Germany's earlier one"
        );
        assert_eq!(meta.physical_release, Some(moment("1996-06-01T00:00:00Z")));
        assert_eq!(meta.digital_release, None);
        assert_eq!(meta.status, "released");
        assert_eq!(meta.certification.as_deref(), Some("R"));
        assert_eq!(meta.studio.as_deref(), Some("Regency"));
        assert_eq!(meta.website, None);
        assert_eq!(meta.youtube_trailer_id.as_deref(), Some("real"));
        assert_eq!(meta.genres, ["Action", "Crime"]);
        assert_eq!(meta.runtime, 170);
        assert_eq!(
            meta.alternative_titles,
            [("Heat (1995)".to_owned(), "heat1995".to_owned())],
            "the title itself is left out"
        );
        assert_eq!(meta.ratings["tmdb"]["votes"], 7000);
        assert_eq!(meta.images.as_array().map(Vec::len), Some(2));
        // Without a release in the country, the earliest anywhere.
        let meta = movie_metadata(&details, "GB", moment("2026-01-01T00:00:00Z"));
        assert_eq!(meta.in_cinemas, Some(moment("1995-11-01T00:00:00Z")));
        assert_eq!(meta.certification, None);
        let _ = Named { name: None };
    }

    #[test]
    fn statuses_follow_the_dates() {
        let cinemas = Some(moment("2026-06-01T00:00:00Z"));
        let home = Some(moment("2026-09-01T00:00:00Z"));
        assert_eq!(
            status(None, None, None, moment("2026-01-01T00:00:00Z")),
            "announced"
        );
        assert_eq!(
            status(cinemas, None, home, moment("2026-05-01T00:00:00Z")),
            "announced"
        );
        assert_eq!(
            status(cinemas, None, home, moment("2026-07-01T00:00:00Z")),
            "inCinemas"
        );
        assert_eq!(
            status(cinemas, home, None, moment("2026-09-01T00:00:00Z")),
            "released"
        );
        assert_eq!(
            status(cinemas, None, None, moment("2026-08-29T00:00:00Z")),
            "inCinemas"
        );
        assert_eq!(
            status(cinemas, None, None, moment("2026-09-01T00:00:00Z")),
            "released",
            "90 days on"
        );
    }

    #[test]
    fn sort_titles_as_upstream() {
        assert_eq!(
            sort_title("The Lord of the Rings: The Two Towers", 1),
            "lord of the rings the two towers"
        );
        assert_eq!(sort_title("A Quiet Place", 2), "quiet place");
        assert_eq!(sort_title("Am\u{e9}lie", 3), "am\u{e9}lie");
        assert_eq!(sort_title("A to Z", 387_354), "a to z");
        assert_eq!(movie_title_slug("The Matrix", 603), "the-matrix-603");
    }

    #[test]
    fn lookup_terms() {
        assert_eq!(parse_movie_term("tmdb:603"), MovieTerm::Tmdb(603));
        assert_eq!(parse_movie_term("TMDBID: 603"), MovieTerm::Tmdb(603));
        assert_eq!(
            parse_movie_term("imdb:tt0133093"),
            MovieTerm::Imdb("tt0133093".to_owned())
        );
        assert_eq!(
            parse_movie_term("tt0133093"),
            MovieTerm::Imdb("tt0133093".to_owned())
        );
        assert_eq!(
            parse_movie_term("https://www.imdb.com/title/tt0133093/?ref=x"),
            MovieTerm::Imdb("tt0133093".to_owned())
        );
        assert_eq!(
            parse_movie_term("https://www.themoviedb.org/movie/603-the-matrix"),
            MovieTerm::Tmdb(603)
        );
        assert_eq!(parse_movie_term("imdb:nope"), MovieTerm::Nothing);
        assert_eq!(
            parse_movie_term("Heat (1995)"),
            MovieTerm::Title {
                title: "Heat".to_owned(),
                year: Some(1995)
            }
        );
        assert_eq!(
            parse_movie_term("2001"),
            MovieTerm::Title {
                title: "2001".to_owned(),
                year: None
            },
            "a year alone is a title"
        );
        assert_eq!(
            parse_movie_term("Blade Runner 2049"),
            MovieTerm::Title {
                title: "Blade Runner".to_owned(),
                year: Some(2049)
            },
            "upstream reads a trailing year the same way"
        );
        assert_eq!(parse_movie_term("  "), MovieTerm::Nothing);
    }

    #[test]
    fn credits_map_as_radarr_maps_them() {
        let mut details = heat();
        assert!(movie_credits(&details).is_empty(), "no credits asked for");
        details.credits = serde_json::from_value(json!({
            "cast": [
                {"id": 1, "credit_id": "a", "name": "Lead", "character": "Thief",
                 "order": 0, "profile_path": "/lead.jpg", "department": "Acting"},
                {"id": 2, "credit_id": "b", "name": "", "order": 1},
                {"id": 3, "credit_id": "c", "name": "Second", "character": "Cop"}
            ],
            "crew": [
                {"id": 4, "credit_id": "d", "name": "Maker", "department": "Directing",
                 "job": "Director", "character": "ignored"},
                {"id": 5, "name": "No credit id", "job": "Writer"}
            ]
        }))
        .unwrap();
        let credits = movie_credits(&details);
        // Id, kind, order, character, job.
        type Shown<'a> = (&'a str, &'a str, i32, Option<&'a str>, Option<&'a str>);
        let shown: Vec<Shown<'_>> = credits
            .iter()
            .map(|credit| {
                (
                    credit.credit_tmdb_id.as_str(),
                    credit.kind.as_str(),
                    credit.credit_order,
                    credit.character.as_deref(),
                    credit.job.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            shown,
            [
                ("a", "cast", 0, Some("Thief"), None),
                ("c", "cast", 2, Some("Cop"), None),
                ("d", "crew", 0, None, Some("Director")),
            ],
            "nameless and id-less roles dropped; a cast order defaults to the position"
        );
        assert_eq!(
            credits[0].headshot_url.as_deref(),
            Some("https://image.tmdb.org/t/p/original/lead.jpg")
        );
        assert_eq!(credits[0].department, None);
    }
}
