//! Upstream's title fixtures: unicode, path, normalization, series title
//! info, sub and release groups, mini series, specials, general parser, URL,
//! scene checks, season titles, season formatting, hashed releases.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::language::Language;
use denkeeper_parser::parsed_episode_info::{
    ParsedEpisodeInfo, ReleaseType, format_season_numbers,
};
use denkeeper_parser::quality::{DetectionSource, Quality};
use denkeeper_parser::release_group_parser::parse_release_group;
use denkeeper_parser::title_parser::{
    clean_series_title, is_scene_title, normalize_episode_title, parse_path, parse_season_title,
    parse_series_name, parse_title,
};

type Check = Result<(), String>;

fn parsed(title: &str) -> Result<ParsedEpisodeInfo, String> {
    parse_title(title).ok_or_else(|| "didn't parse".to_owned())
}

fn int(case: &Case, index: usize) -> i32 {
    i32::try_from(case.int(index)).unwrap()
}

fn ints(value: &serde_json::Value) -> Vec<i32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|n| i32::try_from(n.as_i64().unwrap()).unwrap())
        .collect()
}

fn sorted(mut values: Vec<i32>) -> Vec<i32> {
    values.sort_unstable();
    values
}

fn all(checks: impl IntoIterator<Item = Check>) -> Check {
    checks
        .into_iter()
        .collect::<Result<Vec<()>, String>>()
        .map(|_| ())
}

/// Upstream's `XmlCleaner.ReplaceUnicode`: drops characters XML can't hold.
fn replace_unicode(text: &str) -> String {
    text.chars()
        .filter(|c| matches!(*c, '\u{9}' | '\u{A}' | '\u{D}' | '\u{20}'..='\u{D7FF}' | '\u{E000}'..='\u{FFFD}'))
        .collect()
}

/// A `Quality.WEBDL720p`-style reference.
fn quality_named(reference: &str) -> Quality {
    let wanted = reference.to_lowercase();
    Quality::ALL
        .into_iter()
        .find(|quality| quality.name.replace(['-', ' '], "").to_lowercase() == wanted)
        .unwrap_or_else(|| panic!("no quality {reference}"))
}

fn release_type_named(reference: &str) -> ReleaseType {
    match reference {
        "SingleEpisode" => ReleaseType::SingleEpisode,
        "MultiEpisode" => ReleaseType::MultiEpisode,
        "SeasonPack" => ReleaseType::SeasonPack,
        "MultiSeasonPack" => ReleaseType::MultiSeasonPack,
        "Unknown" => ReleaseType::Unknown,
        other => panic!("no release type {other}"),
    }
}

fn group(case: &Case, index: usize) -> Option<&str> {
    case.args.get(index).and_then(|value| value.as_str())
}

fn check(method: &str, case: &Case) -> Option<Check> {
    Some(match method {
        // UnicodeReleaseParserFixture
        "should_parse_chinese_anime_releases"
        | "should_parse_chinese_anime_season_episode_releases"
        | "should_parse_unbracketed_chinese_anime_releases"
        | "should_parse_false_positive_chinese_anime_releases" => {
            parsed(&replace_unicode(case.str(0))).and_then(|r| {
                all([
                    expect_eq("group", r.release_group.as_deref(), group(case, 2)),
                    expect_eq(
                        "absolute",
                        r.absolute_episode_numbers.clone(),
                        vec![int(case, 3)],
                    ),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("full season", r.full_season, false),
                ])
            })
        }
        "should_parse_chinese_multiepisode_releases" => parsed(&replace_unicode(case.str(0)))
            .and_then(|r| {
                all([
                    expect_eq("group", r.release_group.as_deref(), group(case, 2)),
                    expect_eq(
                        "absolute",
                        sorted(r.absolute_episode_numbers.clone()),
                        sorted(ints(&case.args[3])),
                    ),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("full season", r.full_season, false),
                ])
            }),
        "should_parse_gm_team_releases_and_files" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq(
                    "absolute",
                    r.absolute_episode_numbers.clone(),
                    vec![int(case, 2)],
                ),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("full season", r.full_season, false),
                expect_eq("group", r.release_group.as_deref(), Some("GM-Team")),
            ])
        }),
        "should_parse_unicode_digits" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq(
                    "absolute",
                    r.absolute_episode_numbers.clone(),
                    vec![int(case, 2)],
                ),
                expect_eq(
                    "special absolute",
                    r.special_absolute_episode_numbers.len(),
                    0,
                ),
                expect_eq("full season", r.full_season, false),
            ])
        }),
        "should_parse_full_season_releases" => {
            parsed(&replace_unicode(case.str(0))).and_then(|r| {
                all([
                    expect_eq("group", r.release_group.as_deref(), group(case, 2)),
                    expect_eq("episodes", r.episode_numbers.len(), 0),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("full season", r.full_season, true),
                    expect_eq("seasons", r.season_numbers, vec![int(case, 3)]),
                ])
            })
        }
        "should_parse_multi_episode_release" => {
            parsed(&replace_unicode(case.str(0))).and_then(|r| {
                all([
                    expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 3)]),
                    expect_eq(
                        "episodes",
                        sorted(r.episode_numbers.clone()),
                        sorted(ints(&case.args[4])),
                    ),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("full season", r.full_season, false),
                ])
            })
        }
        // PathParserFixture
        "should_parse_from_path" => parse_path(case.str(0))
            .ok_or_else(|| "didn't parse".to_owned())
            .and_then(|r| {
                all([
                    expect_eq("episodes", r.episode_numbers.clone(), vec![int(case, 2)]),
                    expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 1)]),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("full season", r.full_season, false),
                ])
            }),
        "should_parse_multi_episode_from_path" => parse_path(case.str(0))
            .ok_or_else(|| "didn't parse".to_owned())
            .and_then(|r| {
                all([
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 2)]),
                    expect_eq(
                        "episodes",
                        sorted(r.episode_numbers.clone()),
                        sorted(ints(&case.args[3])),
                    ),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("full season", r.full_season, false),
                ])
            }),
        // NormalizeSeriesTitleFixture
        "should_normalize_series_title"
        | "should_remove_special_characters_and_casing"
        | "should_not_remove_from_the_beginning_of_the_title"
        | "should_replace_percent_sign_with_percent_following_numbers" => expect_eq(
            "clean",
            clean_series_title(case.str(0)),
            case.str(1).to_owned(),
        ),
        "should_remove_common_words_from_middle_of_title" => {
            all(
                ["word.{0}.word", "word {0} word", "word-{0}-word"].map(|f| {
                    expect_eq(
                        "clean",
                        clean_series_title(&f.replace("{0}", case.str(0))),
                        "wordword".to_owned(),
                    )
                }),
            )
        }
        "should_not_remove_common_words_from_end_of_title" => {
            all(
                ["word.word.{0}", "word-word-{0}", "word-word {0}"].map(|f| {
                    expect_eq(
                        "clean",
                        clean_series_title(&f.replace("{0}", case.str(0))),
                        format!("wordword{}", case.str(0).to_lowercase()),
                    )
                }),
            )
        }
        "should_not_remove_common_words_in_the_middle_of_word" => all([
            "word.{0}word",
            "word {0}word",
            "word-{0}word",
            "word{0}.word",
            "word{0}-word",
            "word{0}-word",
        ]
        .map(|f| {
            expect_eq(
                "clean",
                clean_series_title(&f.replace("{0}", case.str(0))),
                format!("word{}word", case.str(0).to_lowercase()),
            )
        })),
        "should_not_clean_word_from_beginning_of_string" => {
            all(
                ["{0}.word.word", "{0}-word-word", "{0} word word"].map(|f| {
                    expect_eq(
                        "clean",
                        clean_series_title(&f.replace("{0}", case.str(0))),
                        format!("{}wordword", case.str(0)),
                    )
                }),
            )
        }
        // NormalizeEpisodeTitleFixture
        "should_normalize_episode_title" => expect_eq(
            "normalized",
            normalize_episode_title(case.str(0)),
            case.str(1).to_owned(),
        ),
        // SubGroupParserFixture
        "should_parse_sub_group_from_title_as_release_group" => parsed(case.str(0))
            .and_then(|r| expect_eq("group", r.release_group.as_deref(), group(case, 1))),
        // ReleaseGroupParserFixture, UrlFixture
        "should_parse_release_group"
        | "should_parse_exception_release_group"
        | "should_not_include_language_in_release_group"
        | "should_not_include_repost_in_release_group"
        | "should_parse_anime_release_groups"
        | "should_not_parse_url_in_group" => expect_eq(
            "group",
            parse_release_group(case.str(0)).as_deref(),
            group(case, 1),
        ),
        "should_not_parse_anime_hash_as_release_group"
        | "should_not_parse_episode_title_as_release_group" => {
            expect_eq("group", parse_release_group(case.str(0)), None)
        }
        // MiniSeriesEpisodeParserFixture
        "should_parse_mini_series_episode" | "should_parse_korean_series_episode" => {
            parsed(case.str(0)).and_then(|r| {
                all([
                    expect_eq("episodes", r.episode_numbers.clone(), vec![int(case, 2)]),
                    expect_eq("seasons", r.season_numbers.clone(), vec![1]),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("full season", r.full_season, false),
                ])
            })
        }
        // IsPossibleSpecialEpisodeFixture
        "IsPossibleSpecialEpisode_should_be_true"
        | "IsPossibleSpecialEpisode_should_be_true_if_e00_special" => parsed(case.str(0))
            .and_then(|r| expect_eq("possible special", r.is_possible_special_episode(), true)),
        "IsPossibleSpecialEpisode_should_be_false_for_Special_in_title" => parsed(case.str(0))
            .and_then(|r| expect_eq("possible special", r.is_possible_special_episode(), false)),
        // ParserFixture, UrlFixture
        "should_parse_series_name" | "should_not_parse_url_in_name" => expect_eq(
            "series name",
            clean_series_title(&parse_series_name(case.str(0))),
            clean_series_title(case.str(1)),
        ),
        "should_parse_series_title_info" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq(
                    "title without year",
                    r.series_title_info.title_without_year.as_str(),
                    case.str(1),
                ),
                expect_eq(
                    "year",
                    r.series_title_info.year,
                    if case.args.len() > 2 { int(case, 2) } else { 0 },
                ),
            ])
        }),
        "should_clean_up_invalid_path_characters" => {
            // Upstream only checks this doesn't throw.
            let _ = parse_title(case.str(0));
            Ok(())
        }
        "should_remove_request_info_from_title" => parsed(case.str(0))
            .and_then(|r| expect_eq("series title", r.series_title.as_str(), case.str(1))),
        "should_parse_quality_from_extension" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("unknown", r.quality.quality == Quality::UNKNOWN, false),
                expect_eq(
                    "source",
                    r.quality.source_detection_source,
                    DetectionSource::Extension,
                ),
                expect_eq(
                    "resolution",
                    r.quality.resolution_detection_source,
                    DetectionSource::Extension,
                ),
            ])
        }),
        "should_parse_releasetitle" => parsed(case.str(0))
            .and_then(|r| expect_eq("release title", r.release_title.as_str(), case.str(1))),
        "should_parse_multiple_series_titles" => parsed(case.str(0)).and_then(|r| {
            let mut got = r.series_title_info.all_titles.unwrap_or_default();
            let mut wanted: Vec<String> = case.args[1..]
                .iter()
                .map(|t| t.as_str().unwrap().to_owned())
                .collect();
            got.sort();
            wanted.sort();
            expect_eq("titles", got, wanted)
        }),
        "should_parse_language_after_parsing_title" => parsed(case.str(0)).and_then(|r| {
            expect_eq(
                "languages",
                r.languages,
                vec![Language::by_name(case.str(1)).unwrap()],
            )
        }),
        // SceneCheckerFixture
        "should_return_true_for_scene_names" => {
            expect_eq("scene", is_scene_title(case.str(0)), true)
        }
        "should_return_false_for_non_scene_names" => {
            expect_eq("scene", is_scene_title(case.str(0)), false)
        }
        // SeasonTitleParserFixture
        "should_return_the_title_when_there_is_no_season_or_episode" => {
            parse_season_title(case.str(0))
                .ok_or_else(|| "didn't parse".to_owned())
                .and_then(|r| {
                    all([
                        expect_eq("series title", r.series_title.as_str(), case.str(1)),
                        expect_eq("full season", r.full_season, true),
                        expect_eq("season title", r.is_season_title, true),
                        expect_eq("seasons", r.season_numbers.len(), 0),
                        expect_eq("episodes", r.episode_numbers.len(), 0),
                        expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    ])
                })
        }
        "should_populate_the_fields_the_decision_engine_reads" => parse_season_title(case.str(0))
            .ok_or_else(|| "didn't parse".to_owned())
            .and_then(|r| expect_eq("has languages", !r.languages.is_empty(), true)),
        "should_not_return_a_title_when_stripping_leaves_metadata"
        | "should_not_return_a_title_for_an_extra" => {
            expect_eq("parsed", parse_season_title(case.str(0)).is_some(), false)
        }
        "should_not_flag_a_release_the_regexes_can_parse" => {
            parsed(case.str(0)).and_then(|r| expect_eq("season title", r.is_season_title, false))
        }
        "should_leave_parse_title_rejecting_what_it_rejects_today" => {
            expect_eq("parsed", parse_title(case.str(0)).is_some(), false)
        }
        // SeasonNumbersFormatterFixture
        "should_format_season_numbers" => expect_eq(
            "formatted",
            format_season_numbers(&ints(&case.args[0]), 1),
            case.str(1).to_owned(),
        ),
        "should_format_season_numbers_with_number_format" => expect_eq(
            "formatted",
            format_season_numbers(&ints(&case.args[0]), 2),
            case.str(1).to_owned(),
        ),
        // ParsedEpisodeInfoFixture
        "should_format_full_season" => {
            let mut info = parse_title("Series Title S01E01").unwrap();
            info.series_title = "Series Title".to_owned();
            info.season_numbers = ints(&case.args[0]);
            info.episode_numbers = Vec::new();
            info.full_season = true;
            let text = info.to_string();
            expect_eq("contains", text.contains(case.str(1)), true)
                .map_err(|e| format!("{e}: {text}"))
        }
        "should_get_release_type" => parsed(case.str(0)).and_then(|r| {
            expect_eq(
                "release type",
                r.release_type(),
                release_type_named(case.reference(1)),
            )
        }),
        _ => return None,
    })
}

macro_rules! fixture {
    ($name:ident, $file:literal) => {
        #[test]
        fn $name() {
            run(
                &load(include_str!(concat!("../corpus/", $file, ".json"))),
                &[],
                check,
            );
        }
    };
}

fixture!(
    unicode_release_parser_fixture,
    "unicode_release_parser_fixture"
);
fixture!(path_parser_fixture, "path_parser_fixture");
fixture!(
    normalize_series_title_fixture,
    "normalize_series_title_fixture"
);
fixture!(
    normalize_episode_title_fixture,
    "normalize_episode_title_fixture"
);
fixture!(sub_group_parser_fixture, "sub_group_parser_fixture");
fixture!(release_group_parser_fixture, "release_group_parser_fixture");
fixture!(
    mini_series_episode_parser_fixture,
    "mini_series_episode_parser_fixture"
);
fixture!(
    is_possible_special_episode_fixture,
    "is_possible_special_episode_fixture"
);
fixture!(parser_fixture, "parser_fixture");
fixture!(url_fixture, "url_fixture");
fixture!(scene_checker_fixture, "scene_checker_fixture");
fixture!(season_title_parser_fixture, "season_title_parser_fixture");
fixture!(
    season_numbers_formatter_fixture,
    "season_numbers_formatter_fixture"
);
fixture!(parsed_episode_info_fixture, "parsed_episode_info_fixture");

/// Upstream's `HashedReleaseFixture` (a `TestCaseSource`).
#[test]
fn hashed_release_fixture() {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../corpus/hashed_release_fixture.json")).unwrap();
    let mut failures = Vec::new();
    for row in fixture["sources"]["HashedReleaseParserCases"]
        .as_array()
        .unwrap()
    {
        let path = row[0].as_str().unwrap();
        let quality = quality_named(
            row[2]["ref"]
                .as_str()
                .unwrap()
                .trim_start_matches("Quality."),
        );
        let result = parse_path(path);
        let got = result.as_ref().map(|r| {
            (
                r.series_title.clone(),
                r.quality.quality,
                r.release_group.clone(),
            )
        });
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

/// `ReleaseGroupParserFixture.should_not_include_extension_in_release_group`.
#[test]
fn release_group_from_path_excludes_extension() {
    let result =
        parse_path(r"C:\Test\Doctor.Series.2005.s01e01.internal.bdrip.x264-archivist.mkv").unwrap();
    assert_eq!(result.release_group.as_deref(), Some("archivist"));
}

/// `ParserFixture.should_remove_accents_from_title`.
#[test]
fn accents_removed() {
    assert_eq!(clean_series_title("Seri\u{E0}es"), "seriaes");
}

/// `NormalizeSeriesTitleFixture`'s cases without arguments.
#[test]
fn normalize_series_title_singles() {
    for format in ["word.{0}.word", "word {0} word", "word-{0}-word"] {
        assert_eq!(
            clean_series_title(&format.replace("{0}", "a")),
            "wordword",
            "should_remove_a_from_middle_of_title"
        );
    }
    assert_eq!(
        clean_series_title("Series Title A"),
        "seriestitlea",
        "should_not_clean_trailing_a"
    );
}

/// `SeriesTitleInfoFixture` (cases without arguments).
#[test]
fn series_title_info_fixture() {
    let plain = parse_title("Series.Title.S01E01.pilot.720p.hdtv")
        .unwrap()
        .series_title_info;
    assert_eq!(plain.year, 0);
    assert_eq!(plain.title, plain.title_without_year);
    let with_year = parse_title("Series.Title.2004.S01E01.pilot.720p.hdtv")
        .unwrap()
        .series_title_info;
    assert_eq!(with_year.year, 2004);
    assert_eq!(with_year.title, "Series Title 2004");
    assert_eq!(with_year.title_without_year, "Series Title");
}

/// `ParsedEpisodeInfoFixture` and `IsPossibleSpecialEpisodeFixture` cases
/// built by hand upstream.
#[test]
fn parsed_episode_info_properties() {
    let mut info = parse_title("Series Title S01E01").unwrap();
    let mut with = |seasons: Vec<i32>, episodes: Vec<i32>, title: &str| {
        info.season_numbers = seasons;
        info.episode_numbers = episodes;
        info.series_title = title.to_owned();
        info.special = false;
        info.air_date = None;
        info.clone()
    };
    assert!(
        with(vec![2], vec![0], "").is_possible_scene_season_special(),
        "episode 0 of a season is a possible scene season special"
    );
    assert!(
        !with(vec![0], vec![0], "").is_possible_scene_season_special(),
        "episode 0 of season 0 is no scene season special"
    );
    assert!(
        !with(vec![], vec![0], "").is_possible_scene_season_special(),
        "episode 0 without a season is no scene season special"
    );
    assert!(
        !with(vec![], vec![7], "").is_possible_special_episode(),
        "an episode without a season or title is no possible special"
    );
    assert!(
        with(vec![0], vec![7], "").is_possible_special_episode(),
        "an episode of season 0 is a possible special"
    );
    assert!(
        !with(vec![1], vec![7], "").is_possible_special_episode(),
        "should_not_treat_files_without_a_series_title_as_a_special"
    );
    assert!(
        with(vec![1], vec![], "").is_possible_special_episode(),
        "should_return_true_when_episode_numbers_is_empty"
    );
    let mut info = with(vec![2], vec![5, 6], "Series Title");
    info.full_season = false;
    assert!(info.to_string().contains("S02E05-06"), "{info}");
}

/// D253: an episode-only file name in a season pack's folder is that
/// season's episode, with the folder's series title, as upstream reads
/// one in a `Season 3` folder; a folder that isn't one season's pack
/// still reads as before.
#[test]
fn episode_only_files_in_a_season_packs_folder_are_its_episodes() {
    let read = |path: &str| {
        parse_path(path).map(|r| {
            (
                r.series_title.clone(),
                r.season_numbers.clone(),
                r.episode_numbers.clone(),
                r.full_season,
            )
        })
    };
    let folder = "/downloads/Possible.Agents.S03.2160p.REMUX-GROUP";
    assert_eq!(
        read(&format!("{folder}/E01.Smells.Like.Fresh.Paint.mkv")),
        Some(("Possible Agents".to_owned(), vec![3], vec![1], false)),
        "the pack's season and title, the file's episode"
    );
    let pack = parse_path(&format!("{folder}/E05.Signs.mkv")).unwrap();
    assert_eq!(
        (pack.quality.quality, pack.release_group.as_deref()),
        (Quality::BLURAY_2160P_REMUX, Some("GROUP")),
        "the pack folder's quality and group, not the extension's guess"
    );
    assert_eq!(
        read(&format!("{folder}/E03.4-5-1.mkv")),
        Some(("Possible Agents".to_owned(), vec![3], vec![3], false)),
        "a title that starts with numbers after the episode"
    );
    assert_eq!(
        read(&format!("{folder}/E04E05.Double.Bill.mkv")),
        Some(("Possible Agents".to_owned(), vec![3], vec![4, 5], false)),
        "two episodes in one file"
    );
    assert_eq!(
        read("/downloads/Season 3/E02.Second.mkv").map(|r| (r.1, r.2)),
        Some((vec![3], vec![2])),
        "a season folder reads as upstream"
    );
    assert_eq!(
        read("/downloads/Possible.Agents.S01-S03.1080p-GROUP/E01.First.mkv").map(|r| r.3),
        Some(true),
        "several seasons' pack names no one season: read as before"
    );
}
