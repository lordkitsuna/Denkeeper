//! Movie matching (D128): Radarr's `MapFixture`, `FindByTitleFixture` and
//! `GetMovieFixture`, on small fictional libraries. Upstream's fixtures mock
//! the movie service and check which of its methods are called; here the
//! same situations are checked by their outcome.
#![allow(clippy::unwrap_used)]

use denkeeper_matching::find_movie::{
    MovieIdentity, MovieMatch, MovieMatchType, find_by_title, find_movie, get_movie,
    title_candidates,
};
use denkeeper_parser::movie_title_parser::{clean_movie_title, parse_movie_title};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;

fn movie(id: i32, title: &str, year: i32) -> MovieIdentity {
    MovieIdentity {
        id,
        tmdb_id: 1000 + id,
        imdb_id: None,
        year,
        secondary_year: None,
        clean_title: clean_movie_title(title),
        clean_original_title: None,
        alternative_titles: Vec::new(),
        translations: Vec::new(),
    }
}

/// MapFixture's movie.
fn goethe() -> MovieIdentity {
    MovieIdentity {
        alternative_titles: vec![clean_movie_title("Fack Ju Göthe 2: Same same")],
        translations: vec!["translatedtitle".to_owned()],
        ..movie(1, "Fack Ju Göthe 2", 2015)
    }
}

/// A parsed release with these titles and year (upstream builds
/// `ParsedMovieInfo` by hand).
fn release(titles: &[&str], year: i32) -> ParsedMovieInfo {
    let mut parsed = parse_movie_title("Placeholder.2015.1080p.BluRay.x264-GRP", false).unwrap();
    parsed.movie_titles = titles.iter().map(|title| (*title).to_owned()).collect();
    parsed.year = year;
    parsed
}

fn found(movie_id: i32, by: MovieMatchType) -> MovieMatch {
    MovieMatch::Found { movie_id, by }
}

#[test]
fn should_lookup_movie_by_name() {
    let library = [movie(2, "Other Title", 2015), goethe()];
    assert_eq!(
        find_movie(&library, &release(&["Fack Ju Göthe 2"], 2015), "", 0, None),
        found(1, MovieMatchType::Title)
    );
}

#[test]
fn should_use_search_criteria_movie_title() {
    let target = goethe();
    assert_eq!(
        find_movie(
            &[],
            &release(&["Fack Ju Göthe 2"], 2015),
            "",
            0,
            Some(&target)
        ),
        found(1, MovieMatchType::Title),
        "the searched movie, not the library"
    );
    assert_eq!(
        find_movie(&[], &release(&["Other Title"], 2015), "", 0, Some(&target)),
        MovieMatch::NotFound
    );
}

#[test]
fn search_criteria_match_alternative_translated_roman_and_umlaut_titles() {
    let target = goethe();
    for title in [
        "Fack Ju Göthe 2: Same same",
        "Translated Title",
        "Fack Ju Göthe II",
        "Fack Ju Goethe 2",
        "Fack Ju Goethe 2: Same same",
    ] {
        assert_eq!(
            find_movie(&[], &release(&[title], 2015), "", 0, Some(&target)),
            found(1, MovieMatchType::Title),
            "{title}"
        );
    }
}

#[test]
fn search_criteria_match_imdb_id_without_prefix() {
    let target = MovieIdentity {
        imdb_id: Some("tt6478412".to_owned()),
        ..goethe()
    };
    let wrong_year = release(&["Fack Ju Göthe 2"], 1900);
    assert_eq!(
        find_movie(
            std::slice::from_ref(&target),
            &wrong_year,
            "6478412",
            0,
            Some(&target)
        ),
        found(1, MovieMatchType::Id),
        "the library's IMDb match fails on the year; the search's id check doesn't"
    );
    let without = MovieIdentity {
        imdb_id: None,
        ..goethe()
    };
    assert_eq!(
        find_movie(&[], &wrong_year, "0", 0, Some(&without)),
        MovieMatch::NotFound
    );
}

#[test]
fn indexer_ids_match_when_the_year_fits() {
    let library = [MovieIdentity {
        imdb_id: Some("tt0100001".to_owned()),
        secondary_year: Some(2016),
        ..goethe()
    }];
    let other = release(&["Something Else"], 2016);
    assert_eq!(
        find_movie(&library, &other, "tt0100001", 0, None),
        found(1, MovieMatchType::Id),
        "the secondary year fits"
    );
    assert_eq!(
        find_movie(&library, &other, "", 1001, None),
        found(1, MovieMatchType::Id)
    );
    assert_eq!(
        find_movie(
            &library,
            &release(&["Something Else"], 1999),
            "",
            1001,
            None
        ),
        MovieMatch::NotFound,
        "a wrong year, and no title to fall back on"
    );
    assert_eq!(
        find_movie(&library, &release(&["Something Else"], 0), "", 1001, None),
        found(1, MovieMatchType::Id),
        "no year fits any"
    );
}

/// FindByTitleFixture's candidates.
fn batmen() -> Vec<MovieIdentity> {
    vec![
        movie(1, "Batman", 2000),
        movie(2, "Batman", 1999),
        MovieIdentity {
            alternative_titles: vec!["batman".to_owned()],
            ..movie(3, "Dark Knight", 2008)
        },
    ]
}

#[test]
fn should_find_by_title_year() {
    let movies = batmen();
    let candidates: Vec<&MovieIdentity> = movies.iter().collect();
    let titles = ["batman".to_owned()];
    assert_eq!(
        find_by_title(&titles, Some(2000), &[], &candidates),
        found(1, MovieMatchType::Title)
    );
}

#[test]
fn should_find_candidates_by_alt_titles() {
    let movies = batmen();
    let candidates: Vec<&MovieIdentity> = movies.iter().collect();
    let titles = ["batman".to_owned()];
    assert_eq!(
        find_by_title(&titles, Some(2008), &[], &candidates),
        found(3, MovieMatchType::Title)
    );
    assert_eq!(
        find_by_title(&titles, None, &[], &candidates),
        MovieMatch::Ambiguous {
            movie_ids: vec![1, 2]
        },
        "upstream throws MultipleMoviesFoundException"
    );
}

/// GetMovieFixture: a title that doesn't parse is looked up as it is; one
/// that does by its parsed titles and year.
#[test]
fn get_movie_parses_when_it_can() {
    let library = [movie(1, "30 Movie", 2015)];
    assert_eq!(
        get_movie(&library, "30 Movie"),
        found(1, MovieMatchType::Title)
    );
    assert_eq!(
        get_movie(&library, "30.Movie.2015.720p.hdtv"),
        found(1, MovieMatchType::Title)
    );
    assert_eq!(
        get_movie(&library, "30.Movie.2014.720p.hdtv"),
        MovieMatch::NotFound,
        "a parsed year must fit"
    );
}

#[test]
fn library_titles_with_numerals_match_numbered_releases() {
    let library = [movie(1, "Rocky II", 1979)];
    assert_eq!(
        find_movie(&library, &release(&["Rocky 2"], 1979), "", 0, None),
        found(1, MovieMatchType::Title),
        "by the release's roman form"
    );
    let library = [movie(1, "Rocky 2", 1979)];
    assert_eq!(
        find_movie(&library, &release(&["Rocky II"], 1979), "", 0, None),
        MovieMatch::NotFound,
        "upstream's arabic form never changes a lower-case title"
    );
}

#[test]
fn numbers_become_numerals_one_after_another() {
    let (_, other) = title_candidates(&[], &["Movie 12".to_owned()]);
    assert_eq!(other, ["movie12", "movieiii"], "1 then 2, as upstream");
}

#[test]
fn translations_are_the_last_title_step() {
    let library = [
        MovieIdentity {
            translations: vec!["derletztecoup".to_owned()],
            ..movie(1, "Possible Heist", 2021)
        },
        movie(2, "Der letzte Coup", 2021),
    ];
    assert_eq!(
        find_movie(&library, &release(&["Der letzte Coup"], 2021), "", 0, None),
        found(2, MovieMatchType::Title)
    );
    assert_eq!(
        find_movie(
            &library[..1],
            &release(&["Der letzte Coup"], 2021),
            "",
            0,
            None
        ),
        found(1, MovieMatchType::Title)
    );
}
