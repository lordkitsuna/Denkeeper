//! Quality from a release or file name: upstream's `QualityParser` and
//! `MediaFileExtensions`, ported from Sonarr (GPLv3, Copyright Team Sonarr).
//! The order of checks is upstream's and decides ties, so it is kept as is.

use std::sync::LazyLock;

use crate::quality::{DetectionSource, Quality, QualityModel, QualitySource, Revision};
use crate::text::{get_path_extension, path_extension};
use crate::upstream_regex::{Options, UpstreamRegex};

const IGNORE_CASE: Options = Options::IGNORE_CASE;

macro_rules! pattern {
    ($name:ident, $pattern:expr, $options:expr) => {
        static $name: LazyLock<UpstreamRegex> =
            LazyLock::new(|| UpstreamRegex::fixed($pattern, $options));
    };
}

pattern!(
    SOURCE,
    r"\b(?:
        (?<bluray>BluRay|Blu-Ray|HD-?DVD|BDMux|BD(?!$))|
        (?<webdl>WEB[-_. ]DL(?:mux)?|WEBDL|AmazonHD|AmazonSD|iTunesHD|MaxdomeHD|NetflixU?HD|WebHD|HBOMaxHD|DisneyHD|[. ]WEB[. ](?:[xh][ .]?26[456]|AVC|HEVC|EAC3|DDP?[ .]?5[. ]1)|[. ](?-i:WEB)$|(?:720|1080|2160)p[-. ]WEB[-. ]|[-. ]WEB[-. ](?:720|1080|2160)p|\b\s\/\sWEB\s\/\s\b|(?:AMZN|ATVP|DP|NF)[. -]WEB[. -](?!Rip))|
        (?<webrip>WebRip|Web-Rip|WEBMux)|
        (?<hdtv>HDTV)|
        (?<bdrip>BDRip|BDLight)|
        (?<brrip>BRRip)|
        (?<dvd>DVD|DVDRip|NTSC|PAL|xvidvd)|
        (?<dsr>WS[-_. ]DSR|DSR)|
        (?<pdtv>PDTV)|
        (?<sdtv>SDTV)|
        (?<tvrip>TVRip)
        )(?:\b|$|[ .])",
    Options {
        ignore_case: true,
        ignore_pattern_whitespace: true
    }
);
pattern!(RAW_HD, r"\b(?<rawhd>RawHD|Raw[-_. ]HD)\b", IGNORE_CASE);
pattern!(MPEG2, r"\b(?<mpeg2>MPEG[-_. ]?2)\b", Options::NONE);
pattern!(PROPER, r"\b(?<proper>proper)\b", IGNORE_CASE);
pattern!(REPACK, r"\b(?<repack>repack\d?|rerip\d?)\b", IGNORE_CASE);
pattern!(
    VERSION,
    r"\d[-._ ]?v(?<version>\d)[-._ ]|\[v(?<version>\d)\]|repack(?<version>\d)|rerip(?<version>\d)|(?:480|576|720|1080|2160)p[._ ]v(?<version>\d)",
    IGNORE_CASE
);
pattern!(REAL, r"\b(?<real>REAL)\b", Options::NONE);
pattern!(
    RESOLUTION,
    r"\b(?:(?<R360p>360p)|(?<R480p>480p|480i|640x480|848x480)|(?<R540p>540p)|(?<R576p>576p)|(?<R720p>720p|1280x720|960p)|(?<R1080p>1080p|1920x1080|1440p|FHD|1080i|4kto1080p)|(?<R2160p>2160p|3840x2160|4k[-_. ](?:UHD|HEVC|BD|H26[56])|(?:UHD|HEVC|BD|H26[56])[-_. ]4k))\b",
    IGNORE_CASE
);
pattern!(
    ALTERNATIVE_RESOLUTION,
    r"\b(?<R2160p>UHD)\b|(?<R2160p>\[4K\])",
    IGNORE_CASE
);
pattern!(
    CODEC,
    r"\b(?:(?<x264>x264)|(?<h264>h264)|(?<xvidhd>XvidHD)|(?<xvid>Xvid)|(?<divx>divx))\b",
    IGNORE_CASE
);
pattern!(
    OTHER_SOURCE,
    r"(?<hdtv>HD[-_. ]TV)|(?<sdtv>SD[-_. ]TV)",
    IGNORE_CASE
);
pattern!(
    ANIME_BLURAY,
    r"bd(?:720|1080|2160)|(?<=[-_. (\[])bd(?=[-_. )\]])",
    IGNORE_CASE
);
pattern!(ANIME_WEB_DL, r"\[WEB\]|[\[\(]WEB[ .]", IGNORE_CASE);
pattern!(HIGH_DEF_PDTV, r"hr[-_. ]ws", IGNORE_CASE);
pattern!(
    REMUX,
    r"(?:[_. ]|\d{4}p-|\bHybrid-)(?<remux>(?:(BD|UHD)[-_. ]?)?Remux)\b|(?<remux>(?:(BD|UHD)[-_. ]?)?Remux[_. ]\d{4}p)",
    IGNORE_CASE
);

/// Upstream's `Resolution` (lines).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    R360p,
    R480p,
    R540p,
    R576p,
    R720p,
    R1080p,
    R2160p,
    Unknown,
}

/// Quality from a release or file name, falling back to the file
/// extension (upstream's `QualityParser.ParseQuality`).
#[must_use]
pub fn parse_quality(name: &str) -> QualityModel {
    if name.trim().is_empty() {
        return QualityModel::default();
    }
    let name = name.trim();
    let mut result = parse_quality_name(name);
    if result.quality == Quality::UNKNOWN && !name.contains('\0') {
        result.quality = quality_for_extension(&path_extension(name));
        result.source_detection_source = DetectionSource::Extension;
        result.resolution_detection_source = DetectionSource::Extension;
    }
    result
}

/// Quality from the name alone (upstream's `ParseQualityName`).
#[must_use]
pub fn parse_quality_name(name: &str) -> QualityModel {
    let normalized = name.replace('_', " ");
    let normalized = normalized.trim();
    let mut result = parse_modifiers(name, normalized);

    if RAW_HD.is_match(normalized) {
        result.source_detection_source = DetectionSource::Name;
        result.resolution_detection_source = DetectionSource::Name;
        result.quality = Quality::RAWHD;
        return result;
    }

    let source = SOURCE.captures_all(normalized).pop();
    let resolution = parse_resolution(normalized);
    let codec = CODEC.captures(normalized);
    let codec_is = |name: &str| codec.as_ref().is_some_and(|codec| codec.success(name));
    let remux = REMUX.is_match(normalized);
    let contains_ci = |needle: &str| normalized.to_lowercase().contains(&needle.to_lowercase());

    if resolution != Resolution::Unknown {
        result.resolution_detection_source = DetectionSource::Name;
    }

    if let Some(source) = &source {
        result.source_detection_source = DetectionSource::Name;
        if source.success("bluray") {
            if codec_is("xvid") || codec_is("divx") {
                return with(result, Quality::BLURAY_480P);
            }
            return with(
                result,
                match resolution {
                    Resolution::R2160p if remux => Quality::BLURAY_2160P_REMUX,
                    Resolution::R2160p => Quality::BLURAY_2160P,
                    Resolution::R1080p if remux => Quality::BLURAY_1080P_REMUX,
                    Resolution::R1080p => Quality::BLURAY_1080P,
                    Resolution::R576p => Quality::BLURAY_576P,
                    Resolution::R360p | Resolution::R480p | Resolution::R540p => {
                        Quality::BLURAY_480P
                    }
                    // A remux without a resolution is 1080p; a 720p remux stays 720p Bluray.
                    _ if remux && resolution != Resolution::R720p => Quality::BLURAY_1080P_REMUX,
                    _ => Quality::BLURAY_720P,
                },
            );
        }
        if source.success("webdl") {
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Quality::WEBDL_2160P,
                    Resolution::R1080p => Quality::WEBDL_1080P,
                    Resolution::R720p => Quality::WEBDL_720P,
                    _ if name.contains("[WEBDL]") => Quality::WEBDL_720P,
                    _ => Quality::WEBDL_480P,
                },
            );
        }
        if source.success("webrip") {
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Quality::WEBRIP_2160P,
                    Resolution::R1080p => Quality::WEBRIP_1080P,
                    Resolution::R720p => Quality::WEBRIP_720P,
                    _ => Quality::WEBRIP_480P,
                },
            );
        }
        if source.success("hdtv") {
            if MPEG2.is_match(normalized) {
                return with(result, Quality::RAWHD);
            }
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Quality::HDTV_2160P,
                    Resolution::R1080p => Quality::HDTV_1080P,
                    Resolution::R720p => Quality::HDTV_720P,
                    _ if name.contains("[HDTV]") => Quality::HDTV_720P,
                    _ => Quality::SDTV,
                },
            );
        }
        if source.success("bdrip") || source.success("brrip") {
            return with(
                result,
                match resolution {
                    Resolution::R720p => Quality::BLURAY_720P,
                    Resolution::R1080p => Quality::BLURAY_1080P,
                    Resolution::R2160p => Quality::BLURAY_2160P,
                    _ => Quality::BLURAY_480P,
                },
            );
        }
        if source.success("dvd") {
            return with(result, Quality::DVD);
        }
        if source.success("pdtv")
            || source.success("sdtv")
            || source.success("dsr")
            || source.success("tvrip")
        {
            if resolution == Resolution::R1080p || contains_ci("1080p") {
                return with(result, Quality::HDTV_1080P);
            }
            if resolution == Resolution::R720p || contains_ci("720p") {
                return with(result, Quality::HDTV_720P);
            }
            if HIGH_DEF_PDTV.is_match(normalized) {
                result.resolution_detection_source = DetectionSource::Name;
                result.quality = Quality::HDTV_720P;
                return result;
            }
            return with(result, Quality::SDTV);
        }
    }

    if source.is_none() && remux && resolution != Resolution::Unknown {
        result.source_detection_source = DetectionSource::Unknown;
        match resolution {
            Resolution::R480p => return with(result, Quality::BLURAY_480P),
            Resolution::R720p => return with(result, Quality::BLURAY_720P),
            Resolution::R2160p => return with(result, Quality::BLURAY_2160P_REMUX),
            Resolution::R1080p => return with(result, Quality::BLURAY_1080P_REMUX),
            _ => {}
        }
    }

    // Anime Bluray and WEB tags.
    let sd = matches!(
        resolution,
        Resolution::R360p | Resolution::R480p | Resolution::R540p | Resolution::R576p
    );
    if ANIME_BLURAY.is_match(normalized) {
        result.source_detection_source = DetectionSource::Name;
        let (quality, by_name) = if sd || contains_ci("480p") {
            (Quality::DVD, true)
        } else if resolution == Resolution::R1080p || contains_ci("1080p") {
            (
                if remux {
                    Quality::BLURAY_1080P_REMUX
                } else {
                    Quality::BLURAY_1080P
                },
                true,
            )
        } else if resolution == Resolution::R2160p || contains_ci("2160p") {
            (
                if remux {
                    Quality::BLURAY_2160P_REMUX
                } else {
                    Quality::BLURAY_2160P
                },
                true,
            )
        } else if remux && resolution != Resolution::R720p {
            (Quality::BLURAY_1080P_REMUX, false)
        } else {
            (Quality::BLURAY_720P, false)
        };
        if by_name {
            result.resolution_detection_source = DetectionSource::Name;
        }
        result.quality = quality;
        return result;
    }
    if ANIME_WEB_DL.is_match(normalized) {
        result.source_detection_source = DetectionSource::Name;
        let (quality, by_name) = if sd || contains_ci("480p") {
            (Quality::WEBDL_480P, true)
        } else if resolution == Resolution::R1080p || contains_ci("1080p") {
            (Quality::WEBDL_1080P, true)
        } else if resolution == Resolution::R2160p || contains_ci("2160p") {
            (Quality::WEBDL_2160P, true)
        } else {
            (Quality::WEBDL_720P, false)
        };
        if by_name {
            result.resolution_detection_source = DetectionSource::Name;
        }
        result.quality = quality;
        return result;
    }

    if resolution != Resolution::Unknown {
        let mut source = QualitySource::Unknown;
        if remux {
            result.source_detection_source = DetectionSource::Name;
            source = QualitySource::BlurayRaw;
        } else {
            let by_extension = quality_for_extension(&get_path_extension(name));
            if by_extension != Quality::UNKNOWN {
                result.source_detection_source = DetectionSource::Extension;
                source = by_extension.source;
            }
        }
        let pick = |fallback: Quality, lines: i32| {
            if source == QualitySource::Unknown {
                fallback
            } else {
                Quality::find_by_source_and_resolution(source, lines)
            }
        };
        let quality = match resolution {
            Resolution::R2160p => Some(pick(Quality::HDTV_2160P, 2160)),
            Resolution::R1080p => Some(pick(Quality::HDTV_1080P, 1080)),
            Resolution::R720p => Some(pick(Quality::HDTV_720P, 720)),
            Resolution::R360p | Resolution::R480p | Resolution::R540p | Resolution::R576p => {
                Some(pick(Quality::SDTV, 480))
            }
            Resolution::Unknown => None,
        };
        if let Some(quality) = quality {
            result.resolution_detection_source = DetectionSource::Name;
            result.quality = quality;
            return result;
        }
    }

    if codec_is("x264") {
        return with(result, Quality::SDTV);
    }

    if normalized.contains("848x480") {
        result.resolution_detection_source = DetectionSource::Name;
        if normalized.contains("dvd") {
            result.source_detection_source = DetectionSource::Name;
            result.quality = Quality::DVD;
        } else if contains_ci("bluray") {
            result.source_detection_source = DetectionSource::Name;
            result.quality = Quality::BLURAY_480P;
        } else {
            result.quality = Quality::SDTV;
        }
        return result;
    }
    for (size, bluray, other) in [
        ("1280x720", Quality::BLURAY_720P, Quality::HDTV_720P),
        ("1920x1080", Quality::BLURAY_1080P, Quality::HDTV_1080P),
    ] {
        if contains_ci(size) {
            result.resolution_detection_source = DetectionSource::Name;
            if contains_ci("bluray") {
                result.source_detection_source = DetectionSource::Name;
                result.quality = bluray;
            } else {
                result.quality = other;
            }
            return result;
        }
    }
    for (tag, quality) in [
        ("bluray720p", Quality::BLURAY_720P),
        ("bluray1080p", Quality::BLURAY_1080P),
        ("bluray2160p", Quality::BLURAY_2160P),
    ] {
        if contains_ci(tag) {
            result.source_detection_source = DetectionSource::Name;
            result.resolution_detection_source = DetectionSource::Name;
            result.quality = quality;
            return result;
        }
    }

    if let Some(found) = OTHER_SOURCE.captures(normalized) {
        let quality = if found.success("sdtv") {
            Quality::SDTV
        } else if found.success("hdtv") {
            Quality::HDTV_720P
        } else {
            Quality::UNKNOWN
        };
        if quality != Quality::UNKNOWN {
            result.source_detection_source = DetectionSource::Name;
            result.quality = quality;
        }
    }
    result
}

/// `result` with `quality`, as upstream sets it and returns.
fn with(result: QualityModel, quality: Quality) -> QualityModel {
    QualityModel { quality, ..result }
}

fn parse_resolution(name: &str) -> Resolution {
    resolution_from(name, &RESOLUTION, &ALTERNATIVE_RESOLUTION)
}

/// Upstream's `ParseResolution` over a library's own patterns (Sonarr's
/// and Radarr's differ): the first `R...` group of `pattern` that
/// matched, else 2160p when `alternative` finds `UHD` or `[4K]`.
pub(crate) fn resolution_from(
    name: &str,
    pattern: &UpstreamRegex,
    alternative: &UpstreamRegex,
) -> Resolution {
    if let Some(found) = &pattern.captures(name) {
        for (group, resolution) in [
            ("R360p", Resolution::R360p),
            ("R480p", Resolution::R480p),
            ("R540p", Resolution::R540p),
            ("R576p", Resolution::R576p),
            ("R720p", Resolution::R720p),
            ("R1080p", Resolution::R1080p),
            ("R2160p", Resolution::R2160p),
        ] {
            if found.success(group) {
                return resolution;
            }
        }
    }
    if alternative
        .captures(name)
        .is_some_and(|alternative| alternative.success("R2160p"))
    {
        return Resolution::R2160p;
    }
    Resolution::Unknown
}

/// Version, proper, repack and `REAL` (upstream's `ParseQualityModifiers`).
fn parse_modifiers(name: &str, normalized: &str) -> QualityModel {
    let mut result = QualityModel::default();
    let patterns = RevisionPatterns {
        version: &VERSION,
        proper: &PROPER,
        repack: &REPACK,
        real: &REAL,
    };
    if let Some(revision) = revision_from(name, normalized, &patterns) {
        result.revision = revision;
        result.revision_detection_source = DetectionSource::Name;
    }
    result
}

/// The patterns upstream's `ParseQualityModifiers` reads, a library's
/// own (Lidarr's `VERSION` skips `MP3`, Sonarr's reads `720p.v2`).
pub(crate) struct RevisionPatterns<'a> {
    pub(crate) version: &'a UpstreamRegex,
    pub(crate) proper: &'a UpstreamRegex,
    pub(crate) repack: &'a UpstreamRegex,
    pub(crate) real: &'a UpstreamRegex,
}

/// Upstream's `ParseQualityModifiers`: the version (`v2`, `repack2`), one
/// more for a proper or repack (2 without a version), and how many `REAL`
/// tags `name` holds; the others read `normalized`. `None` when none of
/// them is there, so the caller keeps its default revision and detection
/// source (when one is, upstream sets the source to `Name`).
pub(crate) fn revision_from(
    name: &str,
    normalized: &str,
    patterns: &RevisionPatterns<'_>,
) -> Option<Revision> {
    let mut revision = Revision::default();
    let mut named = false;
    let version = patterns
        .version
        .captures(normalized)
        .and_then(|found| found.value("version").parse::<i32>().ok());
    if let Some(version) = version {
        revision.version = version;
        named = true;
    }
    if patterns.proper.is_match(normalized) {
        revision.version = version.map_or(2, |version| version + 1);
        named = true;
    }
    if patterns.repack.is_match(normalized) {
        revision.version = version.map_or(2, |version| version + 1);
        revision.is_repack = true;
        named = true;
    }
    let reals = patterns.real.captures_all(name).len();
    if reals > 0 {
        revision.real = i32::try_from(reals).unwrap_or(i32::MAX);
        named = true;
    }
    named.then_some(revision)
}

/// Upstream's `MediaFileExtensions`: the quality a bare extension implies.
#[must_use]
pub fn quality_for_extension(extension: &str) -> Quality {
    match extension.to_lowercase().as_str() {
        ".m4v" | ".3gp" | ".nsv" | ".ty" | ".strm" | ".rm" | ".rmvb" | ".m3u" | ".ifo" | ".mov"
        | ".qt" | ".divx" | ".xvid" | ".bivx" | ".nrg" | ".pva" | ".wmv" | ".asf" | ".asx"
        | ".ogm" | ".ogv" | ".m2v" | ".avi" | ".bin" | ".dat" | ".dvr-ms" | ".mpg" | ".mpeg"
        | ".mp4" | ".avc" | ".vp3" | ".svq3" | ".nuv" | ".viv" | ".dv" | ".fli" | ".flv"
        | ".wpl" => Quality::SDTV,
        ".img" | ".iso" | ".vob" => Quality::DVD,
        ".mkv" | ".ts" | ".wtv" => Quality::HDTV_720P,
        ".m2ts" => Quality::BLURAY_720P,
        _ => Quality::UNKNOWN,
    }
}

/// Every extension upstream treats as a video file.
#[must_use]
pub fn is_media_extension(extension: &str) -> bool {
    quality_for_extension(extension) != Quality::UNKNOWN || extension.eq_ignore_ascii_case(".webm")
}
