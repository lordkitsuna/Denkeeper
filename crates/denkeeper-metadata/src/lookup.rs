//! Series lookup (`/api/v5/series/lookup`): a search term to TMDB candidates.
//!
//! Terms work as Sonarr's: `tmdb:123` asks for one series by TMDB id, `tvdb:81189`
//! and `imdb:tt0903747` go through TMDB's `/find`, anything else is a title
//! search (first page only). The prefix check ignores case, and `tvdbid:` /
//! `tmdbid:` are accepted as upstream's Skyhook does.

use denkeeper_db::library::SeriesMetadata;
use serde_json::{Value, json};

use crate::refresh::{IMAGE_BASE, clean_title, parse_date, series_metadata, sort_title};
use crate::tmdb::models::SearchResult;
use crate::tmdb::{TmdbClient, TmdbError};

/// A series TMDB knows, not necessarily in the library.
#[derive(Debug, Clone, PartialEq)]
pub struct SeriesCandidate {
    pub tmdb_id: i64,
    /// `the-office`: lowercase words joined by `-`.
    pub title_slug: String,
    /// Search results carry less than a full lookup: no status, network,
    /// runtime or genres.
    pub metadata: SeriesMetadata,
}

/// What a lookup term asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LookupTerm {
    Tmdb(i64),
    /// An id under another provider, with TMDB's `external_source` name.
    External {
        id: String,
        source: &'static str,
    },
    Title(String),
    /// Blank, or a prefixed id that isn't one.
    Nothing,
}

#[must_use]
pub fn parse_term(term: &str) -> LookupTerm {
    let term = term.trim();
    if term.is_empty() {
        return LookupTerm::Nothing;
    }
    let Some((prefix, id)) = term.split_once(':') else {
        return LookupTerm::Title(term.to_owned());
    };
    let id = id.trim();
    match prefix.trim().to_ascii_lowercase().as_str() {
        "tmdb" | "tmdbid" => id
            .parse::<i64>()
            .ok()
            .filter(|id| *id > 0)
            .map_or(LookupTerm::Nothing, LookupTerm::Tmdb),
        "tvdb" | "tvdbid" if is_positive_number(id) => LookupTerm::External {
            id: id.to_owned(),
            source: "tvdb_id",
        },
        "imdb" if is_imdb_id(id) => LookupTerm::External {
            id: id.to_ascii_lowercase(),
            source: "imdb_id",
        },
        "tvdb" | "tvdbid" | "imdb" => LookupTerm::Nothing,
        // "Star Trek: Picard" is a title, not a prefix.
        _ => LookupTerm::Title(term.to_owned()),
    }
}

/// Candidates for `term`, best first as TMDB ranks them. An id TMDB doesn't
/// know gives an empty list, not an error.
pub async fn lookup_series(
    tmdb: &TmdbClient,
    term: &str,
) -> Result<Vec<SeriesCandidate>, TmdbError> {
    let results = match parse_term(term) {
        LookupTerm::Nothing => return Ok(Vec::new()),
        LookupTerm::Tmdb(id) => {
            return match tmdb.tv_details(id).await {
                Ok(details) => Ok(vec![candidate(details.id, series_metadata(&details, &[]))]),
                Err(TmdbError::NotFound(_)) => Ok(Vec::new()),
                Err(error) => Err(error),
            };
        }
        LookupTerm::External { id, source } => tmdb.find(&id, source).await?.tv_results,
        LookupTerm::Title(title) => tmdb.search_tv(&title, 1).await?.results,
    };
    Ok(results
        .iter()
        .map(|result| candidate(result.id, search_metadata(result)))
        .collect())
}

fn candidate(tmdb_id: i64, metadata: SeriesMetadata) -> SeriesCandidate {
    SeriesCandidate {
        tmdb_id,
        title_slug: title_slug(&metadata.title),
        metadata,
    }
}

fn search_metadata(result: &SearchResult) -> SeriesMetadata {
    let title = result
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("TMDB {}", result.id));
    let first_aired = parse_date(result.first_air_date.as_deref());
    let images = match &result.poster_path {
        Some(path) => json!([{"coverType": "poster", "remoteUrl": format!("{IMAGE_BASE}{path}")}]),
        None => Value::Array(Vec::new()),
    };
    SeriesMetadata {
        sort_title: sort_title(&title),
        clean_title: clean_title(&title),
        original_title: result.original_name.clone(),
        overview: result.overview.clone().filter(|text| !text.is_empty()),
        year: first_aired.map(|date| chrono::Datelike::year(&date)),
        first_aired,
        images,
        title,
        ..SeriesMetadata::default()
    }
}

/// Lowercase letters and digits, words joined by `-`.
#[must_use]
pub fn title_slug(title: &str) -> String {
    let mut slug = String::with_capacity(title.len());
    let mut pending_dash = false;
    for character in title.chars() {
        if character.is_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.extend(character.to_lowercase());
        } else if character != '\'' {
            pending_dash = true;
        }
    }
    slug
}

fn is_positive_number(text: &str) -> bool {
    !text.is_empty()
        && text.bytes().all(|byte| byte.is_ascii_digit())
        && text.bytes().any(|byte| byte != b'0')
}

fn is_imdb_id(text: &str) -> bool {
    text.get(..2)
        .is_some_and(|start| start.eq_ignore_ascii_case("tt"))
        && is_positive_number(&text[2..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_with_wide_characters_dont_panic() {
        assert!(
            !is_imdb_id("té"),
            "a short id with a wide character is no IMDb id"
        );
        assert!(
            !is_imdb_id("éé1"),
            "wide characters in place of tt are no IMDb id"
        );
        assert!(is_imdb_id("TT0903747"), "an IMDb id's prefix ignores case");
    }

    #[test]
    fn terms() {
        assert_eq!(parse_term(" TMDB:1396 "), LookupTerm::Tmdb(1396));
        assert_eq!(parse_term("tmdbid: 1396"), LookupTerm::Tmdb(1396));
        assert_eq!(
            parse_term("tvdb:81189"),
            LookupTerm::External {
                id: "81189".to_owned(),
                source: "tvdb_id"
            }
        );
        assert_eq!(
            parse_term("imdb:TT0903747"),
            LookupTerm::External {
                id: "tt0903747".to_owned(),
                source: "imdb_id"
            }
        );
        assert_eq!(parse_term("tvdb:abc"), LookupTerm::Nothing);
        assert_eq!(parse_term("tmdb:0"), LookupTerm::Nothing);
        assert_eq!(parse_term("   "), LookupTerm::Nothing);
        assert_eq!(
            parse_term("Star Trek: Picard"),
            LookupTerm::Title("Star Trek: Picard".to_owned())
        );
        assert_eq!(
            parse_term("breaking bad"),
            LookupTerm::Title("breaking bad".to_owned())
        );
    }

    #[test]
    fn slugs() {
        assert_eq!(title_slug("The Office (US)"), "the-office-us");
        assert_eq!(title_slug("Grey's Anatomy"), "greys-anatomy");
        assert_eq!(title_slug("  Kim Possible!  "), "kim-possible");
    }
}
