//! Lidarr's parser fixtures (D177): `ParserFixture`, `YearParsingFixture`,
//! `ReleaseGroupParserFixture`, `NormalizeTitleFixture`,
//! `CrapParserFixture`, `PathParserFixture` and
//! `ExtendedQualityParserRegex`, from `corpus/lidarr/`. Lidarr's
//! `MusicParserFixture` has only commented-out cases, and its
//! `ArtistTitleInfoFixture` and `HashedReleaseFixture` are ignored
//! upstream as a whole.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::music_quality_parser::parse_music_quality;
use denkeeper_parser::music_title::clean_artist_name;
use denkeeper_parser::music_title_parser::{
    ParsedAlbumInfo, YearMatchConfidence, clean_album_title, clean_track_title, parse_album_title,
    parse_album_title_with_search_criteria, parse_artist_name, parse_music_path,
    parse_release_group,
};
use md5::{Digest, Md5};

fn parsed(title: &str) -> Result<ParsedAlbumInfo, String> {
    parse_album_title(title).ok_or_else(|| "not parsed".to_owned())
}

/// Upstream's `GivenSearchCriteria`, with the list its builder starts
/// empty.
fn by_criteria(title: &str, artist: &str, album: &str) -> Result<ParsedAlbumInfo, String> {
    parse_album_title_with_search_criteria(title, artist, &[album])
        .ok_or_else(|| "not parsed".to_owned())
}

fn optional_int(case: &Case, index: usize) -> Option<i32> {
    case.args
        .get(index)
        .and_then(serde_json::Value::as_i64)
        .map(|value| i32::try_from(value).unwrap())
}

fn year(result: Option<ParsedAlbumInfo>, want: Option<i32>) -> Result<(), String> {
    match (result, want) {
        (Some(result), want) => expect_eq("year", result.release_year, want),
        (None, None) => Ok(()),
        (None, Some(_)) => Err("not parsed".to_owned()),
    }
}

fn check(method: &str, case: &Case) -> Option<Result<(), String>> {
    let title = case.str(0);
    Some(match method {
        // ParserFixture
        "should_parse_artist_name" => expect_eq(
            "artist",
            clean_artist_name(&parse_artist_name(title)),
            clean_artist_name(case.str(1)),
        ),
        "should_remove_common_tags_from_album_title" => {
            expect_eq("album", clean_album_title(title).as_str(), case.str(1))
        }
        "should_remove_common_tags_from_track_title" => {
            expect_eq("track", clean_track_title(title).as_str(), case.str(1))
        }
        "should_clean_up_invalid_path_characters" => {
            let _ = parse_album_title(title);
            Ok(())
        }
        "should_remove_request_info_from_title" => {
            parsed(title).and_then(|r| expect_eq("artist", r.artist_name.as_str(), case.str(1)))
        }
        "should_parse_artist_name_and_album_title" => parsed(title).and_then(|r| {
            let discography = case.args.get(3).and_then(serde_json::Value::as_bool);
            expect_eq("artist", r.artist_name.as_str(), case.str(1))
                .and_then(|()| expect_eq("album", r.album_title.as_str(), case.str(2)))
                .and_then(|()| {
                    expect_eq("discography", r.discography, discography.unwrap_or(false))
                })
        }),
        "should_parse_artist_name_and_album_title_by_search_criteria" => {
            by_criteria(title, "Black Sabbath", "Black Sabbath").and_then(|r| {
                expect_eq(
                    "artist",
                    r.artist_name.to_lowercase().as_str(),
                    "black sabbath",
                )
                .and_then(|()| {
                    expect_eq(
                        "album",
                        r.album_title.to_lowercase().as_str(),
                        "black sabbath",
                    )
                })
            })
        }
        "should_parse_year_or_year_range_from_discography" => parsed(title).and_then(|r| {
            expect_eq("discography", r.discography, true)
                .and_then(|()| expect_eq("start", i64::from(r.discography_start), case.int(1)))
                .and_then(|()| expect_eq("end", i64::from(r.discography_end), case.int(2)))
        }),
        "should_escape_albums" => by_criteria(case.str(2), title, case.str(1))
            .and_then(|r| expect_eq("album", r.album_title.as_str(), case.str(1))),
        "should_escape_artists" => by_criteria(case.str(2), title, case.str(1))
            .and_then(|r| expect_eq("artist", r.artist_name.as_str(), title)),
        "should_match_with_accent_in_artist_and_album" => {
            by_criteria(case.str(2), title, case.str(1)).and_then(|r| {
                expect_eq("artist", r.artist_name.as_str(), "Michael Buble")
                    .and_then(|()| expect_eq("album", r.album_title.as_str(), "Michael Buble"))
            })
        }
        // YearParsingFixture
        "should_parse_year_from_standard_formats" => parsed(title).and_then(|r| {
            expect_eq("year", r.release_year, optional_int(case, 1)).and_then(|()| {
                expect_eq("confidence", r.year_confidence, YearMatchConfidence::High)
            })
        }),
        "should_parse_year_from_parentheses_formats"
        | "should_parse_year_from_scene_formats"
        | "should_parse_year_from_artist_year_album_format" => {
            parsed(title).and_then(|r| expect_eq("year", r.release_year, optional_int(case, 1)))
        }
        "should_have_null_year_when_not_present" => year(parse_album_title(title), None),
        "should_not_parse_year_from_username_in_brackets" => {
            year(parse_album_title(title), optional_int(case, 1))
        }
        "should_not_set_release_year_for_discography" => parsed(title).and_then(|r| {
            expect_eq("discography", r.discography, true)
                .and_then(|()| expect_eq("year", r.release_year, None))
        }),
        "should_ignore_years_outside_valid_range" => match parse_album_title(title) {
            Some(r)
                if r.release_year
                    .is_some_and(|year| !(1900..=2100).contains(&year))
                    && r.year_confidence != YearMatchConfidence::Low =>
            {
                Err(format!("{r:?}"))
            }
            _ => Ok(()),
        },
        // ReleaseGroupParserFixture
        "should_parse_release_group"
        | "should_parse_exception_release_group"
        | "should_not_include_language_in_release_group"
        | "should_not_include_repost_in_release_group"
        | "should_parse_anime_release_groups" => expect_eq(
            "group",
            parse_release_group(title).as_deref(),
            case.args[1].as_str(),
        ),
        // NormalizeTitleFixture
        "should_normalize_artist_title"
        | "should_remove_special_characters_and_casing"
        | "should_not_remove_from_the_beginning_of_the_title"
        | "should_replace_percent_sign_with_percent_following_numbers" => {
            expect_eq("clean", clean_artist_name(title).as_str(), case.str(1))
        }
        "should_remove_common_words_from_middle_of_title" => cleans(
            &["word.{0}.word", "word {0} word", "word-{0}-word"],
            title,
            "wordword",
        ),
        "should_not_remove_common_words_from_end_of_title" => cleans(
            &["word.word.{0}", "word-word-{0}", "word-word {0}"],
            title,
            &format!("wordword{}", title.to_lowercase()),
        ),
        "should_not_remove_common_words_in_the_middle_of_word" => cleans(
            &[
                "word.{0}word",
                "word {0}word",
                "word-{0}word",
                "word{0}.word",
                "word{0}-word",
            ],
            title,
            &format!("word{}word", title.to_lowercase()),
        ),
        "should_not_clean_word_from_beginning_of_string" => cleans(
            &["{0}.word.word", "{0}-word-word", "{0} word word"],
            title,
            &format!("{title}wordword"),
        ),
        // CrapParserFixture
        "should_not_parse_crap" | "should_not_parse_file_name_without_proper_spacing" => {
            expect_eq("parsed", parse_album_title(title).is_some(), false)
        }
        // PathParserFixture: upstream asserts only that parsing returns.
        "should_parse_from_path" => {
            let _ = parse_music_path(title);
            Ok(())
        }
        // ExtendedQualityParserRegex
        "should_parse_reality_from_title" => expect_eq(
            "real",
            i64::from(parse_music_quality(title, None, 0, 0).revision.real),
            case.int(1),
        ),
        "should_parse_version_from_title" => expect_eq(
            "version",
            i64::from(parse_music_quality(title, None, 0, 0).revision.version),
            case.int(1),
        ),
        _ => return None,
    })
}

/// Each format with `{0}` as `word` cleans to `want`.
fn cleans(formats: &[&str], word: &str, want: &str) -> Result<(), String> {
    formats.iter().try_for_each(|format| {
        expect_eq(
            format,
            clean_artist_name(&format.replace("{0}", word)).as_str(),
            want,
        )
    })
}

/// `should_not_parse_random` (a number argument, not a title).
fn check_random(method: &str, case: &Case) -> Option<Result<(), String>> {
    if method != "should_not_parse_random" {
        return check(method, case);
    }
    // Upstream draws with System.Random; any random strings test the same
    // thing. A fixed seed keeps runs repeatable.
    let charset: Vec<char> = "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
        .chars()
        .collect();
    let mut state: u64 = 0x2545_F491_4F6C_DD1D ^ u64::try_from(case.int(0)).unwrap();
    let mut parsed_any = Vec::new();
    for _ in 0..500 {
        let text: String = (0..case.int(0))
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                charset[usize::try_from(state % 62).unwrap()]
            })
            .collect();
        if parse_album_title(&text).is_some() {
            parsed_any.push(text);
        }
    }
    Some(expect_eq(
        "random strings that parsed",
        parsed_any,
        Vec::<String>::new(),
    ))
}

#[test]
fn parser_fixture() {
    run(
        &load(include_str!("../corpus/lidarr/parser_fixture.json")),
        // Upstream ignores the method as a whole ("until track parsing
        // rework").
        &["should_parse_quality_from_extension"],
        check,
    );
}

#[test]
fn year_parsing_fixture() {
    run(
        &load(include_str!("../corpus/lidarr/year_parsing_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn release_group_parser_fixture() {
    run(
        &load(include_str!(
            "../corpus/lidarr/release_group_parser_fixture.json"
        )),
        &[],
        check,
    );
}

#[test]
fn normalize_title_fixture() {
    run(
        &load(include_str!(
            "../corpus/lidarr/normalize_title_fixture.json"
        )),
        &[],
        check,
    );
}

#[test]
fn crap_parser_fixture() {
    run(
        &load(include_str!("../corpus/lidarr/crap_parser_fixture.json")),
        &[],
        check_random,
    );
}

#[test]
fn path_parser_fixture() {
    run(
        &load(include_str!("../corpus/lidarr/path_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn extended_quality_parser_regex() {
    run(
        &load(include_str!(
            "../corpus/lidarr/extended_quality_parser_regex.json"
        )),
        &[],
        check,
    );
}

/// `ParserFixture.should_remove_accents_from_title`.
#[test]
fn accents_are_removed() {
    assert_eq!(clean_artist_name("Carniv\u{e0}le"), "carnivale");
}

/// `ParserFixture.should_not_parse_artist_name_and_album_title_by_incorrect_search_criteria`.
#[test]
fn other_criteria_dont_match() {
    assert_eq!(
        parse_album_title_with_search_criteria(
            "Black Sabbath  Black Sabbath FLAC",
            "Abba",
            &["Abba"]
        ),
        None
    );
}

/// `ParserFixture.should_find_result_if_multiple_albums_in_searchcriteria`.
#[test]
fn one_of_several_albums_matches() {
    let result = parse_album_title_with_search_criteria(
        "Michael Buble Christmas (Deluxe Special Edition) CD FLAC 2012 UNDERTONE iNT",
        "Michael Bubl\u{e9}",
        &[
            "Call Me Irresponsible",
            "Michael Bubl\u{e9}",
            "love",
            "Christmas",
            "To Be Loved",
        ],
    )
    .unwrap();
    assert_eq!(result.artist_name, "Michael Buble");
    assert_eq!(result.album_title, "Christmas");
}

/// `YearParsingFixture.should_set_release_date_string_from_year` and
/// `should_handle_empty_release_date_when_no_year`.
#[test]
fn release_date_is_the_year() {
    let result = parse_album_title("Artist - Album (2020) FLAC").unwrap();
    assert_eq!(
        (result.release_date.as_str(), result.release_year),
        ("2020", Some(2020))
    );
    if let Some(result) = parse_album_title("Artist - Album [FLAC]")
        && result.release_year.is_none()
    {
        assert_eq!(result.release_date, "");
    }
}

/// `NormalizeTitleFixture.should_remove_a_from_middle_of_title` and
/// `should_not_clean_trailing_a`.
#[test]
fn a_in_the_middle_goes_but_not_at_the_end() {
    assert_eq!(
        cleans(
            &["word.{0}.word", "word {0} word", "word-{0}-word"],
            "a",
            "wordword"
        ),
        Ok(())
    );
    assert_eq!(clean_artist_name("Tokyo Ghoul A"), "tokyoghoula");
}

/// `CrapParserFixture.should_not_parse_md5`: 100 chained MD5 hashes,
/// uppercase hex.
#[test]
fn md5_hashes_dont_parse() {
    let mut text = "CRAPPY TEST SEED".to_owned();
    for _ in 0..100 {
        let digest = Md5::digest(text.as_bytes());
        text = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        assert!(parse_album_title(&text).is_none(), "{text} parsed");
    }
}
