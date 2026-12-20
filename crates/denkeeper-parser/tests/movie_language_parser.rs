//! Radarr's `LanguageParserFixture` and `IsoLanguagesFixture` (D126).
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_language_parser::{
    parse_movie_languages, parse_movie_subtitle_language, parse_movie_subtitle_language_information,
};
use denkeeper_parser::movie_title_parser::parse_movie_title;

type Check = Result<(), String>;

/// Upstream's `ParseMovieTitle(title, isDir).Languages`.
fn title_languages(title: &str, is_dir: bool) -> Result<Vec<MovieLanguage>, String> {
    parse_movie_title(title, is_dir)
        .map(|parsed| parsed.languages)
        .ok_or_else(|| "didn't parse".to_owned())
}

fn contains(result: &[MovieLanguage], language: MovieLanguage) -> Check {
    if result.contains(&language) {
        Ok(())
    } else {
        Err(format!("{result:?} lacks {language:?}"))
    }
}

/// Exactly these languages, in any order (upstream's count and contains).
fn exactly(mut got: Vec<MovieLanguage>, mut wanted: Vec<MovieLanguage>) -> Check {
    got.sort_by_key(|language| language.id);
    wanted.sort_by_key(|language| language.id);
    expect_eq("languages", got, wanted)
}

/// `should_parse_language_<name>`: the language, how upstream parses (the
/// whole title, as a folder or not, or the language parser alone).
fn single_language(method: &str) -> Option<(MovieLanguage, Parse)> {
    let name = method.strip_prefix("should_parse_language_")?;
    let parse = match name {
        "arabic" | "persian" | "bengali" | "telugu" | "slovak" | "latvian" => Parse::Title,
        "malayalam" | "kannada" | "albanian" | "afrikaans" | "marathi" | "tagalog" | "urdu"
        | "romansh" | "mongolian" | "georgian" | "irish" => Parse::Languages,
        _ => Parse::Folder,
    };
    let language = match name {
        "brazilian_portuguese" => MovieLanguage::PORTUGUESE_BRAZIL,
        "polish_subbed" => MovieLanguage::UNKNOWN,
        "ukrainian_multi" => MovieLanguage::UKRAINIAN,
        _ => MovieLanguage::by_name(name)?,
    };
    Some((language, parse))
}

#[derive(Clone, Copy)]
enum Parse {
    /// `ParseMovieTitle(title, true)`.
    Folder,
    /// `ParseMovieTitle(title)`.
    Title,
    /// `LanguageParser.ParseLanguages(title)`.
    Languages,
}

fn check_language(method: &str, case: &Case) -> Option<Check> {
    let title = case.str(0);
    Some(match method {
        "should_parse_language_french_english" => title_languages(title, true).and_then(|got| {
            contains(&got, MovieLanguage::FRENCH)
                .and_then(|()| contains(&got, MovieLanguage::ENGLISH))
        }),
        "should_parse_language_spanish_latino" => expect_eq(
            "first",
            parse_movie_languages(title)
                .first()
                .map(|language| language.id),
            Some(MovieLanguage::SPANISH_LATINO.id),
        ),
        "should_add_original_language_to_german_release_with_dl_tag" => {
            title_languages(title, false)
                .and_then(|got| exactly(got, vec![MovieLanguage::GERMAN, MovieLanguage::ORIGINAL]))
        }
        "should_not_add_original_language_to_german_release_when_title_contains_web_dl" => {
            title_languages(title, false).and_then(|got| exactly(got, vec![MovieLanguage::GERMAN]))
        }
        "should_parse_original_title_from_release_name" => title_languages(title, false)
            .and_then(|got| exactly(got, vec![MovieLanguage::ORIGINAL])),
        "should_add_original_language_and_english_to_german_release_with_ml_tag" => {
            title_languages(title, false).and_then(|got| {
                exactly(
                    got,
                    vec![
                        MovieLanguage::GERMAN,
                        MovieLanguage::ORIGINAL,
                        MovieLanguage::ENGLISH,
                    ],
                )
            })
        }
        "should_parse_subtitle_language_english" | "should_parse_subtitle_language" => expect_eq(
            "language",
            parse_movie_subtitle_language(title),
            MovieLanguage::ENGLISH,
        ),
        "should_parse_subtitle_language_unknown" => expect_eq(
            "language",
            parse_movie_subtitle_language(title),
            MovieLanguage::UNKNOWN,
        ),
        "should_parse_title_and_tags" => {
            let info = parse_movie_subtitle_language_information(title);
            let mut tags = info.language_tags.clone();
            let mut wanted: Vec<String> = case.args[1]
                .as_array()
                .unwrap()
                .iter()
                .map(|tag| tag.as_str().unwrap().to_owned())
                .collect();
            tags.sort();
            wanted.sort();
            expect_eq("tags", tags, wanted)
                .and_then(|()| expect_eq("title", info.title.as_deref(), case.args[2].as_str()))
                .and_then(|()| {
                    expect_eq(
                        "language",
                        Some(info.language),
                        MovieLanguage::by_name(case.str(3)),
                    )
                })
        }
        "should_not_parse_false_title" => {
            let info = parse_movie_subtitle_language_information(title);
            expect_eq("language", info.language, MovieLanguage::UNKNOWN)
                .and_then(|()| expect_eq("tags", info.language_tags.len(), 0))
                .and_then(|()| expect_eq("raw title", info.raw_title, None))
        }
        _ => {
            let (language, parse) = single_language(method)?;
            let got = match parse {
                Parse::Folder => title_languages(title, true),
                Parse::Title => title_languages(title, false),
                Parse::Languages => Ok(parse_movie_languages(title)),
            };
            got.and_then(|got| contains(&got, language))
        }
    })
}

fn check_iso(method: &str, case: &Case) -> Option<Check> {
    let found = MovieIsoLanguage::find(case.str(0)).map(|iso| iso.language);
    let wanted = match method {
        "should_return_iso_language_for_English" => Some(MovieLanguage::ENGLISH),
        "unknown_or_invalid_code_should_return_null" | "should_not_return_portuguese" => None,
        "should_return_portuguese" => Some(MovieLanguage::PORTUGUESE),
        "should_return_telugu" => Some(MovieLanguage::TELUGU),
        "should_return_afrikaans" => Some(MovieLanguage::AFRIKAANS),
        "should_return_marathi" => Some(MovieLanguage::MARATHI),
        "should_return_tagalog" => Some(MovieLanguage::TAGALOG),
        "should_return_urdu" => Some(MovieLanguage::URDU),
        "should_return_romansh" => Some(MovieLanguage::ROMANSH),
        "should_return_mongolian" => Some(MovieLanguage::MONGOLIAN),
        "should_return_bengali" => Some(MovieLanguage::BENGALI),
        "should_return_georgian" => Some(MovieLanguage::GEORGIAN),
        "should_return_irish" => Some(MovieLanguage::IRISH),
        "should_return_romanian" => Some(MovieLanguage::ROMANIAN),
        _ => return None,
    };
    Some(expect_eq("language", found, wanted))
}

#[test]
fn language_parser_fixture() {
    run(
        &load(include_str!(
            "../corpus/radarr/language_parser_fixture.json"
        )),
        &[],
        check_language,
    );
}

#[test]
fn iso_languages_fixture() {
    run(
        &load(include_str!("../corpus/radarr/iso_languages_fixture.json")),
        &[],
        check_iso,
    );
}

/// Radarr's ids, which differ from the shows'.
#[test]
fn ids_are_radarrs() {
    assert_eq!(MovieLanguage::HINDI.id, 26);
    assert_eq!(MovieLanguage::PORTUGUESE_BRAZIL.id, 30);
    assert_eq!(MovieLanguage::IRISH.id, 58);
    assert_eq!(MovieLanguage::ANY.id, -1);
    assert_eq!(MovieLanguage::by_id(-2), Some(MovieLanguage::ORIGINAL));
    assert_eq!(MovieLanguage::ALL.len(), 61);
}
