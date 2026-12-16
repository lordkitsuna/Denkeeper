//! Upstream's episode fixtures: single, multi, season, daily, absolute,
//! anime metadata and version, and crap.
#![allow(clippy::unwrap_used)]

mod corpus;

use chrono::{Datelike, NaiveDate, TimeDelta, Utc};
use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::parsed_episode_info::ParsedEpisodeInfo;
use denkeeper_parser::quality_parser::parse_quality;
use denkeeper_parser::title_parser::{parse_path, parse_title};
use md5::{Digest, Md5};

type Check = Result<(), String>;

fn parsed(title: &str) -> Result<ParsedEpisodeInfo, String> {
    parse_title(title).ok_or_else(|| "didn't parse".to_owned())
}

fn ints(value: &serde_json::Value) -> Vec<i32> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|n| i32::try_from(n.as_i64().unwrap()).unwrap())
        .collect()
}

fn int(case: &Case, index: usize) -> i32 {
    i32::try_from(case.int(index)).unwrap()
}

fn all(checks: impl IntoIterator<Item = Check>) -> Check {
    checks
        .into_iter()
        .collect::<Result<Vec<()>, String>>()
        .map(|_| ())
}

/// Upstream's single-episode assertions.
fn single(case: &Case) -> Result<ParsedEpisodeInfo, String> {
    let result = parsed(case.str(0))?;
    all([
        expect_eq("episode count", result.episode_numbers.len(), 1),
        expect_eq("seasons", result.season_numbers.clone(), vec![int(case, 2)]),
        expect_eq(
            "episode",
            result.episode_numbers.first().copied(),
            Some(int(case, 3)),
        ),
        expect_eq("series title", result.series_title.as_str(), case.str(1)),
        expect_eq("absolute", result.absolute_episode_numbers.len(), 0),
        expect_eq("full season", result.full_season, false),
    ])?;
    Ok(result)
}

fn season_pack(case: &Case) -> Result<ParsedEpisodeInfo, String> {
    let result = parsed(case.str(0))?;
    all([
        expect_eq("seasons", result.season_numbers.clone(), vec![int(case, 2)]),
        expect_eq("series title", result.series_title.as_str(), case.str(1)),
        expect_eq("episodes", result.episode_numbers.len(), 0),
        expect_eq("absolute", result.absolute_episode_numbers.len(), 0),
    ])?;
    Ok(result)
}

fn air_date(case: &Case, from: usize) -> String {
    NaiveDate::from_ymd_opt(
        int(case, from),
        u32::try_from(case.int(from + 1)).unwrap(),
        u32::try_from(case.int(from + 2)).unwrap(),
    )
    .unwrap()
    .format("%Y-%m-%d")
    .to_string()
}

fn daily(case: &Case) -> Result<ParsedEpisodeInfo, String> {
    let result = parsed(case.str(0))?;
    all([
        expect_eq("series title", result.series_title.as_str(), case.str(1)),
        expect_eq("air date", result.air_date.clone(), Some(air_date(case, 2))),
        expect_eq("episodes", result.episode_numbers.len(), 0),
        expect_eq("absolute", result.absolute_episode_numbers.len(), 0),
        expect_eq("full season", result.full_season, false),
    ])?;
    Ok(result)
}

/// Upstream's `string.Expand(new { year, month, day })`.
fn expand(template: &str, year: i32, month: &str, day: &str) -> String {
    template
        .replace("{year}", &year.to_string())
        .replace("{month}", month)
        .replace("{day}", day)
}

fn check(method: &str, case: &Case) -> Option<Check> {
    Some(match method {
        "should_parse_single_episode" | "should_parse_japanese_variety_show_format" => {
            single(case).map(|_| ())
        }
        "should_parse_decimal_number_as_special" => {
            single(case).and_then(|r| expect_eq("special", r.special, true))
        }
        "should_parse_split_episode" => {
            single(case).and_then(|r| expect_eq("split", r.is_split_episode, true))
        }
        "should_parse_multiple_episodes" => parsed(case.str(0)).and_then(|r| {
            let mut episodes = r.episode_numbers.clone();
            let mut wanted = ints(&case.args[3]);
            episodes.sort_unstable();
            wanted.sort_unstable();
            all([
                expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 2)]),
                expect_eq("episodes", episodes, wanted),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                expect_eq("full season", r.full_season, false),
            ])
        }),
        "should_parse_full_season_release" => {
            season_pack(case).and_then(|r| expect_eq("full season", r.full_season, true))
        }
        "should_parse_season_extras" | "should_parse_season_subpack" => {
            season_pack(case).and_then(|r| {
                all([
                    expect_eq("full season", r.full_season, true),
                    expect_eq("extra", r.is_season_extra, true),
                ])
            })
        }
        "should_parse_partial_season_release" => season_pack(case).and_then(|r| {
            all([
                expect_eq("full season", r.full_season, false),
                expect_eq("partial", r.is_partial_season, true),
                expect_eq("part", r.season_part, int(case, 3)),
            ])
        }),
        "should_parse_multi_season_release" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("episodes", r.episode_numbers.len(), 0),
                expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                expect_eq("full season", r.full_season, true),
                expect_eq("partial", r.is_partial_season, false),
                expect_eq("multi season", r.is_multi_season(), true),
                expect_eq("seasons", r.season_numbers, ints(&case.args[2])),
            ])
        }),
        "should_not_be_multi_season_for_a_single_season_release" => {
            parsed(case.str(0)).and_then(|r| {
                all([
                    expect_eq("multi season", r.is_multi_season(), false),
                    expect_eq("seasons", r.season_numbers, vec![int(case, 1)]),
                ])
            })
        }
        "should_parse_daily_episode" | "should_parse_daily_episode_using_short_month_format" => {
            daily(case).map(|_| ())
        }
        "should_parse_daily_episode_with_multiple_parts" => {
            daily(case).and_then(|r| expect_eq("part", r.daily_part, Some(int(case, 5))))
        }
        "should_not_accept_ancient_daily_series" => expect_eq(
            "parsed",
            parse_title(&expand(case.str(0), 1950, "10", "14")).is_some(),
            false,
        ),
        "should_accept_dates_within_future_limit" => {
            let date = Utc::now().date_naive() + TimeDelta::days(2);
            let title = expand(
                case.str(0),
                date.year(),
                &format!("{:02}", date.month()),
                &format!("{:02}", date.day()),
            );
            parsed(&title).and_then(|r| {
                expect_eq(
                    "air date",
                    r.air_date,
                    Some(date.format("%Y-%m-%d").to_string()),
                )
            })
        }
        "should_parse_episodes_released_before_their_air_date"
        | "should_not_parse_dates_beyond_future_limit" => {
            let date = Utc::now().date_naive() + TimeDelta::days(case.int(0));
            let title = format!(
                "A.Talk.Show.{}.1080p.WEB-DL.H264-Sonarr",
                date.format("%Y.%m.%d")
            );
            if method == "should_not_parse_dates_beyond_future_limit" {
                expect_eq("parsed", parse_title(&title).is_some(), false)
            } else {
                parsed(&title).and_then(|r| {
                    expect_eq(
                        "air date",
                        r.air_date,
                        Some(date.format("%Y-%m-%d").to_string()),
                    )
                })
            }
        }
        "should_not_parse_ambiguous_daily_episode"
        | "should_not_parse_crap"
        | "should_not_parse_file_name_without_proper_spacing"
        | "should_not_parse_invalid_release_name"
        | "should_not_parse_special_with_part_number" => expect_eq(
            "parsed",
            parse_title(case.str(0)).map(|r| r.to_string()),
            None,
        ),
        "should_parse_unknown_formats_without_error" => parsed(case.str(0)).map(|_| ()),
        "should_parse_absolute_numbers" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq(
                    "absolute",
                    r.absolute_episode_numbers.clone(),
                    vec![int(case, 2)],
                ),
                expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 3)]),
                // SingleOrDefault: 0 for none.
                expect_eq(
                    "episode",
                    r.episode_numbers.first().copied().unwrap_or(0),
                    int(case, 4),
                ),
                expect_eq("episode count", r.episode_numbers.len() <= 1, true),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("full season", r.full_season, false),
            ])
        }),
        "should_parse_absolute_specials" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq(
                    "absolute",
                    r.absolute_episode_numbers.clone(),
                    vec![int(case, 2)],
                ),
                expect_eq("seasons", r.season_numbers.clone(), vec![0]),
                expect_eq(
                    "episode",
                    r.episode_numbers.first().copied().unwrap_or(0),
                    0,
                ),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("full season", r.full_season, false),
                expect_eq("special", r.special, true),
            ])
        }),
        "should_parse_absolute_specials_without_absolute_number" => {
            parsed(case.str(0)).and_then(|r| {
                all([
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("seasons", r.season_numbers.clone(), vec![0]),
                    expect_eq("episodes", r.episode_numbers.len(), 0),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq("full season", r.full_season, false),
                    expect_eq("special", r.special, true),
                ])
            })
        }
        "should_parse_multi_episode_absolute_numbers" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq(
                    "absolute",
                    r.absolute_episode_numbers.clone(),
                    (int(case, 2)..=int(case, 3)).collect(),
                ),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("full season", r.full_season, false),
            ])
        }),
        "should_parse_anime_season_packs" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("full season", r.full_season, true),
                expect_eq("seasons", r.season_numbers, vec![int(case, 2)]),
            ])
        }),
        "should_handle_anime_recap_numbering" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("series title", r.series_title.as_str(), case.str(1)),
                expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                expect_eq(
                    "special absolute",
                    r.special_absolute_episode_numbers.clone(),
                    vec![case.args[2].as_f64().unwrap()],
                ),
                expect_eq("full season", r.full_season, false),
            ])
        }),
        "should_handle_ambiguously_named_anime_files_in_batch_release" => {
            let path = format!("/C/Test/{}/{}", case.str(0), case.str(1));
            parse_path(&path)
                .ok_or_else(|| "didn't parse".to_owned())
                .and_then(|r| {
                    all([
                        expect_eq(
                            "absolute",
                            r.absolute_episode_numbers.clone(),
                            vec![int(case, 3)],
                        ),
                        expect_eq("seasons", r.season_numbers.clone(), vec![0]),
                        expect_eq("episodes", r.episode_numbers.len(), 0),
                        expect_eq("series title", r.series_title.as_str(), case.str(2)),
                        expect_eq("full season", r.full_season, false),
                    ])
                })
        }
        "should_parse_absolute_followed_by_standard_as_standard" => {
            parsed(case.str(0)).and_then(|r| {
                all([
                    expect_eq("episodes", r.episode_numbers.clone(), vec![int(case, 4)]),
                    expect_eq("seasons", r.season_numbers.clone(), vec![int(case, 3)]),
                    expect_eq("series title", r.series_title.as_str(), case.str(1)),
                    expect_eq(
                        "special absolute",
                        r.special_absolute_episode_numbers.clone(),
                        vec![case.args[2].as_f64().unwrap()],
                    ),
                    expect_eq("absolute", r.absolute_episode_numbers.len(), 0),
                    expect_eq("full season", r.full_season, false),
                ])
            })
        }
        "should_parse_releasegroup_and_hash" => parsed(case.str(0)).and_then(|r| {
            all([
                expect_eq("group", r.release_group.as_deref(), case.args[1].as_str()),
                expect_eq("hash", r.release_hash.as_deref(), case.args[2].as_str()),
            ])
        }),
        "should_parse_release_hashes_with_10b_or_8b" => parsed(case.str(0))
            .and_then(|r| expect_eq("hash", r.release_hash.as_deref(), case.args[1].as_str())),
        "should_be_able_to_parse_repack" => expect_eq(
            "version",
            i64::from(parse_quality(case.str(0)).revision.version),
            case.int(1),
        ),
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
                if parse_title(&text).is_some() {
                    parsed_any.push(text);
                }
            }
            expect_eq(
                "random strings that parsed",
                parsed_any,
                Vec::<String>::new(),
            )
        }
        _ => return None,
    })
}

#[test]
fn single_episode_parser_fixture() {
    run(
        &load(include_str!("../corpus/single_episode_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn multi_episode_parser_fixture() {
    run(
        &load(include_str!("../corpus/multi_episode_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn season_parser_fixture() {
    run(
        &load(include_str!("../corpus/season_parser_fixture.json")),
        &[],
        check,
    );
    assert!(
        parse_title("Season 3").is_none(),
        "should_not_parse_season_folders"
    );
}

#[test]
fn daily_episode_parser_fixture() {
    run(
        &load(include_str!("../corpus/daily_episode_parser_fixture.json")),
        &[],
        check,
    );
    let result = parse_title("A.Late.Talk.Show.2010.10.11.Johnny.Knoxville.iTouch-MW").unwrap();
    assert_eq!(
        result.season_numbers,
        vec![0],
        "should_parse_daily_episode_into_season_zero"
    );
}

#[test]
fn absolute_episode_number_parser_fixture() {
    run(
        &load(include_str!(
            "../corpus/absolute_episode_number_parser_fixture.json"
        )),
        &[],
        check,
    );
}

#[test]
fn anime_metadata_parser_fixture() {
    run(
        &load(include_str!("../corpus/anime_metadata_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn anime_version_fixture() {
    run(
        &load(include_str!("../corpus/anime_version_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn crap_parser_fixture() {
    run(
        &load(include_str!("../corpus/crap_parser_fixture.json")),
        &[],
        check,
    );
}

/// Upstream's `should_not_parse_md5`: 100 chained MD5 hashes, uppercase hex.
#[test]
fn md5_hashes_dont_parse() {
    let mut text = "CRAPPY TEST SEED".to_owned();
    for _ in 0..100 {
        let digest = Md5::digest(text.as_bytes());
        text = digest.iter().map(|byte| format!("{byte:02X}")).collect();
        assert!(parse_title(&text).is_none(), "{text} parsed");
    }
}
