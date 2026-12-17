//! Radarr's title fixtures (D107): the parser, editions, release groups,
//! crap and hashed releases, clean titles, URLs, slugs and scene names.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_release_group_parser::parse_movie_release_group;
use denkeeper_parser::movie_title_parser::{
    InvalidCharacters, clean_movie_title, movie_scene_title, parse_movie_path, parse_movie_title,
    to_url_slug,
};
use denkeeper_parser::parsed_movie_info::ParsedMovieInfo;
use denkeeper_parser::title_parser::normalize_imdb_id;
use md5::{Digest, Md5};

type Check = Result<(), String>;

fn parsed(title: &str, is_dir: bool) -> Result<ParsedMovieInfo, String> {
    parse_movie_title(title, is_dir).ok_or_else(|| "didn't parse".to_owned())
}

/// A string argument that may be `null`.
fn text(case: &Case, index: usize) -> Option<&str> {
    case.args[index].as_str()
}

fn int(case: &Case, index: usize) -> i32 {
    i32::try_from(case.int(index)).unwrap()
}

fn all(checks: impl IntoIterator<Item = Check>) -> Check {
    for check in checks {
        check?;
    }
    Ok(())
}

fn title_of(parsed: &ParsedMovieInfo) -> String {
    parsed.primary_movie_title().to_owned()
}

/// `ToUrlSlug(input)` with upstream's defaults.
fn slug(input: &str) -> String {
    to_url_slug(input, InvalidCharacters::Remove, "-_", "-_")
}

/// The NormalizeTitleFixture methods that format a word into templates.
fn formatted(templates: &[&str], word: &str, want: &str) -> Check {
    all(templates.iter().map(|template| {
        let dirty = template.replace("{0}", word);
        expect_eq(&dirty, clean_movie_title(&dirty), want.to_owned())
    }))
}

fn check(method: &str, case: &Case) -> Option<Check> {
    Some(match method {
        // ParserFixture
        "should_parse_movie_title" => parsed(case.str(0), false)
            .and_then(|r| expect_eq("title", title_of(&r), case.str(1).to_owned())),
        "should_parse_anime_movie_title" => parsed(case.str(0), false).and_then(|r| {
            all([
                expect_eq("title", title_of(&r), case.str(1).to_owned()),
                expect_eq("group", r.release_group.as_deref(), text(case, 2)),
                expect_eq("year", r.year, int(case, 3)),
            ])
        }),
        "should_parse_anime_movie_title_without_year" => parsed(case.str(0), false).and_then(|r| {
            all([
                expect_eq("title", title_of(&r), case.str(1).to_owned()),
                expect_eq("group", r.release_group.as_deref(), text(case, 2)),
            ])
        }),
        "should_parse_german_movie" => parsed(case.str(0), false).and_then(|r| {
            all([
                expect_eq("title", title_of(&r), case.str(1).to_owned()),
                expect_eq("edition", r.edition.as_str(), case.str(2)),
                expect_eq("year", r.year, int(case, 3)),
            ])
        }),
        "should_parse_movie_alternative_titles" => parsed(case.str(0), true).and_then(|r| {
            let want: Vec<String> = case.args[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|title| title.as_str().unwrap().to_owned())
                .collect();
            expect_eq("titles", r.movie_titles, want)
        }),
        "should_parse_movie_folder_name" => parsed(case.str(0), true)
            .and_then(|r| expect_eq("title", title_of(&r), case.str(1).to_owned())),
        "should_parse_movie_year" => {
            parsed(case.str(0), false).and_then(|r| expect_eq("year", r.year, int(case, 1)))
        }
        "should_parse_tmdb_id" => {
            parsed(case.str(0), false).and_then(|r| expect_eq("tmdb", r.tmdb_id, int(case, 1)))
        }
        // Upstream checks the languages are only Unknown; Radarr's language
        // parser is step 17e3, so this checks the title parses
        // (corpus/DIFFERENCES.md).
        "should_not_parse_wrong_language_in_title" => parsed(case.str(0), true).map(|_| ()),
        "should_parse_hardcoded_subs" => parsed(case.str(0), false)
            .and_then(|r| expect_eq("subs", r.hardcoded_subs.as_deref(), text(case, 1))),
        "should_parse_imdb_in_title" => parsed(case.str(0), true)
            .and_then(|r| expect_eq("imdb", r.imdb_id.as_str(), case.str(1))),
        "should_normalize_imdbid" => expect_eq(
            "normalized",
            normalize_imdb_id(case.str(0)).as_deref(),
            text(case, 1),
        ),
        // EditionParserFixture
        "should_parse_edition" => parsed(case.str(0), false)
            .and_then(|r| expect_eq("edition", r.edition.as_str(), case.str(1))),
        "should_not_parse_edition" => {
            parsed(case.str(0), false).and_then(|r| expect_eq("edition", r.edition.as_str(), ""))
        }
        // ReleaseGroupParserFixture, UrlFixture
        "should_parse_release_group"
        | "should_parse_exception_release_group"
        | "should_not_include_extension_in_release_group"
        | "should_not_include_language_in_release_group"
        | "should_not_include_bad_suffix_in_release_group"
        | "should_parse_anime_release_groups"
        | "should_not_parse_anime_hash_as_release_group"
        | "should_not_parse_url_in_group" => expect_eq(
            "group",
            parse_movie_release_group(case.str(0)).as_deref(),
            case.args.get(1).and_then(|value| value.as_str()),
        ),
        "should_not_parse_url_in_name" => parsed(case.str(0), false).and_then(|r| {
            expect_eq(
                "clean title",
                clean_movie_title(r.primary_movie_title()),
                clean_movie_title(case.str(1)),
            )
        }),
        // CrapParserFixture
        "should_not_parse_crap"
        | "should_not_parse_file_name_without_proper_spacing"
        | "should_not_parse_invalid_release_name" => {
            expect_eq("parsed", parse_movie_title(case.str(0), false), None)
        }
        "should_not_parse_random" => {
            // Upstream draws with System.Random; any random strings test the
            // same thing. A fixed seed keeps runs repeatable.
            let charset: Vec<char> =
                "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ"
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
                if parse_movie_title(&text, false).is_some() {
                    parsed_any.push(text);
                }
            }
            expect_eq(
                "random strings that parsed",
                parsed_any,
                Vec::<String>::new(),
            )
        }
        // NormalizeTitleFixture
        "should_normalize_series_title"
        | "should_remove_special_characters_and_casing"
        | "should_not_remove_from_the_beginning_of_the_title" => expect_eq(
            "clean",
            clean_movie_title(case.str(0)),
            case.str(1).to_owned(),
        ),
        "should_remove_common_words_from_middle_of_title" => formatted(
            &["word.{0}.word", "word {0} word", "word-{0}-word"],
            case.str(0),
            "wordword",
        ),
        "should_not_remove_common_words_from_end_of_title" => formatted(
            &["word.word.{0}", "word-word-{0}", "word-word {0}"],
            case.str(0),
            &format!("wordword{}", case.str(0).to_lowercase()),
        ),
        "should_not_remove_common_words_in_the_middle_of_word" => formatted(
            &[
                "word.{0}word",
                "word {0}word",
                "word-{0}word",
                "word{0}.word",
                "word{0}-word",
                "word{0}-word",
            ],
            case.str(0),
            &format!("word{}word", case.str(0).to_lowercase()),
        ),
        "should_not_clean_word_from_beginning_of_string" => formatted(
            &["{0}.word.word", "{0}-word-word", "{0} word word"],
            case.str(0),
            &format!("{}wordword", case.str(0)),
        ),
        // SlugParserFixture
        "should_replace_accents" | "should_replace_double_occurence" => {
            expect_eq("slug", slug(case.str(0)), case.str(1).to_owned())
        }
        "should_replace_special_characters" => {
            expect_eq("slug", slug(case.str(0)), "testresult".to_owned())
        }
        "should_lowercase_capitals" => expect_eq(
            "slug",
            slug(case.str(0)),
            "this-is-a-mixed-case-sensitive-value".to_owned(),
        ),
        "should_trim_trailing_dashes_and_underscores" => {
            expect_eq("slug", slug(case.str(0)), "test".to_owned())
        }
        "should_replace_spaces_with_dash" => {
            expect_eq("slug", slug(case.str(0)), "test-result".to_owned())
        }
        "should_replace_special_characters_with_dash_when_enabled" => expect_eq(
            "slug",
            to_url_slug(case.str(0), InvalidCharacters::Dash, "-_", "-_"),
            "test-result".to_owned(),
        ),
        "should__not_replace_special_characters_with_dash_when_disabled" => {
            expect_eq("slug", slug(case.str(0)), "testresult".to_owned())
        }
        "should_trim_trailing_dashes_and_underscores_based_on_list" => expect_eq(
            "slug",
            to_url_slug(case.str(0), InvalidCharacters::Remove, case.str(1), ""),
            case.str(2).to_owned(),
        ),
        "should_replace_duplicate_characters_based_on_list" => expect_eq(
            "slug",
            to_url_slug(case.str(0), InvalidCharacters::Remove, "", case.str(1)),
            case.str(2).to_owned(),
        ),
        // SceneCheckerFixture
        "should_return_true_for_scene_names" => {
            expect_eq("scene", movie_scene_title(case.str(0)).is_some(), true)
        }
        "should_return_false_for_non_scene_names" => {
            expect_eq("scene", movie_scene_title(case.str(0)).is_some(), false)
        }
        "should_correctly_parse_scene_names" => expect_eq(
            "scene title",
            movie_scene_title(case.str(0)).as_deref(),
            Some(case.str(1)),
        ),
        _ => return None,
    })
}

macro_rules! fixture {
    ($name:ident, $file:literal) => {
        #[test]
        fn $name() {
            run(
                &load(include_str!(concat!("../corpus/radarr/", $file, ".json"))),
                &[],
                check,
            );
        }
    };
}

fixture!(parser_fixture, "parser_fixture");
fixture!(edition_parser_fixture, "edition_parser_fixture");
fixture!(release_group_parser_fixture, "release_group_parser_fixture");
fixture!(crap_parser_fixture, "crap_parser_fixture");
fixture!(normalize_title_fixture, "normalize_title_fixture");
fixture!(url_fixture, "url_fixture");
fixture!(slug_parser_fixture, "slug_parser_fixture");
fixture!(scene_checker_fixture, "scene_checker_fixture");

/// Upstream's `HashedReleaseFixture` (a `TestCaseSource`).
#[test]
fn hashed_release_fixture() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../corpus/radarr/hashed_release_fixture.json")).unwrap();
    let mut failures = Vec::new();
    for row in fixture["sources"]["HashedReleaseParserCases"]
        .as_array()
        .unwrap()
    {
        let path = row[0].as_str().unwrap();
        let wanted_quality = row[2]["ref"]
            .as_str()
            .unwrap()
            .trim_start_matches("Quality.")
            .to_lowercase();
        let quality = MovieQuality::ALL
            .into_iter()
            .find(|quality| quality.name.replace(['-', ' '], "").to_lowercase() == wanted_quality)
            .unwrap_or_else(|| panic!("no quality {wanted_quality}"));
        let got = parse_movie_path(path)
            .map(|r| (title_of(&r), r.quality.quality, r.release_group.clone()));
        let wanted = Some((
            row[1].as_str().unwrap().to_owned(),
            quality,
            row[3].as_str().map(str::to_owned),
        ));
        if got != wanted {
            failures.push(format!("{path}: got {got:?}, want {wanted:?}"));
        }
    }
    assert!(
        failures.is_empty(),
        "{} hashed cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// `CrapParserFixture.should_not_parse_md5`: 100 chained MD5 hashes.
#[test]
fn md5_hashes_dont_parse() {
    let mut text = "CRAPPY TEST SEED".to_owned();
    for _ in 0..100 {
        let digest = Md5::digest(text.as_bytes());
        text = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        assert!(parse_movie_title(&text, false).is_none(), "{text} parsed");
    }
}

/// `ParserFixture.should_remove_accents_from_title`.
#[test]
fn accents_removed() {
    assert_eq!(clean_movie_title("Carniv\u{00E0}le"), "carnivale");
}

/// NormalizeTitleFixture's single tests.
#[test]
fn clean_titles_around_acronyms() {
    for template in ["word.{0}.word", "word {0} word", "word-{0}-word"] {
        let dirty = template.replace("{0}", "a");
        assert_eq!(clean_movie_title(&dirty), "wordword", "{dirty}");
    }
    for template in [
        "word.{0}.N.K.L.E.word",
        "word {0} N K L E word",
        "word-{0}-N-K-L-E-word",
    ] {
        let dirty = template.replace("{0}", "a");
        assert_eq!(clean_movie_title(&dirty), "wordankleword", "{dirty}");
    }
    for template in [
        "word.N.K.L.E.{0}.word",
        "word N K L E {0} word",
        "word-N-K-L-E-{0}-word",
    ] {
        let dirty = template.replace("{0}", "a");
        assert_eq!(clean_movie_title(&dirty), "wordnkleaword", "{dirty}");
    }
    assert_eq!(clean_movie_title("Tokyo Ghoul A"), "tokyoghoula");
}

/// SlugParserFixture's tests of empty (and, upstream, null) lists.
#[test]
fn slugs_with_empty_lists() {
    for (trim, deduplicate) in [("", "-_"), ("-_", "")] {
        assert_eq!(
            to_url_slug("test", InvalidCharacters::Remove, trim, deduplicate),
            "test",
            "trim {trim:?}, deduplicate {deduplicate:?}"
        );
    }
}
