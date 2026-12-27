//! Lidarr's matching fixtures (D177), ported by hand: Common's
//! `LevenshteinDistanceFixture` and `FuzzyContainsFixture`, the music
//! services' `FindByNameInexactFixture`, `AlbumServiceFixture`,
//! `AlbumServiceYearMatchingFixture` and `AlbumYearMatcherFixture`, and the
//! parsing service's `GetArtistFixture`, `GetAlbumsFixture` and
//! `GetAlbumsWithYearFixture`. Upstream mocks the services the parsing
//! service calls; here the cases run against small libraries holding what
//! the mocks returned. Test cases from Lidarr (GPLv3, Copyright Team
//! Lidarr).
#![allow(clippy::unwrap_used, clippy::float_cmp)]

use chrono::NaiveDate;
use denkeeper_matching::find_music::{
    MusicAlbumIdentity, MusicArtistIdentity, MusicSearchCriteria, YearConfidence, album_candidates,
    album_year_match, find_album_by_title_and_year, find_album_by_title_and_year_inexact,
    find_album_by_title_inexact, find_artist_by_name_inexact, get_albums, get_artist, map_release,
    year_match, year_options,
};
use denkeeper_matching::fuzzy::{
    fuzzy_contains, fuzzy_find, fuzzy_match, levenshtein_distance, levenshtein_distance_clean,
};
use denkeeper_parser::music_title::clean_artist_name;
use denkeeper_parser::music_title_parser::{ParsedAlbumInfo, parse_album_title};

fn date(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    NaiveDate::from_ymd_opt(year, month, day)
}

fn artist(id: i32, name: &str) -> MusicArtistIdentity {
    MusicArtistIdentity::new(
        id,
        name.to_owned(),
        clean_artist_name(name),
        Vec::new(),
        true,
    )
}

fn album(
    id: i32,
    title: &str,
    clean_title: &str,
    release_date: Option<NaiveDate>,
) -> MusicAlbumIdentity {
    MusicAlbumIdentity {
        id,
        title: title.to_owned(),
        clean_title: clean_title.to_owned(),
        release_date,
        monitored: true,
        any_release_ok: true,
        secondary_types: Vec::new(),
        releases: Vec::new(),
    }
}

fn parsed(album_title: &str, release_year: Option<i32>) -> ParsedAlbumInfo {
    let mut parsed = parse_album_title("Artist - Album (2020) FLAC").unwrap();
    album_title.clone_into(&mut parsed.album_title);
    parsed.release_year = release_year;
    parsed
}

#[test]
fn levenshtein_distance_fixture() {
    for (text, other, expected) in [
        ("", "", 0),
        ("abc", "abc", 0),
        ("abc", "abcd", 1),
        ("abcd", "abc", 1),
        ("abc", "abd", 1),
        ("abc", "adc", 1),
        ("abcdefgh", "abcghdef", 4),
        ("a.b.c.", "abc", 3),
        ("Agents Of SHIELD", "Marvel's Agents Of S.H.I.E.L.D.", 15),
        ("Agents of cracked", "Agents of shield", 6),
        ("ABCxxx", "ABC1xx", 1),
        ("ABC1xx", "ABCxxx", 1),
    ] {
        assert_eq!(
            levenshtein_distance(text, other),
            expected,
            "{text} / {other}"
        );
    }
    for (text, other, expected) in [
        ("", "", 0),
        ("abc", "abc", 0),
        ("abc", "abcd", 1),
        ("abcd", "abc", 3),
        ("abc", "abd", 3),
        ("abc", "adc", 3),
        ("abcdefgh", "abcghdef", 8),
        ("a.b.c.", "abc", 0),
        ("Agents of shield", "Marvel's Agents Of S.H.I.E.L.D.", 9),
        ("Agents of shield", "Agents of cracked", 14),
        ("Agents of shield", "the shield", 24),
        ("ABCxxx", "ABC1xx", 3),
        ("ABC1xx", "ABCxxx", 3),
    ] {
        assert_eq!(
            levenshtein_distance_clean(&text.to_lowercase(), &other.to_lowercase()),
            expected,
            "{text} / {other}"
        );
    }
    for (a, b) in [
        ("hello", "hello"),
        ("hello", "bye"),
        ("a longer string", "a different long string"),
    ] {
        assert_eq!(fuzzy_match(a, b), fuzzy_match(b, a), "{a} / {b}");
    }
    for (a, b) in [("", ""), ("a", ""), ("", "a")] {
        assert_eq!(fuzzy_match(a, b), 0.0);
    }
}

#[test]
fn fuzzy_contains_fixture() {
    for (text, pattern, threshold, expected) in [
        ("abcdef", "abcdef", 0.5, 0),
        ("", "abcdef", 0.5, -1),
        ("abcdef", "", 0.5, -1),
        ("", "", 0.5, -1),
        ("abcdef", "de", 0.5, 3),
        ("abcdef", "defy", 0.5, 3),
        ("abcdef", "abcdefy", 0.5, 0),
        (
            "I am the very model of a modern major general.",
            " that berry ",
            0.3,
            4,
        ),
        ("abcdefghijk", "fgh", 0.5, 5),
        ("abcdefghijk", "fgh", 0.5, 5),
        ("abcdefghijk", "efxhi", 0.5, 4),
        ("abcdefghijk", "cdefxyhijk", 0.5, 2),
        ("abcdefghijk", "bxy", 0.5, -1),
        ("123456789xx0", "3456789x0", 0.5, 2),
        ("abcdef", "xxabc", 0.5, 0),
        ("abcdef", "defyy", 0.5, 3),
        ("abcdef", "xabcdefy", 0.5, 0),
        ("abcdefghijk", "efxyhi", 0.6, 4),
        ("abcdefghijk", "efxyhi", 0.7, -1),
        ("abcdefghijk", "bcdef", 0.0, 1),
        ("abcdexyzabcde", "abccde", 0.5, 0),
        ("abcdefghijklmnopqrstuvwxyz", "abcdxxefg", 0.5, 0),
        ("abcdefghijklmnopqrstuvwxyz", "abcdefg", 0.5, 0),
        (
            "The quick brown fox jumps over the lazy dog",
            "The quick brown fox jumps over the lazy d",
            0.5,
            0,
        ),
        (
            "The quick brown fox jumps over the lazy dog",
            "The quick brown fox jumps over the lazy g",
            0.5,
            0,
        ),
        (
            "The quick brown fox jumps over the lazy dog",
            "quikc brown fox jumps over the lazy dog",
            0.5,
            4,
        ),
        (
            "The quick brown fox jumps over the lazy dog",
            "qui jumps over the lazy dog",
            0.5,
            16,
        ),
        (
            "The quick brown fox jumps over the lazy dog",
            "quikc brown fox jumps over the lazy dog",
            0.5,
            4,
        ),
        (
            "u6IEytQiYpzAccsbjQ5ISuE4smDQ1ZiU42cFBrTeKB2XrVLEqAvgIiKlDP75iApy07jzmK",
            "xEytQiYpzAccsbjQ5ISuE4smDQ1ZiU42cFBrTeKB2XrVLEqAvgIiKlDP75iApy07jzmK",
            0.5,
            2,
        ),
        (
            "plusifeelneedforredundantinformationintitlefield",
            "anthology",
            0.5,
            -1,
        ),
    ] {
        assert_eq!(
            fuzzy_find(text, pattern, threshold),
            expected,
            "{text} / {pattern}"
        );
    }
    for (text, pattern, expected) in [
        ("abcdef", "abcdef", 1.0),
        ("", "abcdef", 0.0),
        ("abcdef", "", 0.0),
        ("", "", 0.0),
        ("abcdef", "de", 1.0),
        ("abcdef", "defy", 0.75),
        ("abcdef", "abcdefghk", 6.0 / 9.0),
        ("abcdef", "zabcdefz", 6.0 / 8.0),
        (
            "plusifeelneedforredundantinformationintitlefield",
            "anthology",
            4.0 / 9.0,
        ),
        (
            "+ (Plus) - I feel the need for redundant information in the title field",
            "+",
            1.0,
        ),
    ] {
        let score = fuzzy_contains(text, pattern);
        assert!(
            (score - expected).abs() < 1e-9,
            "{text} / {pattern}: {score}"
        );
    }
}

fn black_artists() -> Vec<MusicArtistIdentity> {
    vec![
        artist(1, "The Black Eyed Peas"),
        artist(2, "The Black Keys"),
    ]
}

#[test]
fn find_by_name_inexact_fixture() {
    let artists = black_artists();
    for (name, expected) in [
        ("The Black Eyde Peas", "The Black Eyed Peas"),
        ("Black Eyed Peas", "The Black Eyed Peas"),
        ("The Black eys", "The Black Keys"),
        ("Black Keys", "The Black Keys"),
    ] {
        let found = find_artist_by_name_inexact(&artists, name);
        assert_eq!(found.map(|a| a.name.as_str()), Some(expected), "{name}");
    }
    // should_find_artist_when_the_is_omitted_from_start
    let artists = vec![artist(1, "Black Keys"), artist(2, "The Black Eyed Peas")];
    assert!(
        find_artist_by_name_inexact(&artists, "The Black Keys").is_some(),
        "the inexact search finds an artist when the release adds The"
    );
    // should_not_find_artist_in_db_by_ambiguous_name
    assert_eq!(
        find_artist_by_name_inexact(&black_artists(), "The Black Peas"),
        None
    );
}

#[test]
fn album_service_fixture() {
    let mut albums = vec![
        album(1, "ANThology", "anthology", None),
        album(2, "+", "", None),
    ];
    for (title, expected) in [
        ("ANTholog", "ANThology"),
        ("antholoyg", "ANThology"),
        ("ANThology CD", "ANThology"),
        (
            "ANThology CD xxxx (Remastered) - [Oh please why do they do this?]",
            "ANThology",
        ),
        (
            "+ (Plus) - I feel the need for redundant information in the title field",
            "+",
        ),
    ] {
        let found = find_album_by_title_inexact(&albums, title);
        assert_eq!(found.map(|a| a.title.as_str()), Some(expected), "{title}");
    }
    albums.push(album(3, "ANThology2", "anthology2", None));
    for title in ["ANTholog", "antholoyg", "ANThology CD", "÷", "÷ (Divide)"] {
        assert_eq!(find_album_by_title_inexact(&albums, title), None, "{title}");
    }
}

fn year_albums() -> Vec<MusicAlbumIdentity> {
    vec![
        album(1, "Greatest Hits", "greatesthits", date(2010, 6, 15)),
        album(2, "Greatest Hits", "greatesthits", date(2020, 3, 20)),
        album(
            3,
            "Greatest Hits Vol. 2",
            "greatesthitsvol2",
            date(2015, 8, 10),
        ),
        album(
            4,
            "Peppermint Winter",
            "peppermintwinter",
            date(2012, 12, 1),
        ),
        album(
            5,
            "Peppermint Winter (Remastered)",
            "peppermintwinterremastered",
            date(2022, 12, 1),
        ),
        album(6, "Album Without Date", "albumwithoutdate", None),
    ]
}

#[test]
fn album_service_year_matching_fixture() {
    let albums = year_albums();
    let exact = |title: &str, year: Option<i32>| {
        find_album_by_title_and_year(&albums, title, year).map(|a| a.id)
    };
    let inexact = |title: &str, year: Option<i32>| {
        find_album_by_title_and_year_inexact(&albums, title, year).map(|a| a.id)
    };
    assert_eq!(exact("Peppermint Winter", Some(2012)), Some(4));
    assert_eq!(exact("Peppermint Winter", Some(2013)), Some(4));
    assert_eq!(exact("Peppermint Winter", Some(2020)), None);
    assert_eq!(exact("Peppermint Winter", None), Some(4));
    assert_eq!(exact("Nonexistent Album", Some(2012)), None);
    assert_eq!(inexact("Peppermint Wintr", Some(2012)), Some(4));
    assert_eq!(inexact("Greatest Hits", Some(2010)), Some(1));
    assert_eq!(inexact("Greatest Hits", Some(2020)), Some(2));
    assert_eq!(inexact("Peppermint Winter", Some(2012)), Some(4));
    assert_eq!(inexact("Peppermint Winter", Some(2022)), Some(5));
    assert!(
        inexact("Peppermint Wintr", None).is_some(),
        "without a year the misspelt album is still found"
    );
    assert_eq!(
        inexact("Completely Unknown Album Title XYZ", Some(2012)),
        None
    );
    assert_eq!(inexact("Album Without Date", Some(2015)), Some(6));
    let candidates = album_candidates(&albums, "Greatest Hits", Some(2010));
    assert_eq!(candidates[0].release_date, date(2010, 6, 15));
    assert!(
        !album_candidates(&albums, "Greatest Hits", None).is_empty(),
        "without a year every Greatest Hits is a candidate"
    );
    assert_eq!(inexact("Greatest Hits", Some(2011)), Some(1));
    assert_eq!(inexact("Greatest Hits Vol. 2", Some(2015)), Some(3));
}

#[test]
fn album_year_matcher_fixture() {
    use year_options::{CLOSE_YEAR_BONUS, EXACT_YEAR_BONUS};
    let result = year_match(date(2020, 1, 1), None);
    assert!(
        result.is_match && result.year_difference.is_none(),
        "an album without a release date matches with no difference: {result:?}"
    );
    assert_eq!(result.score_adjustment, 0.0);
    let result = year_match(None, Some(2020));
    assert!(
        result.is_match,
        "a parsed year with no release date still matches: {result:?}"
    );
    assert_eq!(
        (result.year_difference, result.confidence),
        (Some(0), YearConfidence::Low)
    );
    let result = year_match(date(2020, 6, 15), Some(2020));
    assert!(result.is_match, "the same year matches: {result:?}");
    assert_eq!(
        (
            result.year_difference,
            result.score_adjustment,
            result.confidence
        ),
        (Some(0), EXACT_YEAR_BONUS, YearConfidence::High)
    );
    let result = year_match(date(2020, 6, 15), Some(2021));
    assert_eq!(
        (
            result.year_difference,
            result.score_adjustment,
            result.confidence
        ),
        (Some(1), CLOSE_YEAR_BONUS, YearConfidence::High)
    );
    let result = year_match(date(2020, 6, 15), Some(2022));
    assert!(
        result.is_match && result.year_difference == Some(2) && result.score_adjustment < 0.0,
        "two years off matches with a penalty: {result:?}"
    );
    assert!(
        year_match(date(2020, 6, 15), Some(2023)).score_adjustment
            > year_match(date(2020, 6, 15), Some(2024)).score_adjustment,
        "the penalty grows with the year difference"
    );
    let result = year_match(date(2020, 6, 15), Some(2010));
    assert!(!result.is_match, "ten years off does not match: {result:?}");
    assert_eq!(result.year_difference, Some(10));
    let result = year_match(date(2020, 6, 15), Some(2014));
    assert_eq!((result.is_match, result.year_difference), (false, Some(6)));
    let result = year_match(date(2020, 6, 15), Some(2015));
    assert_eq!(
        (result.is_match, result.year_difference, result.confidence),
        (true, Some(5), YearConfidence::Low)
    );
    for (album_year, parsed_year, expected) in [
        (2020, 2020, true),
        (2020, 2019, true),
        (2020, 2021, true),
        (2020, 2018, true),
        (2020, 2023, true),
        (2020, 2025, true),
        (2020, 2026, false),
        (2020, 2014, false),
        (2020, 2010, false),
    ] {
        assert_eq!(
            year_match(date(album_year, 1, 1), Some(parsed_year)).is_match,
            expected,
            "{album_year} / {parsed_year}"
        );
    }
    assert_eq!(
        year_match(date(2020, 1, 1), Some(2020)).score_adjustment,
        EXACT_YEAR_BONUS
    );
    assert_eq!(year_match(date(2020, 1, 1), None).score_adjustment, 0.0);
    assert_eq!(year_match(None, Some(2020)).score_adjustment, 0.0);
    let test = album(1, "Test", "test", date(2020, 1, 1));
    assert!(
        album_year_match(&test, None).is_match,
        "an album with a date matches a release without a year"
    );
    assert_eq!(
        album_year_match(&test, Some(2020)).score_adjustment,
        EXACT_YEAR_BONUS
    );
    for (title, kind) in [
        ("Greatest Hits", "Compilation"),
        ("Live at Wembley", "Live"),
    ] {
        let mut lenient = album(1, title, &clean_artist_name(title), date(2020, 1, 1));
        lenient.secondary_types = vec![kind.to_owned()];
        assert!(album_year_match(&lenient, Some(2015)).is_match, "{kind}");
    }
}

#[test]
fn get_artist_fixture() {
    // should_use_passed_in_title_when_it_cannot_be_parsed
    let artists = vec![artist(1, "30 Rock")];
    assert_eq!(
        get_artist(&artists, "30 Rock").unwrap().map(|a| a.id),
        Some(1)
    );
    // should_use_parsed_artist_title
    let title = "30 Rock - Get Some [FLAC]";
    assert_eq!(parse_album_title(title).unwrap().artist_name, "30 Rock");
    assert_eq!(get_artist(&artists, title).unwrap().map(|a| a.id), Some(1));
}

#[test]
fn get_albums_fixture() {
    let searched = artist(1, "Artist");
    // should_not_fail_if_search_criteria_contains_multiple_albums_with_the_same_name
    let albums = vec![
        album(1, "IdenticalTitle", "identicaltitle", None),
        album(2, "IdenticalTitle", "identicaltitle", None),
    ];
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &albums,
    };
    // Upstream's mocked album service finds nothing; the same two albums
    // as the artist's stay ambiguous here.
    assert!(
        get_albums(
            &parsed("IdenticalTitle", None),
            &searched,
            &albums,
            Some(criteria)
        )
        .is_empty(),
        "two albums of the same title stay ambiguous, so none is picked"
    );
    // should_return_empty_when_album_title_is_null (no title reads as an
    // empty one, which no album has)
    assert!(
        get_albums(&parsed("", None), &searched, &[], None).is_empty(),
        "an empty title matches no album"
    );
    // should_use_year_for_disambiguation
    let albums = vec![album(1, "TestAlbum", "testalbum", None)];
    let found = get_albums(&parsed("TestAlbum", Some(2020)), &searched, &albums, None);
    assert_eq!(found.iter().map(|a| a.id).collect::<Vec<_>>(), [1]);
}

#[test]
fn get_albums_with_year_fixture() {
    let searched = artist(1, "Artist");
    let both = vec![
        album(1, "Greatest Hits", "greatesthits", date(2010, 6, 15)),
        album(2, "Greatest Hits", "greatesthits", date(2020, 3, 20)),
    ];
    let ids = |found: Vec<&MusicAlbumIdentity>| found.iter().map(|a| a.id).collect::<Vec<_>>();
    // should_use_year_from_parsed_album_info_for_matching and
    // should_match_2020_album_when_year_is_2020: both namesakes are the
    // artist's, so the exact title is ambiguous and the year decides.
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", Some(2010)),
            &searched,
            &both,
            None
        )),
        [1]
    );
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", Some(2020)),
            &searched,
            &both,
            None
        )),
        [2]
    );
    // should_work_without_year_in_parsed_info
    let one = vec![both[0].clone()];
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", None),
            &searched,
            &one,
            None
        )),
        [1]
    );
    // should_verify_year_when_using_search_criteria_with_matching_title
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &both,
    };
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", Some(2020)),
            &searched,
            &both,
            Some(criteria)
        )),
        [2]
    );
    // should_reject_search_criteria_match_when_year_differs_significantly:
    // the searched 2010 album is ruled out; the artist's 2020 one is found.
    let only_2010 = vec![both[0].clone()];
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &only_2010,
    };
    let artists_2020 = vec![both[1].clone()];
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", Some(2020)),
            &searched,
            &artists_2020,
            Some(criteria)
        )),
        [2]
    );
    // should_accept_search_criteria_match_when_year_is_close
    let album_2011 = vec![album(3, "Greatest Hits", "greatesthits", date(2011, 1, 1))];
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &album_2011,
    };
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", Some(2010)),
            &searched,
            &[],
            Some(criteria)
        )),
        [3]
    );
    // should_handle_null_release_year_with_search_criteria: namesakes
    // without a year are left to the artist's albums.
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &both,
    };
    assert_eq!(
        ids(get_albums(
            &parsed("Greatest Hits", None),
            &searched,
            &one,
            Some(criteria)
        )),
        [1]
    );
}

/// A release found by an alias search (D191) maps to the searched artist
/// when its name is one of the artist's aliases.
#[test]
fn an_alias_maps_to_the_searched_artist() {
    let searched = MusicArtistIdentity::new(
        1,
        "Possible Band".to_owned(),
        clean_artist_name("Possible Band"),
        vec!["Posible Banda".to_owned()],
        true,
    );
    let albums = vec![album(1, "First Light", "firstlight", None)];
    let criteria = MusicSearchCriteria {
        artist: &searched,
        albums: &albums,
    };
    let parsed = parse_album_title("Posible Banda - First Light (2020) FLAC").unwrap();
    let mapped = map_release(&parsed, &[], Some(criteria), |_| albums.clone()).unwrap();
    assert_eq!(mapped.artist.map(|artist| artist.id), Some(1));
    assert_eq!(mapped.albums.iter().map(|a| a.id).collect::<Vec<_>>(), [1]);
    let other = parse_album_title("Someone Else - First Light (2020) FLAC").unwrap();
    let mapped = map_release(&other, &[], Some(criteria), |_| albums.clone()).unwrap();
    assert!(
        mapped.artist.is_none(),
        "an unknown artist does not map to the searched one"
    );
    // Another library artist named what the searched one is also called
    // keeps its releases (D192): the alias is only the fallback.
    let namesake = MusicArtistIdentity::new(
        2,
        "Posible Banda".to_owned(),
        clean_artist_name("Posible Banda"),
        Vec::new(),
        true,
    );
    let library = [searched.clone(), namesake];
    let mapped = map_release(&parsed, &library, Some(criteria), |_| Vec::new()).unwrap();
    assert_eq!(mapped.artist.map(|artist| artist.id), Some(2));
    // The searched artist's own name still wins first.
    let own = parse_album_title("Possible Band - First Light (2020) FLAC").unwrap();
    let mapped = map_release(&own, &library, Some(criteria), |_| albums.clone()).unwrap();
    assert_eq!(mapped.artist.map(|artist| artist.id), Some(1));
}
