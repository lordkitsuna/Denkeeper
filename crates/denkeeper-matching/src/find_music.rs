//! Which artist and albums a release is for (D177): Lidarr's
//! `ParsingService` (`GetArtist`, `Map`, `GetAlbums`), the
//! `ArtistService` and `AlbumService` finders it calls (exact, then fuzzy
//! by its scoring functions) and its `AlbumYearMatcher`, over the
//! identities the caller loads (upstream asks the database; here they are
//! picked from the loaded lists the same way). Ported from Lidarr (GPLv3,
//! Copyright Team Lidarr).

use std::cmp::Ordering;

use chrono::{Datelike, NaiveDate};
use denkeeper_parser::music_title::clean_artist_name;
use denkeeper_parser::music_title_parser::{
    ParsedAlbumInfo, parse_album_title, remove_after_dash, remove_brackets_and_contents,
};

use crate::fuzzy::{fuzzy_contains, fuzzy_match};

/// Upstream's `AlbumYearMatchingOptions`.
pub mod year_options {
    /// Years apart still counted as the same release.
    pub const EXACT_MATCH_YEAR_TOLERANCE: i32 = 1;
    pub const FUZZY_MATCH_MAX_YEAR_DIFF: i32 = 3;
    /// Further apart than this is no match.
    pub const HARD_REJECT_YEAR_DIFF: i32 = 5;
    pub const EXACT_YEAR_BONUS: f64 = 0.20;
    pub const CLOSE_YEAR_BONUS: f64 = 0.10;
    pub const YEAR_PENALTY_PER_YEAR: f64 = 0.05;
    pub const TITLE_MIN_THRESHOLD_WITH_YEAR: f64 = 0.55;
    pub const TITLE_FUZZ_THRESHOLD: f64 = 0.70;
    pub const TITLE_FUZZ_GAP: f64 = 0.40;
}

use year_options as opts;

/// An artist as matching sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicArtistIdentity {
    pub id: i32,
    pub name: String,
    /// Lidarr's `CleanName` ([`clean_artist_name`]).
    pub clean_name: String,
    /// MusicBrainz's other names for the artist.
    pub aliases: Vec<String>,
    /// The aliases and the name, cleaned ([`clean_artist_name`]): cleaned
    /// once here, not for each title scored (D181).
    pub clean_names: Vec<String>,
    pub monitored: bool,
}

impl MusicArtistIdentity {
    /// An identity with its [`Self::clean_names`] made.
    #[must_use]
    pub fn new(
        id: i32,
        name: String,
        clean_name: String,
        aliases: Vec<String>,
        monitored: bool,
    ) -> Self {
        let clean_names = aliases
            .iter()
            .chain(std::iter::once(&name))
            .map(|name| clean_artist_name(name))
            .collect();
        Self {
            id,
            name,
            clean_name,
            aliases,
            clean_names,
            monitored,
        }
    }
}

/// An album as matching sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct MusicAlbumIdentity {
    pub id: i32,
    pub title: String,
    /// Lidarr's `CleanTitle` ([`clean_artist_name`] of the title).
    pub clean_title: String,
    pub release_date: Option<NaiveDate>,
    pub monitored: bool,
    pub any_release_ok: bool,
    /// Secondary type names (`Compilation`, `Live`, ...).
    pub secondary_types: Vec<String>,
    pub releases: Vec<MusicReleaseDate>,
}

/// One of an album's releases, for remasters and editions of other years.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicReleaseDate {
    pub release_date: Option<NaiveDate>,
    pub monitored: bool,
}

/// What a search was for (upstream's `SearchCriteriaBase` as the music
/// parsing service reads it).
#[derive(Debug, Clone, Copy)]
pub struct MusicSearchCriteria<'a> {
    pub artist: &'a MusicArtistIdentity,
    pub albums: &'a [MusicAlbumIdentity],
}

/// Upstream's `YearMatchConfidence` for an album's year.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum YearConfidence {
    None,
    Low,
    Medium,
    High,
}

/// Upstream's `AlbumYearMatchResult`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AlbumYearMatch {
    pub is_match: bool,
    /// `None` when no year was given.
    pub year_difference: Option<i32>,
    /// Added to a title score: a bonus for the same or the next year, a
    /// penalty further apart.
    pub score_adjustment: f64,
    pub confidence: YearConfidence,
}

impl AlbumYearMatch {
    const NO_YEAR: Self = Self {
        is_match: true,
        year_difference: None,
        score_adjustment: 0.0,
        confidence: YearConfidence::None,
    };

    fn matched(year_difference: i32, score_adjustment: f64, confidence: YearConfidence) -> Self {
        Self {
            is_match: true,
            year_difference: Some(year_difference),
            score_adjustment,
            confidence,
        }
    }
}

/// Several artists have the name (upstream's
/// `MultipleArtistsFoundException`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MultipleArtistsFound {
    pub artist_ids: Vec<i32>,
}

/// A release's artist and albums (upstream's `RemoteAlbum` as `Map` fills
/// it).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicMapping {
    /// `None` when no artist fits; the albums are then empty.
    pub artist: Option<MusicArtistIdentity>,
    pub albums: Vec<MusicAlbumIdentity>,
}

/// Upstream's `AlbumYearMatcher.Match(DateTime?, int?)`.
#[must_use]
pub fn year_match(release_date: Option<NaiveDate>, parsed_year: Option<i32>) -> AlbumYearMatch {
    let Some(parsed_year) = parsed_year else {
        return AlbumYearMatch::NO_YEAR;
    };
    let Some(release_date) = release_date else {
        return AlbumYearMatch::matched(0, 0.0, YearConfidence::Low);
    };
    let difference = (release_date.year() - parsed_year).abs();
    let penalty =
        || -opts::YEAR_PENALTY_PER_YEAR * f64::from(difference - opts::EXACT_MATCH_YEAR_TOLERANCE);
    if difference == 0 {
        AlbumYearMatch::matched(0, opts::EXACT_YEAR_BONUS, YearConfidence::High)
    } else if difference <= opts::EXACT_MATCH_YEAR_TOLERANCE {
        AlbumYearMatch::matched(difference, opts::CLOSE_YEAR_BONUS, YearConfidence::High)
    } else if difference <= opts::FUZZY_MATCH_MAX_YEAR_DIFF {
        AlbumYearMatch::matched(difference, penalty(), YearConfidence::Medium)
    } else if difference <= opts::HARD_REJECT_YEAR_DIFF {
        AlbumYearMatch::matched(difference, penalty(), YearConfidence::Low)
    } else {
        AlbumYearMatch {
            is_match: false,
            year_difference: Some(difference),
            score_adjustment: -opts::YEAR_PENALTY_PER_YEAR * f64::from(opts::HARD_REJECT_YEAR_DIFF),
            confidence: YearConfidence::High,
        }
    }
}

/// Upstream's `AlbumYearMatcher.Match(Album, int?)`: the album's own date,
/// then a monitored (or, with any release allowed, any) release's within
/// a year, and a year's penalty only for compilations and live albums up
/// to the hard limit.
#[must_use]
pub fn album_year_match(album: &MusicAlbumIdentity, parsed_year: Option<i32>) -> AlbumYearMatch {
    if parsed_year.is_none() {
        return AlbumYearMatch::NO_YEAR;
    }
    let primary = year_match(album.release_date, parsed_year);
    let close = |found: &AlbumYearMatch| {
        found.is_match
            && found
                .year_difference
                .is_some_and(|difference| difference <= opts::EXACT_MATCH_YEAR_TOLERANCE)
    };
    if close(&primary) {
        return primary;
    }
    for release in album
        .releases
        .iter()
        .filter(|release| release.monitored || album.any_release_ok)
    {
        let found = year_match(release.release_date, parsed_year);
        if close(&found) {
            return found;
        }
    }
    let lenient = album
        .secondary_types
        .iter()
        .any(|kind| kind == "Compilation" || kind == "Live");
    if lenient
        && primary
            .year_difference
            .is_some_and(|difference| difference <= opts::HARD_REJECT_YEAR_DIFF)
    {
        return AlbumYearMatch::matched(
            primary.year_difference.unwrap_or(0),
            -opts::YEAR_PENALTY_PER_YEAR,
            YearConfidence::Low,
        );
    }
    primary
}

/// Upstream's `ArtistService.FindByName`: the one artist whose clean name
/// is the title's.
///
/// # Errors
///
/// [`MultipleArtistsFound`] when several are.
pub fn find_artist_by_name<'a>(
    artists: &'a [MusicArtistIdentity],
    title: &str,
) -> Result<Option<&'a MusicArtistIdentity>, MultipleArtistsFound> {
    let clean = clean_artist_name(title).to_lowercase();
    let found: Vec<&MusicArtistIdentity> = artists
        .iter()
        .filter(|artist| artist.clean_name == clean)
        .collect();
    match found.as_slice() {
        [] => Ok(None),
        [artist] => Ok(Some(artist)),
        _ => Err(MultipleArtistsFound {
            artist_ids: found.iter().map(|artist| artist.id).collect(),
        }),
    }
}

type ArtistScore = fn(&MusicArtistIdentity, &str) -> f64;

/// Upstream's `ArtistScoringFunctions`, each with the text it scores
/// against.
fn artist_scoring(title: &str, clean_title: &str) -> Vec<(ArtistScore, String)> {
    let mut functions: Vec<(ArtistScore, String)> = vec![
        (|a, t| fuzzy_match(&a.clean_name, t), clean_title.to_owned()),
        (|a, t| fuzzy_match(&a.name, t), title.to_owned()),
        (
            |a, t| {
                a.clean_names
                    .iter()
                    .map(|name| fuzzy_match(name, t))
                    .fold(f64::NEG_INFINITY, f64::max)
            },
            clean_title.to_owned(),
        ),
    ];
    let starts_with_the = title
        .get(..4)
        .is_some_and(|start| start.eq_ignore_ascii_case("the "));
    let last = if starts_with_the {
        clean_artist_name(&title[4..])
    } else {
        format!("the{clean_title}")
    };
    functions.push((|a, t| fuzzy_match(&a.clean_name, t), last));
    functions
}

/// Upstream's `FindByNameInexact`: the first scoring function that leaves
/// exactly one artist close enough decides.
#[must_use]
pub fn find_artist_by_name_inexact<'a>(
    artists: &'a [MusicArtistIdentity],
    title: &str,
) -> Option<&'a MusicArtistIdentity> {
    artist_scoring(title, &clean_artist_name(title))
        .into_iter()
        .find_map(
            |(score, text)| match artists_close(artists, score, &text).as_slice() {
                [artist] => Some(*artist),
                _ => None,
            },
        )
}

/// Upstream's `ArtistService.GetCandidates`: every artist any scoring
/// function leaves, once each.
#[must_use]
pub fn artist_candidates<'a>(
    artists: &'a [MusicArtistIdentity],
    title: &str,
) -> Vec<&'a MusicArtistIdentity> {
    let mut output: Vec<&MusicArtistIdentity> = Vec::new();
    for (score, text) in artist_scoring(title, &clean_artist_name(title)) {
        for artist in artists_close(artists, score, &text) {
            if !output.iter().any(|known| known.id == artist.id) {
                output.push(artist);
            }
        }
    }
    output
}

/// Upstream's artist `FindByStringInexact`: the best scores within 0.2 of
/// each other, while above 0.8 (or just after one that is).
fn artists_close<'a>(
    artists: &'a [MusicArtistIdentity],
    score: ArtistScore,
    text: &str,
) -> Vec<&'a MusicArtistIdentity> {
    let scored = sorted_by_score(artists.iter().map(|artist| (score(artist, text), artist)));
    take_close(&scored, 0.2, 0.8)
}

/// Upstream's `AlbumRepository.FindByTitle`: the one album whose clean
/// title (or title) is the given one's.
#[must_use]
pub fn find_album_by_title<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
) -> Option<&'a MusicAlbumIdentity> {
    let mut clean = clean_artist_name(title);
    if clean.is_empty() {
        title.clone_into(&mut clean);
    }
    let mut found = albums
        .iter()
        .filter(|album| album.clean_title == clean || album.title == title);
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Upstream's `FindByTitleAndYear`: [`find_album_by_title`], unless its
/// year rules it out.
#[must_use]
pub fn find_album_by_title_and_year<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
    year: Option<i32>,
) -> Option<&'a MusicAlbumIdentity> {
    find_album_by_title(albums, title).filter(|album| album_year_match(album, year).is_match)
}

type AlbumScore = fn(&MusicAlbumIdentity, &str) -> f64;

/// Upstream's `AlbumScoringFunctions`.
fn album_scoring(title: &str, clean_title: &str) -> Vec<(AlbumScore, String)> {
    vec![
        (
            |a, t| fuzzy_match(&a.clean_title, t),
            clean_title.to_owned(),
        ),
        (|a, t| fuzzy_match(&a.title, t), title.to_owned()),
        (
            |a, t| fuzzy_match(&a.clean_title, t),
            clean_artist_name(&remove_brackets_and_contents(title)),
        ),
        (
            |a, t| fuzzy_match(&a.clean_title, t),
            clean_artist_name(&remove_after_dash(title)),
        ),
        (
            |a, t| fuzzy_match(&a.clean_title, t),
            clean_artist_name(&remove_after_dash(&remove_brackets_and_contents(title))),
        ),
        (
            |a, t| fuzzy_contains(t, &a.clean_title),
            clean_title.to_owned(),
        ),
        (|a, t| fuzzy_contains(t, &a.title), title.to_owned()),
    ]
}

/// Upstream's `FindByTitleInexact`.
#[must_use]
pub fn find_album_by_title_inexact<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
) -> Option<&'a MusicAlbumIdentity> {
    find_album_by_title_and_year_inexact(albums, title, None)
}

/// Upstream's `FindByTitleAndYearInexact`: the first scoring function
/// that leaves exactly one album decides, the year adding to the title's
/// score when given.
#[must_use]
pub fn find_album_by_title_and_year_inexact<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
    year: Option<i32>,
) -> Option<&'a MusicAlbumIdentity> {
    album_scoring(title, &clean_artist_name(title))
        .into_iter()
        .find_map(
            |(score, text)| match albums_close(albums, score, &text, year).as_slice() {
                [album] => Some(*album),
                _ => None,
            },
        )
}

/// Upstream's `AlbumService.GetCandidates`.
#[must_use]
pub fn album_candidates<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
    year: Option<i32>,
) -> Vec<&'a MusicAlbumIdentity> {
    let mut output: Vec<&MusicAlbumIdentity> = Vec::new();
    for (score, text) in album_scoring(title, &clean_artist_name(title)) {
        for album in albums_close(albums, score, &text, year) {
            if !output.iter().any(|known| known.id == album.id) {
                output.push(album);
            }
        }
    }
    output
}

/// Upstream's `FindByStringAndYearInexact` (its `FindByStringInexact`
/// without a year).
fn albums_close<'a>(
    albums: &'a [MusicAlbumIdentity],
    score: AlbumScore,
    text: &str,
    year: Option<i32>,
) -> Vec<&'a MusicAlbumIdentity> {
    if year.is_none() {
        let scored = sorted_by_score(albums.iter().map(|album| (score(album, text), album)));
        return take_close(&scored, opts::TITLE_FUZZ_GAP, opts::TITLE_FUZZ_THRESHOLD);
    }
    // (title score, year score, combined, album)
    let scored: Vec<(f64, f64, &MusicAlbumIdentity)> = albums
        .iter()
        .map(|album| {
            let title_score = score(album, text);
            let year_score = year_match(album.release_date, year).score_adjustment;
            (title_score, year_score, album)
        })
        .filter(|(title_score, _, _)| *title_score >= opts::TITLE_MIN_THRESHOLD_WITH_YEAR)
        .collect();
    let mut sorted = scored;
    sorted.sort_by(|a, b| dotnet_compare(b.0 + b.1, a.0 + a.1));
    let Some(&(top_title, top_year, top_album)) = sorted.first() else {
        return Vec::new();
    };
    if let Some(&(second_title, second_year, _)) = sorted.get(1) {
        if top_year > 0.0 && second_year <= 0.0 {
            return vec![top_album];
        }
        if top_year > second_year && top_title >= second_title * 0.9 {
            return vec![top_album];
        }
    } else if top_title >= opts::TITLE_FUZZ_THRESHOLD {
        return vec![top_album];
    }
    // Upstream compares with the unfiltered list's previous entry.
    sorted
        .iter()
        .filter(|(title_score, _, _)| *title_score >= opts::TITLE_FUZZ_THRESHOLD)
        .enumerate()
        .take_while(|(i, (title_score, year_score, _))| {
            *i == 0 || {
                let previous = sorted[i - 1];
                (previous.0 + previous.1) - (title_score + year_score) < opts::TITLE_FUZZ_GAP
            }
        })
        .map(|(_, (_, _, album))| *album)
        .collect()
}

/// Scores, highest first, ties in their order (LINQ's stable
/// `OrderByDescending`).
fn sorted_by_score<T>(scored: impl Iterator<Item = (f64, T)>) -> Vec<(f64, T)> {
    let mut scored: Vec<(f64, T)> = scored.collect();
    scored.sort_by(|a, b| dotnet_compare(b.0, a.0));
    scored
}

/// Upstream's two `TakeWhile`s: each within `gap` of the one before, and
/// above `threshold` or just after one that is.
fn take_close<T: Copy>(sorted: &[(f64, T)], gap: f64, threshold: f64) -> Vec<T> {
    sorted
        .iter()
        .enumerate()
        .take_while(|(i, (score, _))| *i == 0 || sorted[i - 1].0 - score < gap)
        .take_while(|(i, (score, _))| *score > threshold || (*i > 0 && sorted[i - 1].0 > threshold))
        .map(|(_, (_, item))| *item)
        .collect()
}

/// .NET's `double.CompareTo`: NaN below every number.
fn dotnet_compare(a: f64, b: f64) -> Ordering {
    match (a.is_nan(), b.is_nan()) {
        (true, true) => Ordering::Equal,
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        (false, false) => a.partial_cmp(&b).unwrap_or(Ordering::Equal),
    }
}

/// Upstream's `ParsingService.GetArtist(string)`: by the parsed artist
/// name when the title reads as a release, else by the title; exact, then
/// inexact.
///
/// # Errors
///
/// [`MultipleArtistsFound`] when several artists have the name.
pub fn get_artist<'a>(
    artists: &'a [MusicArtistIdentity],
    title: &str,
) -> Result<Option<&'a MusicArtistIdentity>, MultipleArtistsFound> {
    let parsed = parse_album_title(title).filter(|parsed| !parsed.artist_name.trim().is_empty());
    let title = parsed
        .as_ref()
        .map_or(title, |parsed| parsed.artist_name.as_str());
    Ok(
        find_artist_by_name(artists, title)?
            .or_else(|| find_artist_by_name_inexact(artists, title)),
    )
}

/// Upstream's `ParsingService.Map`: the searched artist when the names
/// clean alike, else by name; one of the searched artist's aliases (for
/// the alias searches; D191) only when no library artist has the name
/// exactly, as another artist may be named what the searched one is also
/// called (D192); then inexactly. Then [`get_albums`] from the artist's
/// albums, which `albums_of` loads.
///
/// # Errors
///
/// [`MultipleArtistsFound`] when several artists have the name.
pub fn map_release(
    parsed: &ParsedAlbumInfo,
    artists: &[MusicArtistIdentity],
    criteria: Option<MusicSearchCriteria<'_>>,
    albums_of: impl FnOnce(&MusicArtistIdentity) -> Vec<MusicAlbumIdentity>,
) -> Result<MusicMapping, MultipleArtistsFound> {
    let parsed_clean = clean_artist_name(&parsed.artist_name);
    let searched = criteria.map(|criteria| criteria.artist);
    let artist = match searched {
        Some(artist) if artist.clean_name == parsed_clean => Some(artist),
        _ => match find_artist_by_name(artists, &parsed.artist_name)? {
            Some(named) => Some(named),
            None => searched
                .filter(|artist| artist.clean_names.contains(&parsed_clean))
                .or_else(|| find_artist_by_name_inexact(artists, &parsed.artist_name)),
        },
    };
    let Some(artist) = artist else {
        return Ok(MusicMapping {
            artist: None,
            albums: Vec::new(),
        });
    };
    let artist_albums = albums_of(artist);
    let albums = get_albums(parsed, artist, &artist_albums, criteria)
        .into_iter()
        .cloned()
        .collect();
    Ok(MusicMapping {
        artist: Some(artist.clone()),
        albums,
    })
}

/// Upstream's `ParsingService.GetAlbums`: a discography's albums by its
/// years (monitored albums of a monitored artist; every album without
/// years), else the searched album named exactly (its year deciding
/// between namesakes), then by title and year, then inexactly.
#[must_use]
pub fn get_albums<'a>(
    parsed: &ParsedAlbumInfo,
    artist: &MusicArtistIdentity,
    artist_albums: &'a [MusicAlbumIdentity],
    criteria: Option<MusicSearchCriteria<'a>>,
) -> Vec<&'a MusicAlbumIdentity> {
    if parsed.discography {
        let between = |start: Option<NaiveDate>, end: Option<NaiveDate>| {
            artist_albums
                .iter()
                .filter(|album| {
                    album.release_date.is_some_and(|date| {
                        start.is_none_or(|start| date >= start)
                            && end.is_some_and(|end| date <= end)
                    }) && album.monitored
                        && artist.monitored
                })
                .collect()
        };
        let year_end = NaiveDate::from_ymd_opt(parsed.discography_end, 12, 31);
        if parsed.discography_start > 0 {
            return between(
                NaiveDate::from_ymd_opt(parsed.discography_start, 1, 1),
                year_end,
            );
        }
        if parsed.discography_end > 0 {
            return between(NaiveDate::from_ymd_opt(1800, 1, 1), year_end);
        }
        return artist_albums.iter().collect();
    }
    let year = parsed.release_year;
    let album = criteria
        .and_then(|criteria| find_in_search_criteria(criteria.albums, &parsed.album_title, year))
        .or_else(|| find_album_by_title_and_year(artist_albums, &parsed.album_title, year))
        .or_else(|| find_album_by_title_and_year_inexact(artist_albums, &parsed.album_title, year));
    album.into_iter().collect()
}

/// Upstream's `FindAlbumInSearchCriteria`: the searched album with this
/// exact title, its year checked; between namesakes, the best year match,
/// and none without a year.
fn find_in_search_criteria<'a>(
    albums: &'a [MusicAlbumIdentity],
    title: &str,
    year: Option<i32>,
) -> Option<&'a MusicAlbumIdentity> {
    let matching: Vec<&MusicAlbumIdentity> =
        albums.iter().filter(|album| album.title == title).collect();
    match matching.as_slice() {
        [] => None,
        [album] => (year.is_none() || album_year_match(album, year).is_match).then_some(*album),
        _ => {
            year?;
            let mut matched: Vec<(f64, &MusicAlbumIdentity)> = matching
                .iter()
                .map(|album| (album_year_match(album, year), *album))
                .filter(|(found, _)| found.is_match)
                .map(|(found, album)| (found.score_adjustment, album))
                .collect();
            matched.sort_by(|a, b| dotnet_compare(b.0, a.0));
            matched.first().map(|(_, album)| *album)
        }
    }
}
