//! Movie quality from a release or file name: Radarr's `QualityParser`,
//! `QualityFinder` and `MediaFileExtensions` (D106), beside the shows'
//! (`quality_parser`). Radarr's sources add screeners, cams, telesyncs,
//! telecines, workprints, regional and DVD-R releases and BR-DISKs, and its
//! remuxes are qualities of their own. The order of checks is upstream's
//! and decides ties, so it is kept as is. Ported from Radarr (GPLv3,
//! Copyright Team Radarr).

use std::sync::LazyLock;

use crate::movie_quality::{Modifier, MovieQuality, MovieQualitySource};
use crate::quality::{DetectionSource, Revision};
use crate::quality_parser::Resolution;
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
        (?<bluray>M?Blu[-_. ]?Ray|HD[-_. ]?DVD|BD(?!$)|UHD2?BD|BDISO|BDMux|BD25|BD50|BR[-_. ]?DISK)|
        (?<webdl>WEB[-_. ]?DL(?:mux)?|AmazonHD|AmazonSD|iTunesHD|MaxdomeHD|NetflixU?HD|WebHD|HBOMaxHD|DisneyHD|[. ]WEB[. ](?:[xh][ .]?26[456]|AVC|HEVC|DDP?5[. ]1)|[. ](?-i:WEB)$|(?:\d{3,4}0p)[-. ](?:Hybrid[-_. ]?)?WEB[-. ]|[-. ]WEB[-. ]\d{3,4}0p|\b\s\/\sWEB\s\/\s\b|(?:AMZN|NF|DP)[. -]WEB[. -](?!Rip))|
        (?<webrip>WebRip|Web-Rip|WEBMux)|
        (?<hdtv>HDTV)|
        (?<bdrip>BDRip|BDLight|HD[-_. ]?DVDRip|UHDBDRip)|
        (?<brrip>BRRip)|
        (?<dvdr>\d?x?M?DVD-?[R59])|
        (?<dvd>DVD(?!-R)|DVDRip|xvidvd)|
        (?<dsr>WS[-_. ]DSR|DSR)|
        (?<regional>R[0-9]{1}|REGIONAL)|
        (?<scr>SCR|SCREENER|DVDSCR|DVDSCREENER)|
        (?<ts>TS[-_. ]|TELESYNCH?|HD-TS|HDTS|PDVD|TSRip|HDTSRip)|
        (?<tc>TC|TELECINE|HD-TC|HDTC)|
        (?<cam>CAMRIP|(?:NEW)?CAM|HD-?CAM(?:Rip)?|HQCAM)|
        (?<wp>WORKPRINT|WP)|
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
// Upstream's `(?<!HD[._ -]|HD)DVD` as two lookbehinds: `fancy-regex` wants
// each lookbehind one length, and "neither" is the same test.
pattern!(
    BR_DISK,
    r"^(?!.*\b((?<!HD[._ -])(?<!HD)DVD|BDRip|720p|MKV|XviD|WMV|d3g|(BD)?REMUX|^(?=.*1080p)(?=.*HEVC)|[xh][-_. ]?26[456]|German.*[DM]L|((?<=\d{4}).*German.*([DM]L)?)(?=.*\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2)\b))\b)(((?=.*\b(Blu[-_. ]?ray|BD|HD[-_. ]?DVD)\b)(?=.*\b(AVC|HEVC|VC[-_. ]?1|MVC|MPEG[-_. ]?2|BDMV|ISO)\b))|^((?=.*\b(((?=.*\b((.*_)?COMPLETE.*|Dis[ck])\b)(?=.*(Blu[-_. ]?ray|HD[-_. ]?DVD)))|3D[-_. ]?BD|BR[-_. ]?DISK|Full[-_. ]?Blu[-_. ]?ray|^((?=.*((BD|UHD)[-_. ]?(25|50|66|100|ISO)))))))).*",
    IGNORE_CASE
);
pattern!(PROPER, r"\b(?<proper>proper)\b", IGNORE_CASE);
pattern!(REPACK, r"\b(?<repack>repack\d?|rerip\d?)\b", IGNORE_CASE);
pattern!(
    VERSION,
    r"\d[-._ ]?v(?<version>\d)[-._ ]|\[v(?<version>\d)\]|repack(?<version>\d)|rerip(?<version>\d)",
    IGNORE_CASE
);
pattern!(REAL, r"\b(?<real>REAL)\b", Options::NONE);
pattern!(
    RESOLUTION,
    r"\b(?:(?<R360p>360p)|(?<R480p>480p|480i|640x480|848x480)|(?<R540p>540p)|(?<R576p>576p)|(?<R720p>720p|1280x720|960p)|(?<R1080p>1080p|1920x1080|1440p|FHD|1080i|4kto1080p)|(?<R2160p>2160p|3840x2160|4k[-_. ](?:UHD|HEVC|BD|H\.?26[56])|(?:UHD|HEVC|BD|H\.?26[56])[-_. ]4k))\b",
    IGNORE_CASE
);
pattern!(
    ALTERNATIVE_RESOLUTION,
    r"\b(?<R2160p>UHD)\b|(?<R2160p>\[4K\])",
    IGNORE_CASE
);
pattern!(
    CODEC,
    r"\b(?:(?<x264>x264)|(?<h264>h264)|(?<xvidhd>XvidHD)|(?<xvid>X-?vid)|(?<divx>divx))\b",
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
    r"(?:[_. \[]|\d{4}p-|\bHybrid-)(?<remux>(?:(BD|UHD)[-_. ]?)?Remux)\b|(?<remux>(?:(BD|UHD)[-_. ]?)?Remux[_. ]\d{4}p)",
    IGNORE_CASE
);
pattern!(
    GERMAN_REMUX,
    r"((?<=\d{4}).*German.*([DM]L)?)(?=.*\b(AVC|HEVC|VC[_. -]?1|MVC|MPEG[_. -]?2))(?=.*Blu-?ray)",
    IGNORE_CASE
);

/// Radarr's `QualityModel`: a movie quality, its revision and where each
/// part was read from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieQualityModel {
    pub quality: MovieQuality,
    pub revision: Revision,
    pub source_detection_source: DetectionSource,
    pub resolution_detection_source: DetectionSource,
    pub modifier_detection_source: DetectionSource,
    pub revision_detection_source: DetectionSource,
}

impl Default for MovieQualityModel {
    fn default() -> Self {
        Self {
            quality: MovieQuality::UNKNOWN,
            revision: Revision::default(),
            source_detection_source: DetectionSource::Unknown,
            resolution_detection_source: DetectionSource::Unknown,
            modifier_detection_source: DetectionSource::Unknown,
            revision_detection_source: DetectionSource::Unknown,
        }
    }
}

/// Quality from a release or file name, falling back to the file
/// extension (upstream's `QualityParser.ParseQuality`).
#[must_use]
pub fn parse_movie_quality(name: &str) -> MovieQualityModel {
    if name.trim().is_empty() {
        return MovieQualityModel::default();
    }
    let name = name.trim();
    let mut result = parse_movie_quality_name(name);
    if result.quality == MovieQuality::UNKNOWN && !name.contains('\0') {
        result.quality = movie_quality_for_extension(&path_extension(name));
        result.source_detection_source = DetectionSource::Extension;
        result.resolution_detection_source = DetectionSource::Extension;
        result.modifier_detection_source = DetectionSource::Extension;
    }
    result
}

/// Quality from the name alone (upstream's `ParseQualityName`).
#[must_use]
#[allow(clippy::too_many_lines)] // Upstream's one long chain of checks.
pub fn parse_movie_quality_name(name: &str) -> MovieQualityModel {
    use MovieQuality as Q;
    let normalized = name.replace('_', " ");
    let normalized = normalized.trim();
    let mut result = parse_modifiers(name, normalized);

    let source = SOURCE.captures_all(normalized).pop();
    let resolution = parse_resolution(normalized);
    let codec = CODEC.captures(normalized);
    let codec_is = |name: &str| codec.as_ref().is_some_and(|codec| codec.success(name));
    let remux = REMUX.is_match(normalized) || GERMAN_REMUX.is_match(normalized);
    let br_disk = BR_DISK.is_match(normalized);
    let contains_ci = |needle: &str| normalized.to_lowercase().contains(&needle.to_lowercase());

    if RAW_HD.is_match(normalized) && !br_disk {
        result.source_detection_source = DetectionSource::Name;
        result.resolution_detection_source = DetectionSource::Name;
        result.quality = Q::RAWHD;
        return result;
    }

    if resolution != Resolution::Unknown {
        result.resolution_detection_source = DetectionSource::Name;
    }

    if let Some(source) = &source {
        result.source_detection_source = DetectionSource::Name;
        if source.success("bluray") {
            if br_disk {
                return with(result, Q::BRDISK);
            }
            if codec_is("xvid") || codec_is("divx") {
                return with(result, Q::BLURAY_480P);
            }
            return with(
                result,
                match resolution {
                    Resolution::R2160p if remux => Q::REMUX_2160P,
                    Resolution::R2160p => Q::BLURAY_2160P,
                    Resolution::R1080p if remux => Q::REMUX_1080P,
                    Resolution::R1080p => Q::BLURAY_1080P,
                    Resolution::R720p => Q::BLURAY_720P,
                    Resolution::R576p => Q::BLURAY_576P,
                    Resolution::R360p | Resolution::R480p | Resolution::R540p => Q::BLURAY_480P,
                    // A remux without a resolution is 1080p.
                    _ if remux => Q::REMUX_1080P,
                    _ => Q::BLURAY_720P,
                },
            );
        }
        if source.success("webdl") {
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Q::WEBDL_2160P,
                    Resolution::R1080p => Q::WEBDL_1080P,
                    Resolution::R720p => Q::WEBDL_720P,
                    _ if name.contains("[WEBDL]") => Q::WEBDL_720P,
                    _ => Q::WEBDL_480P,
                },
            );
        }
        if source.success("webrip") {
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Q::WEBRIP_2160P,
                    Resolution::R1080p => Q::WEBRIP_1080P,
                    Resolution::R720p => Q::WEBRIP_720P,
                    _ => Q::WEBRIP_480P,
                },
            );
        }
        if source.success("scr") {
            return with(result, Q::DVDSCR);
        }
        if source.success("cam") {
            return with(result, Q::CAM);
        }
        if source.success("ts") {
            // Upstream sets the parsed resolution on the quality itself.
            let mut telesync = Q::TELESYNC;
            telesync.resolution = lines(resolution);
            return with(result, telesync);
        }
        if source.success("tc") {
            return with(result, Q::TELECINE);
        }
        if source.success("wp") {
            return with(result, Q::WORKPRINT);
        }
        if source.success("regional") {
            return with(result, Q::REGIONAL);
        }
        if source.success("hdtv") {
            if MPEG2.is_match(normalized) {
                return with(result, Q::RAWHD);
            }
            return with(
                result,
                match resolution {
                    Resolution::R2160p => Q::HDTV_2160P,
                    Resolution::R1080p => Q::HDTV_1080P,
                    Resolution::R720p => Q::HDTV_720P,
                    _ if name.contains("[HDTV]") => Q::HDTV_720P,
                    _ => Q::SDTV,
                },
            );
        }
        if source.success("bdrip") || source.success("brrip") {
            return with(
                result,
                match resolution {
                    Resolution::R720p => Q::BLURAY_720P,
                    Resolution::R1080p => Q::BLURAY_1080P,
                    Resolution::R2160p => Q::BLURAY_2160P,
                    Resolution::R576p => Q::BLURAY_576P,
                    _ => Q::BLURAY_480P,
                },
            );
        }
        if source.success("dvdr") {
            return with(result, Q::DVDR);
        }
        if source.success("dvd") {
            return with(result, Q::DVD);
        }
        if source.success("pdtv")
            || source.success("sdtv")
            || source.success("dsr")
            || source.success("tvrip")
        {
            if resolution == Resolution::R1080p || contains_ci("1080p") {
                return with(result, Q::HDTV_1080P);
            }
            if resolution == Resolution::R720p || contains_ci("720p") {
                return with(result, Q::HDTV_720P);
            }
            if HIGH_DEF_PDTV.is_match(normalized) {
                result.resolution_detection_source = DetectionSource::Name;
                return with(result, Q::HDTV_720P);
            }
            return with(result, Q::SDTV);
        }
    }

    if source.is_none() && remux && resolution != Resolution::Unknown {
        result.source_detection_source = DetectionSource::Unknown;
        match resolution {
            Resolution::R480p => return with(result, Q::BLURAY_480P),
            Resolution::R720p => return with(result, Q::BLURAY_720P),
            Resolution::R2160p => return with(result, Q::REMUX_2160P),
            Resolution::R1080p => return with(result, Q::REMUX_1080P),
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
            (Q::DVD, true)
        } else if resolution == Resolution::R1080p || contains_ci("1080p") {
            (
                if remux {
                    Q::REMUX_1080P
                } else {
                    Q::BLURAY_1080P
                },
                true,
            )
        } else if resolution == Resolution::R2160p || contains_ci("2160p") {
            (
                if remux {
                    Q::REMUX_2160P
                } else {
                    Q::BLURAY_2160P
                },
                true,
            )
        } else if remux && resolution != Resolution::R720p {
            (Q::REMUX_1080P, false)
        } else {
            (Q::BLURAY_720P, false)
        };
        if by_name {
            result.resolution_detection_source = DetectionSource::Name;
        }
        return with(result, quality);
    }
    if ANIME_WEB_DL.is_match(normalized) {
        result.source_detection_source = DetectionSource::Name;
        let (quality, by_name) = if sd || contains_ci("480p") {
            (Q::WEBDL_480P, true)
        } else if resolution == Resolution::R1080p || contains_ci("1080p") {
            (Q::WEBDL_1080P, true)
        } else if resolution == Resolution::R2160p || contains_ci("2160p") {
            (Q::WEBDL_2160P, true)
        } else {
            (Q::WEBDL_720P, false)
        };
        if by_name {
            result.resolution_detection_source = DetectionSource::Name;
        }
        return with(result, quality);
    }

    if resolution != Resolution::Unknown {
        let mut source = MovieQualitySource::Unknown;
        let mut modifier = Modifier::None;
        if remux {
            result.source_detection_source = DetectionSource::Name;
            source = MovieQualitySource::Bluray;
            modifier = Modifier::Remux;
        } else {
            let by_extension = movie_quality_for_extension(&get_path_extension(name));
            if by_extension != Q::UNKNOWN {
                result.source_detection_source = DetectionSource::Extension;
                source = by_extension.source;
            }
        }
        let pick = |fallback: MovieQuality, lines: i32| {
            if source == MovieQualitySource::Unknown {
                fallback
            } else {
                find_by_source_and_resolution(source, lines, modifier)
            }
        };
        let quality = match resolution {
            Resolution::R2160p => Some(pick(Q::HDTV_2160P, 2160)),
            Resolution::R1080p => Some(pick(Q::HDTV_1080P, 1080)),
            Resolution::R720p => Some(pick(Q::HDTV_720P, 720)),
            Resolution::R360p | Resolution::R480p | Resolution::R540p | Resolution::R576p => {
                Some(pick(Q::SDTV, 480))
            }
            Resolution::Unknown => None,
        };
        if let Some(quality) = quality {
            result.resolution_detection_source = DetectionSource::Name;
            return with(result, quality);
        }
    }

    if codec_is("x264") {
        return with(result, Q::SDTV);
    }

    if contains_ci("848x480") {
        result.resolution_detection_source = DetectionSource::Name;
        if normalized.contains("dvd") {
            result.source_detection_source = DetectionSource::Name;
            return with(result, Q::DVD);
        }
        if contains_ci("bluray") {
            result.source_detection_source = DetectionSource::Name;
            return with(result, Q::BLURAY_480P);
        }
        return with(result, Q::SDTV);
    }
    for (size, bluray, other) in [
        ("1280x720", Q::BLURAY_720P, Q::HDTV_720P),
        ("1920x1080", Q::BLURAY_1080P, Q::HDTV_1080P),
    ] {
        if contains_ci(size) {
            result.resolution_detection_source = DetectionSource::Name;
            if contains_ci("bluray") {
                result.source_detection_source = DetectionSource::Name;
                return with(result, bluray);
            }
            return with(result, other);
        }
    }
    for (tag, quality) in [
        ("bluray720p", Q::BLURAY_720P),
        ("bluray1080p", Q::BLURAY_1080P),
        ("bluray2160p", Q::BLURAY_2160P),
    ] {
        if contains_ci(tag) {
            result.source_detection_source = DetectionSource::Name;
            result.resolution_detection_source = DetectionSource::Name;
            return with(result, quality);
        }
    }

    if let Some(found) = OTHER_SOURCE.captures(normalized) {
        let quality = if found.success("sdtv") {
            Q::SDTV
        } else if found.success("hdtv") {
            Q::HDTV_720P
        } else {
            Q::UNKNOWN
        };
        if quality != Q::UNKNOWN {
            result.source_detection_source = DetectionSource::Name;
            result.quality = quality;
        }
    }
    result
}

/// `result` with `quality`, as upstream sets it and returns.
fn with(result: MovieQualityModel, quality: MovieQuality) -> MovieQualityModel {
    MovieQualityModel { quality, ..result }
}

/// Upstream's `(int)resolution`: the lines, 0 when unknown.
fn lines(resolution: Resolution) -> i32 {
    match resolution {
        Resolution::R360p => 360,
        Resolution::R480p => 480,
        Resolution::R540p => 540,
        Resolution::R576p => 576,
        Resolution::R720p => 720,
        Resolution::R1080p => 1080,
        Resolution::R2160p => 2160,
        Resolution::Unknown => 0,
    }
}

fn parse_resolution(name: &str) -> Resolution {
    let found = RESOLUTION.captures(name);
    if let Some(found) = &found {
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
    if ALTERNATIVE_RESOLUTION
        .captures(name)
        .is_some_and(|alternative| alternative.success("R2160p"))
    {
        return Resolution::R2160p;
    }
    Resolution::Unknown
}

/// Version, proper, repack and `REAL` (upstream's `ParseQualityModifiers`).
fn parse_modifiers(name: &str, normalized: &str) -> MovieQualityModel {
    let mut result = MovieQualityModel::default();
    let version = VERSION
        .captures(normalized)
        .and_then(|found| found.value("version").parse::<i32>().ok());
    if let Some(version) = version {
        result.revision.version = version;
        result.revision_detection_source = DetectionSource::Name;
    }
    if PROPER.is_match(normalized) {
        result.revision.version = version.map_or(2, |version| version + 1);
        result.revision_detection_source = DetectionSource::Name;
    }
    if REPACK.is_match(normalized) {
        result.revision.version = version.map_or(2, |version| version + 1);
        result.revision.is_repack = true;
        result.revision_detection_source = DetectionSource::Name;
    }
    let reals = REAL.captures_all(name).len();
    if reals > 0 {
        result.revision.real = i32::try_from(reals).unwrap_or(i32::MAX);
        result.revision_detection_source = DetectionSource::Name;
    }
    result
}

/// Upstream's `QualityFinder.FindBySourceAndResolution`: an exact match,
/// else one of the source and modifier with no resolution, else the
/// nearest source at that resolution and modifier.
#[must_use]
pub fn find_by_source_and_resolution(
    source: MovieQualitySource,
    resolution: i32,
    modifier: Modifier,
) -> MovieQuality {
    let all = MovieQuality::ALL;
    if let Some(exact) = all.iter().find(|quality| {
        quality.source == source && quality.resolution == resolution && quality.modifier == modifier
    }) {
        return *exact;
    }
    let unknown_resolution: Vec<&MovieQuality> = all
        .iter()
        .filter(|quality| {
            quality.source == source
                && quality.resolution == 0
                && quality.modifier == modifier
                && **quality != MovieQuality::UNKNOWN
        })
        .collect();
    if unknown_resolution.len() == 1 {
        return *unknown_resolution[0];
    }
    if let Some(quality) = unknown_resolution
        .iter()
        .find(|quality| quality.source >= source)
    {
        return **quality;
    }
    let mut same_resolution: Vec<&MovieQuality> = all
        .iter()
        .filter(|quality| quality.modifier == modifier && quality.resolution == resolution)
        .collect();
    same_resolution.sort_by_key(|quality| quality.source);
    same_resolution
        .into_iter()
        .find(|quality| quality.source >= source)
        .copied()
        .unwrap_or(MovieQuality::UNKNOWN)
}

/// Radarr's `MediaFileExtensions`: the quality a bare extension implies.
/// Radarr reads `.mkv` as WEBDL-720p and `.ts` and `.wtv` as SDTV, where
/// Sonarr reads them as HDTV-720p.
#[must_use]
pub fn movie_quality_for_extension(extension: &str) -> MovieQuality {
    match extension.to_lowercase().as_str() {
        ".m4v" | ".3gp" | ".nsv" | ".ty" | ".strm" | ".rm" | ".rmvb" | ".m3u" | ".ifo" | ".mov"
        | ".qt" | ".divx" | ".xvid" | ".bivx" | ".nrg" | ".pva" | ".wmv" | ".asf" | ".asx"
        | ".ogm" | ".ogv" | ".m2v" | ".avi" | ".bin" | ".dat" | ".dvr-ms" | ".mpg" | ".mpeg"
        | ".mp4" | ".avc" | ".vp3" | ".svq3" | ".nuv" | ".viv" | ".dv" | ".fli" | ".flv"
        | ".wpl" | ".ts" | ".wtv" => MovieQuality::SDTV,
        ".img" | ".iso" | ".vob" => MovieQuality::DVD,
        ".mkv" | ".mk3d" => MovieQuality::WEBDL_720P,
        ".m2ts" => MovieQuality::BLURAY_720P,
        _ => MovieQuality::UNKNOWN,
    }
}

/// Every extension Radarr treats as a video file (`.webm` included, with
/// no quality of its own).
#[must_use]
pub fn is_movie_media_extension(extension: &str) -> bool {
    movie_quality_for_extension(extension) != MovieQuality::UNKNOWN
        || extension.eq_ignore_ascii_case(".webm")
}

/// .NET `Path.GetExtension`: the last `.` part of the last path segment,
/// with the dot; empty when there is none or the name ends in `.`.
fn path_extension(name: &str) -> String {
    let file = name.rsplit(['/', '\\']).next().unwrap_or(name);
    match file.rfind('.') {
        Some(index) if index + 1 < file.len() => file[index..].to_owned(),
        _ => String::new(),
    }
}

/// Upstream's `GetPathExtension`: from the last `.` in the whole string.
fn get_path_extension(name: &str) -> String {
    match name.rfind('.') {
        Some(index) if index + 1 < name.len() => name[index..].to_owned(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_finder_falls_back_as_upstream() {
        assert_eq!(
            find_by_source_and_resolution(MovieQualitySource::Bluray, 1080, Modifier::Remux),
            MovieQuality::REMUX_1080P
        );
        // DVD has no 720p: its one unknown-resolution quality.
        assert_eq!(
            find_by_source_and_resolution(MovieQualitySource::Dvd, 720, Modifier::None),
            MovieQuality::DVD
        );
        // No WEBRip remux: the nearest source at 1080p with the modifier.
        assert_eq!(
            find_by_source_and_resolution(MovieQualitySource::Webrip, 1080, Modifier::Remux),
            MovieQuality::REMUX_1080P
        );
    }

    #[test]
    fn extensions_are_radarrs() {
        assert_eq!(
            movie_quality_for_extension(".MKV"),
            MovieQuality::WEBDL_720P
        );
        assert_eq!(movie_quality_for_extension(".ts"), MovieQuality::SDTV);
        assert!(is_movie_media_extension(".webm"));
        assert!(!is_movie_media_extension(".nfo"));
    }
}
