//! Which movie a release is for (D128): Radarr's `ParsingService.Map` and
//! `GetMovie`, and the `MovieService.FindByTitle` and
//! `FindByTitleCandidates` they call, over every movie's identity loaded
//! by the caller (upstream asks the database for the candidates; here they
//! are picked from the loaded list the same way). Ported from Radarr
//! (GPLv3, Copyright Team Radarr).

use denkeeper_parser::movie_title_parser::{clean_movie_title, parse_movie_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_parser::title_parser::normalize_imdb_id;

/// How a movie is recognized in a release name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MovieIdentity {
    pub id: i32,
    pub tmdb_id: i32,
    /// `tt` and digits, as stored.
    pub imdb_id: Option<String>,
    /// 0 when unknown.
    pub year: i32,
    pub secondary_year: Option<i32>,
    /// Radarr's `CleanTitle` ([`clean_movie_title`]), as are the others.
    pub clean_title: String,
    pub clean_original_title: Option<String>,
    pub alternative_titles: Vec<String>,
    pub translations: Vec<String>,
}

/// Radarr's `MovieMatchType`, as its parsing service gives it (it never
/// gives `Alias`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieMatchType {
    Title,
    /// An IMDb or TMDB id from the indexer, or the searched movie's.
    Id,
}

/// Radarr's `FindMovieResult`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MovieMatch {
    Found {
        movie_id: i32,
        by: MovieMatchType,
    },
    /// Several movies fit (upstream's `MultipleMoviesFoundException`).
    Ambiguous {
        movie_ids: Vec<i32>,
    },
    NotFound,
}

/// Radarr's `RomanNumeralParser.GetArabicRomanNumeralsMapping()`: 1 to 20,
/// in that order.
const ROMAN_NUMERALS: [(&str, &str); 20] = [
    ("1", "I"),
    ("2", "II"),
    ("3", "III"),
    ("4", "IV"),
    ("5", "V"),
    ("6", "VI"),
    ("7", "VII"),
    ("8", "VIII"),
    ("9", "IX"),
    ("10", "X"),
    ("11", "XI"),
    ("12", "XII"),
    ("13", "XIII"),
    ("14", "XIV"),
    ("15", "XV"),
    ("16", "XVI"),
    ("17", "XVII"),
    ("18", "XVIII"),
    ("19", "XIX"),
    ("20", "XX"),
];

/// Radarr's `Map` for a release: the indexer's IMDb id (empty or `0` for
/// none), then its TMDB id (0 for none), then the searched movie when
/// `target` is given, else the library by title and year.
#[must_use]
pub fn find_movie(
    movies: &[MovieIdentity],
    parsed: &ParsedMovieInfo,
    imdb_id: &str,
    tmdb_id: i32,
    target: Option<&MovieIdentity>,
) -> MovieMatch {
    if !imdb_id.trim().is_empty()
        && imdb_id != "0"
        && let Some(found) = by_imdb_id(movies, parsed, imdb_id)
    {
        return found;
    }
    if tmdb_id > 0
        && let Some(found) = by_tmdb_id(movies, parsed, tmdb_id)
    {
        return found;
    }
    match target {
        Some(target) => by_search_target(parsed, imdb_id, tmdb_id, target),
        None => by_title_and_or_year(movies, parsed),
    }
}

/// Radarr's `GetMovie`: the title parsed, or as given when it doesn't
/// parse.
#[must_use]
pub fn get_movie(movies: &[MovieIdentity], title: &str) -> MovieMatch {
    match parse_movie_title(title, false) {
        Some(parsed) => by_title_and_or_year(movies, &parsed),
        None => {
            let titles = [title.to_owned()];
            let (candidates, other_titles) = title_candidates(movies, &titles);
            find_by_title(&titles, None, &other_titles, &candidates)
        }
    }
}

/// Radarr's `FindByTitle(titles, year, otherTitles, candidates)`: the
/// candidates whose title or original title is one of `titles`, else whose
/// title is one of `other_titles`, else whose alternative titles, else
/// whose translations are one of either; each step only those of `year`
/// (or secondary year) when given.
#[must_use]
pub fn find_by_title(
    titles: &[String],
    year: Option<i32>,
    other_titles: &[String],
    candidates: &[&MovieIdentity],
) -> MovieMatch {
    let clean: Vec<String> = titles
        .iter()
        .map(|title| clean_movie_title(title).to_lowercase())
        .collect();
    let named = |title: &String| clean.contains(title) || other_titles.contains(title);
    let steps: [&dyn Fn(&MovieIdentity) -> bool; 4] = [
        &|movie| {
            clean.contains(&movie.clean_title)
                || movie
                    .clean_original_title
                    .as_ref()
                    .is_some_and(|original| clean.contains(original))
        },
        &|movie| other_titles.contains(&movie.clean_title),
        &|movie| movie.alternative_titles.iter().any(named),
        &|movie| movie.translations.iter().any(named),
    ];
    for step in steps {
        let found: Vec<i32> = candidates
            .iter()
            .filter(|movie| step(movie) && of_year(movie, year))
            .map(|movie| movie.id)
            .collect();
        match found.as_slice() {
            [] => {}
            [movie_id] => {
                return MovieMatch::Found {
                    movie_id: *movie_id,
                    by: MovieMatchType::Title,
                };
            }
            _ => return MovieMatch::Ambiguous { movie_ids: found },
        }
    }
    MovieMatch::NotFound
}

/// Radarr's `FindByTitleCandidates`: the movies whose title, original
/// title, alternative or translated title is one of the titles' clean,
/// "roman" or "arabic" forms, and those other forms.
///
/// Upstream replaces each number 1 to 20 by its numeral in turn, so `12`
/// becomes `I2` and then `III`; and it looks for upper-case numerals in
/// the lower-case title, so the "arabic" form is the clean title itself.
/// Both are kept.
#[must_use]
pub fn title_candidates<'a>(
    movies: &'a [MovieIdentity],
    titles: &[String],
) -> (Vec<&'a MovieIdentity>, Vec<String>) {
    let mut lookup = Vec::new();
    let mut other_titles = Vec::new();
    for title in titles {
        let clean = clean_movie_title(title).to_lowercase();
        let mut roman = clean.clone();
        let mut arabic = clean.clone();
        for (number, numeral) in ROMAN_NUMERALS {
            roman = roman.replace(number, numeral);
            arabic = arabic.replace(numeral, number);
        }
        let roman = roman.to_lowercase();
        other_titles.extend([arabic.clone(), roman.clone()]);
        lookup.extend([clean, arabic, roman]);
    }
    let by_title = movies.iter().filter(|movie| {
        lookup.contains(&movie.clean_title)
            || movie
                .clean_original_title
                .as_ref()
                .is_some_and(|original| lookup.contains(original))
    });
    let by_alternative = movies.iter().filter(|movie| {
        movie
            .alternative_titles
            .iter()
            .any(|title| lookup.contains(title))
    });
    let by_translation = movies.iter().filter(|movie| {
        movie
            .translations
            .iter()
            .any(|title| lookup.contains(title))
    });
    let mut candidates: Vec<&MovieIdentity> = Vec::new();
    for movie in by_title.chain(by_alternative).chain(by_translation) {
        if !candidates.iter().any(|seen| seen.id == movie.id) {
            candidates.push(movie);
        }
    }
    (candidates, other_titles)
}

/// Upstream's `AllWithYear`.
fn of_year(movie: &MovieIdentity, year: Option<i32>) -> bool {
    year.is_none_or(|year| movie.year == year || movie.secondary_year == Some(year))
}

/// The year check upstream makes on an id match: a release without a year
/// (or one before 1800) fits any.
fn year_fits(movie: &MovieIdentity, parsed: &ParsedMovieInfo) -> bool {
    parsed.year < 1800 || movie.year == parsed.year || movie.secondary_year == Some(parsed.year)
}

fn by_imdb_id(
    movies: &[MovieIdentity],
    parsed: &ParsedMovieInfo,
    imdb_id: &str,
) -> Option<MovieMatch> {
    let imdb_id = normalize_imdb_id(imdb_id)?;
    let movie = movies
        .iter()
        .find(|movie| movie.imdb_id.as_deref() == Some(imdb_id.as_str()))?;
    year_fits(movie, parsed).then_some(MovieMatch::Found {
        movie_id: movie.id,
        by: MovieMatchType::Id,
    })
}

fn by_tmdb_id(
    movies: &[MovieIdentity],
    parsed: &ParsedMovieInfo,
    tmdb_id: i32,
) -> Option<MovieMatch> {
    let movie = movies.iter().find(|movie| movie.tmdb_id == tmdb_id)?;
    year_fits(movie, parsed).then_some(MovieMatch::Found {
        movie_id: movie.id,
        by: MovieMatchType::Id,
    })
}

/// Upstream's `TryGetMovieByTitleAndOrYear`: with the year when the
/// release has one after 1800, else without.
fn by_title_and_or_year(movies: &[MovieIdentity], parsed: &ParsedMovieInfo) -> MovieMatch {
    let (candidates, other_titles) = title_candidates(movies, &parsed.movie_titles);
    let year = (parsed.year > 1800).then_some(parsed.year);
    find_by_title(&parsed.movie_titles, year, &other_titles, &candidates)
}

/// Upstream's `TryGetMovieBySearchCriteria`: the searched movie when one of
/// its titles is the release's (numbers 1 to 20 also as lower-case
/// numerals) and the year fits, or when the release's TMDB or IMDb id is
/// the movie's.
fn by_search_target(
    parsed: &ParsedMovieInfo,
    imdb_id: &str,
    tmdb_id: i32,
    target: &MovieIdentity,
) -> MovieMatch {
    let mut possible: Vec<&str> = vec![target.clean_title.as_str()];
    possible.extend(target.clean_original_title.as_deref());
    possible.extend(target.alternative_titles.iter().map(String::as_str));
    possible.extend(target.translations.iter().map(String::as_str));
    let clean: Vec<String> = parsed
        .movie_titles
        .iter()
        .map(|title| clean_movie_title(title))
        .collect();
    let named = possible.iter().any(|title| {
        clean.iter().any(|parsed| parsed == title)
            || ROMAN_NUMERALS.iter().any(|(number, numeral)| {
                let numeral = numeral.to_lowercase();
                let as_numeral = title.replace(number, &numeral);
                clean.iter().any(|parsed| {
                    *parsed == as_numeral || parsed.replace(number, &numeral) == *title
                })
            })
    });
    if named && year_fits(target, parsed) {
        return MovieMatch::Found {
            movie_id: target.id,
            by: MovieMatchType::Title,
        };
    }
    let by_id = (tmdb_id > 0 && tmdb_id == target.tmdb_id)
        || normalize_imdb_id(imdb_id).is_some_and(|id| target.imdb_id.as_deref() == Some(&id));
    if by_id {
        return MovieMatch::Found {
            movie_id: target.id,
            by: MovieMatchType::Id,
        };
    }
    MovieMatch::NotFound
}
