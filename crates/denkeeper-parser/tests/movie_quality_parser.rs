//! Radarr's `QualityParserFixture` and `ExtendedQualityParserRegex`
//! (D106): its cases check a quality's source, resolution and modifier,
//! not the quality itself, as upstream's `ParseAndVerifyQuality` does.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::movie_quality::{Modifier, MovieQualitySource};
use denkeeper_parser::movie_quality_parser::parse_movie_quality;
use denkeeper_parser::quality::DetectionSource;

/// Source, resolution (0: not checked) and modifier (`None`: not checked).
fn expected(method: &str) -> Option<(MovieQualitySource, i32, Option<Modifier>)> {
    use MovieQualitySource as S;
    Some(match method {
        "should_parse_ts" => (S::Telesync, 720, None),
        "should_parse_cam" => (S::Cam, 0, None),
        "should_parse_sdtv_quality" => (S::Tv, 480, None),
        "should_parse_dvd_quality" => (S::Dvd, 0, None),
        "should_parse_dvdr_quality" => (S::Dvd, 480, Some(Modifier::Remux)),
        "should_parse_webdl480p_quality" => (S::Webdl, 480, None),
        "should_parse_webrip480p_quality" => (S::Webrip, 480, None),
        "should_parse_bluray480p_quality" => (S::Bluray, 480, None),
        "should_parse_hdtv720p_quality" => (S::Tv, 720, None),
        "should_parse_hdtv1080p_quality" => (S::Tv, 1080, None),
        "should_parse_hdtv2160p_quality" => (S::Tv, 2160, None),
        "should_parse_webdl720p_quality" => (S::Webdl, 720, None),
        "should_parse_webrip720p_quality" => (S::Webrip, 720, None),
        "should_parse_webdl1080p_quality" => (S::Webdl, 1080, None),
        "should_parse_webrip1080p_quality" => (S::Webrip, 1080, None),
        "should_parse_webdl2160p_quality" => (S::Webdl, 2160, None),
        "should_parse_webrip2160p_quality" => (S::Webrip, 2160, None),
        "should_parse_bluray720p_quality" | "should_parse_remux720p_as_bluray720p_quality" => {
            (S::Bluray, 720, None)
        }
        "should_parse_bluray1080p_quality" => (S::Bluray, 1080, None),
        "should_parse_bluray2160p_quality" => (S::Bluray, 2160, None),
        "should_parse_bluray576p_quality" => (S::Bluray, 576, None),
        "should_parse_remux1080p_quality" => (S::Bluray, 1080, Some(Modifier::Remux)),
        "should_parse_remux2160p_quality" => (S::Bluray, 2160, Some(Modifier::Remux)),
        "should_parse_brdisk_1080p_quality" => (S::Bluray, 1080, Some(Modifier::Brdisk)),
        "should_parse_raw_quality" => (S::Tv, 1080, Some(Modifier::Rawhd)),
        "quality_parse" => (S::Unknown, 0, None),
        _ => return None,
    })
}

/// Upstream's `ParseAndVerifyQuality`.
fn verify(
    title: &str,
    source: MovieQualitySource,
    proper: bool,
    resolution: i32,
    modifier: Option<Modifier>,
) -> Result<(), String> {
    let result = parse_movie_quality(title);
    if resolution != 0 {
        expect_eq("resolution", result.quality.resolution, resolution)?;
    }
    expect_eq("source", result.quality.source, source)?;
    if let Some(modifier) = modifier {
        expect_eq("modifier", result.quality.modifier, modifier)?;
    }
    expect_eq(
        "version",
        result.revision.version,
        if proper { 2 } else { 1 },
    )
}

fn sources(method: &str) -> Option<(DetectionSource, DetectionSource)> {
    use DetectionSource::{Extension, Name, Unknown};
    Some(match method {
        "should_parse_full_quality_from_name" => (Name, Name),
        "should_parse_resolution_from_name" => (Unknown, Name),
        "should_parse_source_from_name" => (Name, Unknown),
        "should_parse_quality_from_extension" => (Extension, Extension),
        "should_parse_resolution_from_name_and_source_from_extension" => (Extension, Name),
        _ => return None,
    })
}

fn check(method: &str, case: &Case) -> Option<Result<(), String>> {
    let title = case.str(0);
    if let Some((source, resolution, modifier)) = expected(method) {
        // Some methods take no `proper` argument: never proper.
        let proper = case.args.len() > 1 && case.bool(1);
        return Some(verify(title, source, proper, resolution, modifier));
    }
    let result = parse_movie_quality(title);
    if let Some((source, resolution)) = sources(method) {
        return Some(
            expect_eq("source detection", result.source_detection_source, source).and_then(|()| {
                expect_eq(
                    "resolution detection",
                    result.resolution_detection_source,
                    resolution,
                )
            }),
        );
    }
    Some(match method {
        "should_be_able_to_parse_repack" => {
            expect_eq("is repack", result.revision.is_repack, case.bool(1)).and_then(|()| {
                expect_eq("version", i64::from(result.revision.version), case.int(2))
            })
        }
        "should_parse_version_from_title" => {
            expect_eq("version", i64::from(result.revision.version), case.int(1))
        }
        "should_parse_reality_from_title" => {
            expect_eq("real", i64::from(result.revision.real), case.int(1))
        }
        "should_parse_ultrahd_from_title" => {
            expect_eq("resolution", result.quality.resolution, 2160)
        }
        _ => return None,
    })
}

#[test]
fn quality_parser_fixture() {
    run(
        &load(include_str!("../corpus/radarr/quality_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn extended_quality_parser_regex() {
    run(
        &load(include_str!(
            "../corpus/radarr/extended_quality_parser_regex.json"
        )),
        &[],
        check,
    );
}

/// Upstream's `should_parse_quality_from_other_source` (a `TestCaseSource`).
#[test]
fn quality_from_other_source() {
    use MovieQualitySource as S;
    for (text, source, resolution, modifier) in [
        ("SD TV", S::Tv, 480, None),
        ("SD DVD", S::Dvd, 0, None),
        ("480p WEB-DL", S::Webdl, 480, None),
        ("HD TV", S::Tv, 720, None),
        ("1080p HD TV", S::Tv, 1080, None),
        ("2160p HD TV", S::Tv, 2160, None),
        ("720p WEB-DL", S::Webdl, 720, None),
        ("1080p WEB-DL", S::Webdl, 1080, None),
        ("2160p WEB-DL", S::Webdl, 2160, None),
        ("720p BluRay", S::Bluray, 720, None),
        ("1080p BluRay", S::Bluray, 1080, None),
        ("2160p BluRay", S::Bluray, 2160, None),
        ("1080p Remux", S::Bluray, 1080, Some(Modifier::Remux)),
        ("2160p Remux", S::Bluray, 2160, Some(Modifier::Remux)),
    ] {
        for separator in ['-', '.', ' ', '_'] {
            let title = format!(
                "My series S01E01 {}",
                text.replace(' ', &separator.to_string())
            );
            if let Err(message) = verify(&title, source, false, resolution, modifier) {
                panic!("{title}: {message}");
            }
        }
    }
}
