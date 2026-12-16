//! Upstream's `QualityParserFixture` and `ExtendedQualityParserRegex`.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::quality::{DetectionSource, Quality};
use denkeeper_parser::quality_parser::parse_quality;

fn expected_quality(method: &str) -> Option<Quality> {
    Some(match method {
        "should_parse_sdtv_quality" => Quality::SDTV,
        "should_parse_dvd_quality" => Quality::DVD,
        "should_parse_webdl480p_quality" => Quality::WEBDL_480P,
        "should_parse_bluray480p_quality" => Quality::BLURAY_480P,
        "should_parse_webrip480p_quality" => Quality::WEBRIP_480P,
        "should_parse_bluray576p_quality" => Quality::BLURAY_576P,
        "should_parse_hdtv720p_quality" => Quality::HDTV_720P,
        "should_parse_hdtv1080p_quality" => Quality::HDTV_1080P,
        "should_parse_hdtv2160p_quality" => Quality::HDTV_2160P,
        "should_parse_webdl720p_quality" => Quality::WEBDL_720P,
        "should_parse_webrip720p_quality" => Quality::WEBRIP_720P,
        "should_parse_webdl1080p_quality" => Quality::WEBDL_1080P,
        "should_parse_webrip1080p_quality" => Quality::WEBRIP_1080P,
        "should_parse_webdl2160p_quality" => Quality::WEBDL_2160P,
        "should_parse_webrip2160p_quality" => Quality::WEBRIP_2160P,
        "should_parse_bluray720p_quality" => Quality::BLURAY_720P,
        "should_parse_bluray1080p_quality" => Quality::BLURAY_1080P,
        "should_parse_bluray1080p_remux_quality" => Quality::BLURAY_1080P_REMUX,
        "should_parse_bluray2160p_quality" => Quality::BLURAY_2160P,
        "should_parse_bluray2160p_remux_quality" => Quality::BLURAY_2160P_REMUX,
        "should_parse_raw_quality" => Quality::RAWHD,
        "quality_parse" => Quality::UNKNOWN,
        _ => return None,
    })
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
    let result = parse_quality(title);
    if let Some(quality) = expected_quality(method) {
        let version = if case.bool(1) { 2 } else { 1 };
        return Some(
            expect_eq("quality", result.quality, quality)
                .and_then(|()| expect_eq("version", result.revision.version, version)),
        );
    }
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
        "should_be_able_to_parse_anime_version" | "should_parse_version_from_title" => {
            expect_eq("version", i64::from(result.revision.version), case.int(1))
        }
        "should_parse_reality_from_title" => {
            expect_eq("real", i64::from(result.revision.real), case.int(1))
        }
        _ => return None,
    })
}

#[test]
fn quality_parser_fixture() {
    run(
        &load(include_str!("../corpus/quality_parser_fixture.json")),
        &[],
        check,
    );
}

#[test]
fn extended_quality_parser_regex() {
    run(
        &load(include_str!("../corpus/extended_quality_parser_regex.json")),
        &[],
        check,
    );
}

/// Upstream's `parsing_our_own_quality_enum_name` (a `TestCaseSource`).
#[test]
fn parsing_our_own_quality_names() {
    for quality in [
        Quality::SDTV,
        Quality::DVD,
        Quality::WEBDL_480P,
        Quality::BLURAY_480P,
        Quality::BLURAY_576P,
        Quality::HDTV_720P,
        Quality::HDTV_1080P,
        Quality::HDTV_2160P,
        Quality::WEBDL_720P,
        Quality::WEBDL_1080P,
        Quality::WEBDL_2160P,
        Quality::BLURAY_720P,
        Quality::BLURAY_1080P,
        Quality::BLURAY_2160P,
        Quality::BLURAY_1080P_REMUX,
        Quality::BLURAY_2160P_REMUX,
    ] {
        let name = format!("My series S01E01 [{}]", quality.name);
        assert_eq!(parse_quality(&name).quality, quality, "{name}");
    }
}

/// Upstream's `should_parse_quality_from_other_source` (a `TestCaseSource`).
#[test]
fn quality_from_other_source() {
    for (text, quality) in [
        ("SD TV", Quality::SDTV),
        ("SD DVD", Quality::DVD),
        ("480p WEB-DL", Quality::WEBDL_480P),
        ("HD TV", Quality::HDTV_720P),
        ("1080p HD TV", Quality::HDTV_1080P),
        ("2160p HD TV", Quality::HDTV_2160P),
        ("720p WEB-DL", Quality::WEBDL_720P),
        ("1080p WEB-DL", Quality::WEBDL_1080P),
        ("2160p WEB-DL", Quality::WEBDL_2160P),
        ("720p BluRay", Quality::BLURAY_720P),
        ("1080p BluRay", Quality::BLURAY_1080P),
        ("2160p BluRay", Quality::BLURAY_2160P),
        ("1080p Remux", Quality::BLURAY_1080P_REMUX),
        ("2160p Remux", Quality::BLURAY_2160P_REMUX),
    ] {
        for separator in ['-', '.', ' ', '_'] {
            let title = format!(
                "My series S01E01 {}",
                text.replace(' ', &separator.to_string())
            );
            let result = parse_quality(&title);
            assert_eq!(result.quality, quality, "{title}");
            assert_eq!(result.revision.version, 1, "{title}");
        }
    }
}
