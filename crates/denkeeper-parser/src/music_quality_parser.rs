//! Music quality from a release or file name, or from a file's audio
//! description and bitrate: Lidarr's `QualityParser` and
//! `MediaFileExtensions` (D177). A codec, a bitrate (or a Vorbis q
//! level) and a sample size decide it; the order of checks is upstream's
//! and decides ties, so it is kept as is. Ported from Lidarr (GPLv3,
//! Copyright Team Lidarr).

use std::sync::LazyLock;

use crate::music_quality::MusicQuality;
use crate::quality::{DetectionSource, Revision};
use crate::upstream_regex::{Options, UpstreamRegex};

const IGNORE_CASE: Options = Options::IGNORE_CASE;
const EXTENDED: Options = Options {
    ignore_case: true,
    ignore_pattern_whitespace: true,
};

macro_rules! pattern {
    ($name:ident, $pattern:expr, $options:expr) => {
        static $name: LazyLock<UpstreamRegex> =
            LazyLock::new(|| UpstreamRegex::fixed($pattern, $options));
    };
}

pattern!(PROPER, r"\b(?<proper>proper)\b", IGNORE_CASE);
pattern!(REPACK, r"\b(?<repack>repack\d?|rerip\d?)\b", IGNORE_CASE);
pattern!(
    VERSION,
    r"(?:\d(?<!\bMP3\b))[-._ ]?v(?<version>\d)[-._ ]|\[v(?<version>\d)\]|repack(?<version>\d)|rerip(?<version>\d)",
    IGNORE_CASE
);
pattern!(REAL, r"\b(?<real>REAL)\b", Options::NONE);
pattern!(
    BIT_RATE,
    r"\b(?:(?<B096>96[ ]?kbps|96|[\[\(].*96.*[\]\)])|
          (?<B128>128[ ]?kbps|128|[\[\(].*128.*[\]\)])|
          (?<B160>160[ ]?kbps|160|[\[\(].*160.*[\]\)]|q5)|
          (?<B192>192[ ]?kbps|192|[\[\(].*192.*[\]\)]|q6)|
          (?<B224>224[ ]?kbps|224|[\[\(].*224.*[\]\)]|q7)|
          (?<B256>256[ ]?kbps|256|itunes\splus|[\[\(].*256.*[\]\)]|q8)|
          (?<B320>320[ ]?kbps|320|[\[\(].*320.*[\]\)]|q9)|
          (?<B500>500[ ]?kbps|500|[\[\(].*500.*[\]\)]|q10)|
          (?<VBRV0>V0[ ]?kbps|V0|[\[\(].*V0.*[\]\)])|
          (?<VBRV2>V2[ ]?kbps|V2|[\[\(].*V2.*[\]\)]))\b",
    EXTENDED
);
pattern!(
    SAMPLE_SIZE,
    r"\b(?:(?<S24>24[-._ ]?bit|flac24(?:[-._ ]?bit)?|tr24|24-(?:44|48|96|192)|[\[\(].*24bit.*[\]\)]))\b",
    Options::NONE
);
pattern!(
    CODEC,
    r"\b(?:(?<MP1>MPEG Version \d(.5)? Audio, Layer 1|MP1)|(?<MP2>MPEG Version \d(.5)? Audio, Layer 2|MP2)|(?<MP3VBR>MP3.*VBR|MPEG Version \d(.5)? Audio, Layer 3 vbr)|(?<MP3CBR>MP3|MPEG Version \d(.5)? Audio, Layer 3)|(?<FLAC>(web)?flac(?:24(?:[-._ ]?bit)?)?|TR24)|(?<WAVPACK>wavpack|wv)|(?<DSD>DSD(?:64|128|256|512)?|DSF|DFF)|(?<ALAC>alac)|(?<WMA>WMA\d?)|(?<WAV>WAV|PCM)|(?<AAC>M4A|M4P|M4B|AAC|mp4a|MPEG-4 Audio(?!.*alac))|(?<OGG>OGG|OGA|Vorbis))\b|(?<APE>monkey's audio|[\[|\(].*\bape\b.*[\]|\)])|(?<OPUS>Opus Version \d(.5)? Audio|[\[|\(].*\bopus\b.*[\]|\)])",
    IGNORE_CASE
);
pattern!(WEB, r"\b(?<web>WEB)(?:\b|$|[ .])", IGNORE_CASE);

/// Upstream's `Codec`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Codec {
    Mp1,
    Mp2,
    Mp3Cbr,
    Mp3Vbr,
    Flac,
    Alac,
    Ape,
    WavPack,
    /// Direct Stream Digital (D191): not one of upstream's codecs.
    Dsd,
    Wma,
    Aac,
    Ogg,
    Opus,
    Wav,
    Unknown,
}

/// Upstream's `BitRate` (its `VBR` is never matched: no group has that
/// name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BitRate {
    B096,
    B128,
    B160,
    B192,
    B224,
    B256,
    B320,
    B500,
    VbrV0,
    VbrV2,
    Unknown,
}

/// A music quality with its revision and where each came from (Lidarr's
/// `QualityModel`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MusicQualityModel {
    pub quality: MusicQuality,
    pub revision: Revision,
    /// `Name`, `Extension`, or `MediaInfo` for upstream's `TagLib` (a
    /// file's own audio description). Lidarr's enum has no unknown: its
    /// default, as here, is `Name`.
    pub quality_detection_source: DetectionSource,
    pub revision_detection_source: DetectionSource,
}

impl Default for MusicQualityModel {
    fn default() -> Self {
        Self {
            quality: MusicQuality::UNKNOWN,
            revision: Revision::default(),
            quality_detection_source: DetectionSource::Name,
            revision_detection_source: DetectionSource::Name,
        }
    }
}

/// Upstream's `ParseQuality(name, desc, fileBitrate, fileSampleSize)`:
/// a file's audio description (with its bitrate in kbps and sample size
/// in bits) wins when it names a quality; otherwise the name's codec,
/// bitrate and sample size, then its extension.
#[must_use]
pub fn parse_music_quality(
    name: &str,
    description: Option<&str>,
    file_bitrate: i32,
    file_sample_size: i32,
) -> MusicQualityModel {
    let description = description.unwrap_or_default();
    if name.trim().is_empty() && description.trim().is_empty() {
        return MusicQualityModel::default();
    }
    let normalized = name.replace('_', " ").trim().to_lowercase();
    let mut result = quality_modifiers(name, &normalized);
    if !description.trim().is_empty() {
        let quality = find_quality(parse_codec(description), file_bitrate, file_sample_size);
        if quality != MusicQuality::UNKNOWN {
            result.quality = quality;
            result.quality_detection_source = DetectionSource::MediaInfo;
            return result;
        }
    }
    let codec = parse_codec(&normalized);
    let bit_rate = parse_bit_rate(&normalized);
    let sample_24 = SAMPLE_SIZE
        .captures(&normalized)
        .is_some_and(|found| found.success("S24"));
    type Q = MusicQuality;
    result.quality = match codec {
        Codec::Mp3Vbr => match bit_rate {
            BitRate::VbrV0 => Q::MP3_VBR,
            BitRate::VbrV2 => Q::MP3_VBR_V2,
            _ => Q::UNKNOWN,
        },
        Codec::Mp3Cbr => match bit_rate {
            BitRate::B096 => Q::MP3_096,
            BitRate::B128 => Q::MP3_128,
            BitRate::B160 => Q::MP3_160,
            BitRate::B192 => Q::MP3_192,
            BitRate::B256 => Q::MP3_256,
            BitRate::B320 => Q::MP3_320,
            _ => Q::UNKNOWN,
        },
        Codec::Flac if sample_24 => Q::FLAC_24,
        Codec::Flac => Q::FLAC,
        Codec::Alac if sample_24 => Q::ALAC_24,
        Codec::Alac => Q::ALAC,
        Codec::WavPack => Q::WAVPACK,
        Codec::Dsd => Q::DSD,
        Codec::Ape => Q::APE,
        Codec::Wma => Q::WMA,
        Codec::Wav => Q::WAV,
        Codec::Aac => match bit_rate {
            BitRate::B192 => Q::AAC_192,
            BitRate::B256 => Q::AAC_256,
            BitRate::B320 => Q::AAC_320,
            _ => Q::AAC_VBR,
        },
        Codec::Ogg | Codec::Opus => match bit_rate {
            BitRate::B160 => Q::VORBIS_Q5,
            BitRate::B192 => Q::VORBIS_Q6,
            BitRate::B224 => Q::VORBIS_Q7,
            BitRate::B256 => Q::VORBIS_Q8,
            BitRate::B320 => Q::VORBIS_Q9,
            BitRate::B500 => Q::VORBIS_Q10,
            _ => Q::UNKNOWN,
        },
        Codec::Unknown => match bit_rate {
            BitRate::B192 => Q::MP3_192,
            BitRate::B256 => Q::MP3_256,
            BitRate::B320 => Q::MP3_320,
            _ if WEB.is_match(&normalized) => Q::MP3_320,
            _ => Q::UNKNOWN,
        },
        Codec::Mp1 | Codec::Mp2 => Q::UNKNOWN,
    };
    // Upstream skips names with characters a path can't hold (on Linux,
    // only NUL).
    if result.quality == Q::UNKNOWN && !name.contains('\0') {
        result.quality = music_quality_for_extension(&get_path_extension(name));
        result.quality_detection_source = DetectionSource::Extension;
    }
    result
}

/// Upstream's `ParseCodec`: the first group of its codec pattern that
/// matched, in its order of checks.
#[must_use]
pub fn parse_codec(name: &str) -> Codec {
    if name.trim().is_empty() {
        return Codec::Unknown;
    }
    let Some(found) = CODEC.captures(name) else {
        return Codec::Unknown;
    };
    [
        ("FLAC", Codec::Flac),
        ("ALAC", Codec::Alac),
        ("WMA", Codec::Wma),
        ("WAV", Codec::Wav),
        ("AAC", Codec::Aac),
        ("OGG", Codec::Ogg),
        ("OPUS", Codec::Opus),
        ("MP1", Codec::Mp1),
        ("MP2", Codec::Mp2),
        ("MP3VBR", Codec::Mp3Vbr),
        ("MP3CBR", Codec::Mp3Cbr),
        ("WAVPACK", Codec::WavPack),
        ("DSD", Codec::Dsd),
        ("APE", Codec::Ape),
    ]
    .into_iter()
    .find(|(group, _)| found.success(group))
    .map_or(Codec::Unknown, |(_, codec)| codec)
}

fn parse_bit_rate(name: &str) -> BitRate {
    let Some(found) = BIT_RATE.captures(name) else {
        return BitRate::Unknown;
    };
    [
        ("B096", BitRate::B096),
        ("B128", BitRate::B128),
        ("B160", BitRate::B160),
        ("B192", BitRate::B192),
        ("B224", BitRate::B224),
        ("B256", BitRate::B256),
        ("B320", BitRate::B320),
        ("B500", BitRate::B500),
        ("VBRV0", BitRate::VbrV0),
        ("VBRV2", BitRate::VbrV2),
    ]
    .into_iter()
    .find(|(group, _)| found.success(group))
    .map_or(BitRate::Unknown, |(_, rate)| rate)
}

/// Upstream's `FindQuality`: a file's codec with its bitrate (kbps) and
/// sample size (bits).
fn find_quality(codec: Codec, bitrate: i32, sample_size: i32) -> MusicQuality {
    type Q = MusicQuality;
    match codec {
        Codec::Mp3Vbr => Q::MP3_VBR,
        Codec::Mp3Cbr => match bitrate {
            8 => Q::MP3_008,
            16 => Q::MP3_016,
            24 => Q::MP3_024,
            32 => Q::MP3_032,
            40 => Q::MP3_040,
            48 => Q::MP3_048,
            56 => Q::MP3_056,
            64 => Q::MP3_064,
            80 => Q::MP3_080,
            96 => Q::MP3_096,
            112 => Q::MP3_112,
            128 => Q::MP3_128,
            160 => Q::MP3_160,
            192 => Q::MP3_192,
            224 => Q::MP3_224,
            256 => Q::MP3_256,
            320 => Q::MP3_320,
            _ => Q::UNKNOWN,
        },
        Codec::Flac if sample_size == 24 => Q::FLAC_24,
        Codec::Flac => Q::FLAC,
        Codec::Alac if sample_size == 24 => Q::ALAC_24,
        Codec::Alac => Q::ALAC,
        Codec::WavPack => Q::WAVPACK,
        Codec::Dsd => Q::DSD,
        Codec::Ape => Q::APE,
        Codec::Wma => Q::WMA,
        Codec::Wav => Q::WAV,
        Codec::Aac => match bitrate {
            192 => Q::AAC_192,
            256 => Q::AAC_256,
            320 => Q::AAC_320,
            _ => Q::AAC_VBR,
        },
        Codec::Ogg => match bitrate {
            160 => Q::VORBIS_Q5,
            192 => Q::VORBIS_Q6,
            224 => Q::VORBIS_Q7,
            256 => Q::VORBIS_Q8,
            320 => Q::VORBIS_Q9,
            500 => Q::VORBIS_Q10,
            _ => Q::UNKNOWN,
        },
        Codec::Opus => match bitrate {
            ..130 => Q::UNKNOWN,
            130..180 => Q::VORBIS_Q5,
            180..205 => Q::VORBIS_Q6,
            205..240 => Q::VORBIS_Q7,
            240..290 => Q::VORBIS_Q8,
            290..410 => Q::VORBIS_Q9,
            410.. => Q::VORBIS_Q10,
        },
        Codec::Mp1 | Codec::Mp2 | Codec::Unknown => Q::UNKNOWN,
    }
}

/// Upstream's `ParseQualityModifiers`: version, proper, repack and real.
fn quality_modifiers(name: &str, normalized: &str) -> MusicQualityModel {
    let mut result = MusicQualityModel::default();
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
    let real = REAL.captures_all(name).len();
    if real > 0 {
        result.revision.real = i32::try_from(real).unwrap_or(i32::MAX);
        result.revision_detection_source = DetectionSource::Name;
    }
    result
}

/// Lidarr's `MediaFileExtensions`: the audio extensions it imports, and
/// the quality the few lossless and Windows ones give on their own; DSD's
/// two are Denkeeper's (D191).
const EXTENSIONS: [(&str, MusicQuality); 18] = [
    (".mp2", MusicQuality::UNKNOWN),
    (".mp3", MusicQuality::UNKNOWN),
    (".m4a", MusicQuality::UNKNOWN),
    (".m4b", MusicQuality::UNKNOWN),
    (".m4p", MusicQuality::UNKNOWN),
    (".ogg", MusicQuality::UNKNOWN),
    (".oga", MusicQuality::UNKNOWN),
    (".opus", MusicQuality::UNKNOWN),
    (".wma", MusicQuality::WMA),
    (".wav", MusicQuality::WAV),
    (".wv", MusicQuality::WAVPACK),
    (".flac", MusicQuality::FLAC),
    (".ape", MusicQuality::APE),
    (".dsf", MusicQuality::DSD),
    (".dff", MusicQuality::DSD),
    (".aif", MusicQuality::UNKNOWN),
    (".aiff", MusicQuality::UNKNOWN),
    (".aifc", MusicQuality::UNKNOWN),
];

/// Upstream's `GetQualityForExtension` (case-insensitive).
#[must_use]
pub fn music_quality_for_extension(extension: &str) -> MusicQuality {
    EXTENSIONS
        .iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(extension))
        .map_or(MusicQuality::UNKNOWN, |(_, quality)| *quality)
}

/// Whether Lidarr treats a file with this extension (with its dot) as
/// audio.
#[must_use]
pub fn is_music_extension(extension: &str) -> bool {
    EXTENSIONS
        .iter()
        .any(|(known, _)| known.eq_ignore_ascii_case(extension))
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
    fn extensions_are_lidarrs() {
        assert_eq!(music_quality_for_extension(".FLAC"), MusicQuality::FLAC);
        assert_eq!(music_quality_for_extension(".mp3"), MusicQuality::UNKNOWN);
        assert!(is_music_extension(".Opus"));
        assert!(!is_music_extension(".mkv"));
    }

    #[test]
    fn opus_files_go_by_bitrate_ranges() {
        assert_eq!(find_quality(Codec::Opus, 129, 0), MusicQuality::UNKNOWN);
        assert_eq!(find_quality(Codec::Opus, 409, 0), MusicQuality::VORBIS_Q9);
        assert_eq!(find_quality(Codec::Opus, 410, 0), MusicQuality::VORBIS_Q10);
    }
}
