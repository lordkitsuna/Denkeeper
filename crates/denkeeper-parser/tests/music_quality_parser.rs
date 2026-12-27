//! Lidarr's `QualityParserFixture` (D177): a name, a file's audio
//! description and bitrate (and sample size) to a quality, upstream's
//! `ParseAndVerifyQuality`.
#![allow(clippy::unwrap_used)]

mod corpus;

use corpus::{Case, expect_eq, load, run};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_quality_parser::{Codec, parse_codec, parse_music_quality};
use denkeeper_parser::quality::DetectionSource;

/// The quality each `should_parse_*` method expects.
fn expected(method: &str) -> Option<MusicQuality> {
    type Q = MusicQuality;
    Some(match method {
        "should_parse_mp3_96_quality" => Q::MP3_096,
        "should_parse_mp3_128_quality" => Q::MP3_128,
        "should_parse_mp3_160_quality" => Q::MP3_160,
        "should_parse_mp3_192_quality" => Q::MP3_192,
        "should_parse_mp3_256_quality" => Q::MP3_256,
        "should_parse_mp3_320_quality" => Q::MP3_320,
        "should_parse_mp3_vbr_v0_quality" => Q::MP3_VBR,
        "should_parse_flac_quality" | "should_not_parse_opus_quality" => Q::FLAC,
        "should_parse_flac_24bit_quality" => Q::FLAC_24,
        "should_parse_wma_quality" => Q::WMA,
        "should_parse_wav_quality" => Q::WAV,
        "should_parse_alac_quality" => Q::ALAC,
        "should_parse_ape_quality" => Q::APE,
        "should_parse_wavpack_quality" => Q::WAVPACK,
        "should_parse_aac_256_quality" => Q::AAC_256,
        "should_parse_aac_320_quality" => Q::AAC_320,
        "should_parse_aac_vbr_quality" => Q::AAC_VBR,
        "should_parse_vorbis_q10_quality" => Q::VORBIS_Q10,
        "should_parse_vorbis_q9_quality" => Q::VORBIS_Q9,
        "should_parse_vorbis_q8_quality" => Q::VORBIS_Q8,
        "should_parse_vorbis_q7_quality" => Q::VORBIS_Q7,
        "should_parse_vorbis_q6_quality" => Q::VORBIS_Q6,
        "should_parse_vorbis_q5_quality" => Q::VORBIS_Q5,
        "should_not_parse_flac_quality" | "quality_parse" => Q::UNKNOWN,
        _ => return None,
    })
}

/// A case's `(title, desc, bitrate, sampleSize)`, with upstream's
/// defaults for the arguments a method doesn't take.
fn arguments(case: &Case) -> (&str, Option<&str>, i32, i32) {
    let int = |index: usize| {
        case.args
            .get(index)
            .and_then(serde_json::Value::as_i64)
            .map_or(0, |value| i32::try_from(value).unwrap())
    };
    let description = case.args.get(1).and_then(serde_json::Value::as_str);
    (case.str(0), description, int(2), int(3))
}

fn check(method: &str, case: &Case) -> Option<Result<(), String>> {
    let (title, description, bitrate, sample_size) = arguments(case);
    let result = parse_music_quality(title, description, bitrate, sample_size);
    if let Some(quality) = expected(method) {
        return Some(expect_eq("quality", result.quality, quality));
    }
    Some(match method {
        "should_not_parse_ape_quality" => {
            if result.quality == MusicQuality::APE {
                Err("parsed as APE".to_owned())
            } else {
                Ok(())
            }
        }
        "should_parse_quality_from_name" => expect_eq(
            "detection",
            result.quality_detection_source,
            DetectionSource::Name,
        ),
        "should_parse_quality_from_extension" => expect_eq(
            "detection",
            result.quality_detection_source,
            DetectionSource::Extension,
        ),
        "should_be_able_to_parse_repack" => {
            let result = parse_music_quality(title, None, 0, 0);
            expect_eq("is repack", result.revision.is_repack, case.bool(1)).and_then(|()| {
                expect_eq("version", i64::from(result.revision.version), case.int(2))
            })
        }
        _ => return None,
    })
}

#[test]
fn quality_parser_fixture() {
    run(
        &load(include_str!("../corpus/lidarr/quality_parser_fixture.json")),
        // Upstream marks the whole method `Ignore` ("Parser should look at
        // bitrate range for quality to determine level of VBR").
        &["should_parse_mp3_vbr_v2_quality"],
        check,
    );
}

/// Upstream's `parsing_our_own_quality_enum_name` (a `TestCaseSource`).
#[test]
fn own_quality_names() {
    type Q = MusicQuality;
    for quality in [
        Q::MP3_192,
        Q::MP3_VBR,
        Q::MP3_256,
        Q::MP3_320,
        Q::MP3_VBR_V2,
        Q::WAV,
        Q::WMA,
        Q::AAC_192,
        Q::AAC_256,
        Q::AAC_320,
        Q::AAC_VBR,
        Q::ALAC,
        Q::FLAC,
    ] {
        let name = format!("Some album [{}]", quality.name);
        assert_eq!(
            parse_music_quality(&name, None, 0, 0).quality,
            quality,
            "{name}"
        );
    }
}

/// Upstream's `should_parse_null_quality_description_as_unknown`.
#[test]
fn no_description_is_no_codec() {
    assert_eq!(parse_codec(""), Codec::Unknown);
}

/// DSD, Denkeeper's own quality (D191): by release name, by a file's
/// audio description, by extension.
#[test]
fn dsd_is_its_own_quality() {
    use denkeeper_parser::music_quality_parser::{is_music_extension, music_quality_for_extension};
    for name in [
        "Possible Band - First Light (2020) [DSD64]",
        "Possible Band - First Light (2020) DSD256",
        "Possible Band - First Light (2020) [DSF]",
        "Possible Band - First Light (2020) [DSD]",
    ] {
        assert_eq!(
            parse_music_quality(name, None, 0, 0).quality,
            MusicQuality::DSD,
            "{name}"
        );
    }
    let file = parse_music_quality("01 One.dsf", Some("DSD Audio"), 5644, 1);
    assert_eq!(file.quality, MusicQuality::DSD);
    assert_eq!(parse_codec("DSD Audio"), Codec::Dsd);
    assert_eq!(music_quality_for_extension(".DSF"), MusicQuality::DSD);
    assert_eq!(music_quality_for_extension(".dff"), MusicQuality::DSD);
    assert!(
        is_music_extension(".dsf") && is_music_extension(".dff"),
        "both DSD extensions are music, case ignored"
    );
    // A word that only starts alike is no codec.
    assert_ne!(
        parse_music_quality("Possible Band - DSDX (2020) [MP3-320]", None, 0, 0).quality,
        MusicQuality::DSD
    );
}
