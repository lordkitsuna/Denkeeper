//! Upstream's `LanguageParserFixture` and `IsoLanguagesFixture`.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::language::{IsoLanguage, Language};
use denkeeper_parser::language_parser::{
    parse_languages, parse_subtitle_language, parse_subtitle_language_information,
};
use denkeeper_parser::title_parser::parse_title;

/// `should_parse_language_<name>`: the result contains that language.
fn single_language(method: &str) -> Option<Language> {
    let name = method.strip_prefix("should_parse_language_")?;
    Some(match name {
        "portuguese_brazil" => Language::PORTUGUESE_BRAZIL,
        "spanish_latino" => Language::SPANISH_LATINO,
        _ => Language::by_name(name)?,
    })
}

/// Methods that assert the result is exactly these languages, in any order.
fn exact_languages(method: &str) -> Option<Vec<Language>> {
    Some(match method {
        "should_parse_hindi_and_english" => vec![Language::HINDI, Language::ENGLISH],
        "should_parse_english_spanish_and_catalan" => {
            vec![Language::ENGLISH, Language::SPANISH, Language::CATALAN]
        }
        "should_parse_spanish_and_catalan" => vec![Language::SPANISH, Language::CATALAN],
        "should_parse_language_russian_and_georgian" => vec![Language::RUSSIAN, Language::GEORGIAN],
        "should_parse_language_english_french_german_italian_portuguese_spanish" => vec![
            Language::ENGLISH,
            Language::FRENCH,
            Language::GERMAN,
            Language::ITALIAN,
            Language::PORTUGUESE,
            Language::SPANISH,
        ],
        _ => return None,
    })
}

fn contains(result: &[Language], language: Language) -> Result<(), String> {
    if result.contains(&language) {
        Ok(())
    } else {
        Err(format!("{result:?} lacks {language:?}"))
    }
}

/// Methods that parse the whole title and check exactly these languages.
fn through_parse_title(method: &str) -> Option<Vec<Language>> {
    Some(match method {
        "should_add_original_language_to_german_release_with_dl_tag" => {
            vec![Language::GERMAN, Language::ORIGINAL]
        }
        "should_not_add_original_language_to_german_release_when_title_contains_web_dl" => {
            vec![Language::GERMAN]
        }
        "should_add_original_language_and_english_to_german_release_with_ml_tag" => {
            vec![Language::GERMAN, Language::ORIGINAL, Language::ENGLISH]
        }
        "should_parse_original_title_from_release_name" => vec![Language::ORIGINAL],
        "should_parse_english_and_ukranian" => vec![Language::UKRAINIAN, Language::ENGLISH],
        "should_parse_turkish_and_ukranian" => vec![Language::UKRAINIAN, Language::TURKISH],
        "should_parse_azerbaijani" => vec![Language::AZERBAIJANI],
        "should_parse_uzbek" => vec![Language::UZBEK],
        _ => return None,
    })
}

fn check_language(method: &str, case: &Case) -> Option<Result<(), String>> {
    if let Some(mut wanted) = through_parse_title(method) {
        let Some(result) = parse_title(case.str(0)) else {
            return Some(Err("didn't parse".to_owned()));
        };
        let mut got = result.languages;
        got.sort_by_key(|language| language.id);
        wanted.sort_by_key(|language| language.id);
        return Some(expect_eq("languages", got, wanted));
    }
    if let Some(mut wanted) = exact_languages(method) {
        let mut got = parse_languages(case.str(0));
        got.sort_by_key(|language| language.id);
        wanted.sort_by_key(|language| language.id);
        return Some(expect_eq("languages", got, wanted));
    }
    if method == "should_parse_language_french_english" {
        let result = parse_languages(case.str(0));
        return Some(
            contains(&result, Language::FRENCH).and_then(|()| contains(&result, Language::ENGLISH)),
        );
    }
    if method == "should_parse_language_regardless_of_culture" {
        let language = Language::ALL
            .into_iter()
            .find(|language| language.name == case.str(1))
            .unwrap();
        return Some(contains(&parse_languages(case.str(0)), language));
    }
    if let Some(language) = single_language(method) {
        return Some(contains(&parse_languages(case.str(0)), language));
    }
    Some(match method {
        "should_parse_subtitle_language_unknown" => expect_eq(
            "language",
            parse_subtitle_language(case.str(0)),
            Language::UNKNOWN,
        ),
        "should_parse_subtitle_language_english" => expect_eq(
            "language",
            parse_subtitle_language(case.str(0)),
            Language::ENGLISH,
        ),
        "should_parse_title_and_tags" => {
            let info = parse_subtitle_language_information(case.str(0));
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
                        Language::by_name(case.str(3)),
                    )
                })
        }
        "should_not_parse_false_title" => {
            let info = parse_subtitle_language_information(case.str(0));
            expect_eq("language", info.language, Language::UNKNOWN)
                .and_then(|()| expect_eq("tags", info.language_tags.len(), 0))
                .and_then(|()| expect_eq("raw title", info.raw_title, None))
        }
        _ => return None,
    })
}

fn check_iso(method: &str, case: &Case) -> Option<Result<(), String>> {
    let found = IsoLanguage::find(case.str(0)).map(|iso| iso.language);
    let wanted = match method {
        "should_return_iso_language_for_English" => Some(Language::ENGLISH),
        "unknown_or_invalid_code_should_return_null" | "should_not_return_portuguese" => None,
        "should_return_portuguese" => Some(Language::PORTUGUESE),
        "should_lookup_cze_via_alternate_iso_code_mapping" => Some(Language::CZECH),
        "should_return_urdu" => Some(Language::URDU),
        "should_return_romansh" => Some(Language::ROMANSH),
        "should_return_georgian" => Some(Language::GEORGIAN),
        "should_return_irish" => Some(Language::IRISH),
        "should_find_iso_language_regardless_of_culture" => Language::ALL
            .into_iter()
            .find(|language| language.name == case.str(1)),
        _ => return None,
    };
    Some(expect_eq("language", found, wanted))
}

#[test]
fn language_parser_fixture() {
    run(
        &load(include_str!("../corpus/language_parser_fixture.json")),
        &[],
        check_language,
    );
}

#[test]
fn iso_languages_fixture() {
    run(
        &load(include_str!("../corpus/iso_languages_fixture.json")),
        &[],
        check_iso,
    );
}

/// Upstream's `should_parse_subtitle_language_regardless_of_culture`.
#[test]
fn subtitle_language_regardless_of_culture() {
    assert_eq!(
        parse_subtitle_language("Series Title - S01E01 - Pilot.IT.sub"),
        Language::ITALIAN
    );
}
