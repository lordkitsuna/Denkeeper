//! Lidarr's `AudioTag` reading (D177): what a music file's tags and audio
//! properties say, read with `lofty` (pure Rust) where Lidarr uses
//! TagLib, and its conversion to the identification's track info.
//! Reading blocks: call it from `spawn_blocking`.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{Datelike, NaiveDate};
use denkeeper_matching::music_distance::FileTrackInfo;
use denkeeper_parser::music_quality_parser::{MusicQualityModel, parse_music_quality};
use denkeeper_parser::music_title_parser::clean_track_title;
use lofty::config::ParseOptions;
use lofty::error::FileParseError;
use lofty::file::{AudioFile, FileType, TaggedFile, TaggedFileExt};
use lofty::flac::FlacFile;
use lofty::mp4::{Mp4Codec, Mp4File};
use lofty::mpeg::{Layer, MpegFile, MpegVersion};
use lofty::ogg::tag::VorbisComments;
use lofty::ogg::{OpusFile, VorbisFile};
use lofty::prelude::{Accessor, ItemKey};
use lofty::tag::Tag;

/// Lidarr's `MediaInfoModel`: the audio stream as read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaInfo {
    /// TagLib's codec description (`MPEG Version 1 Audio, Layer 3`, `Flac
    /// Audio`), which Lidarr's quality parser reads.
    pub audio_format: Option<String>,
    /// kbps.
    pub audio_bitrate: i32,
    pub audio_channels: i32,
    pub audio_bits: i32,
    /// Hz.
    pub audio_sample_rate: i32,
}

impl MediaInfo {
    /// Lidarr's `MediaInfoModel` as stored with a track file and shown in
    /// `ParsedTrackInfo`: camelCase, no format when none was read.
    #[must_use]
    pub fn to_json(&self) -> serde_json::Value {
        let mut model = serde_json::json!({
            "audioBitrate": self.audio_bitrate,
            "audioChannels": self.audio_channels,
            "audioBits": self.audio_bits,
            "audioSampleRate": self.audio_sample_rate,
        });
        if let Some(format) = &self.audio_format {
            model["audioFormat"] = serde_json::json!(format);
        }
        model
    }

    /// [`MediaInfo::to_json`]'s model read back, as a track file's row
    /// keeps it; what's missing is empty.
    #[must_use]
    pub fn from_json(model: &serde_json::Value) -> Self {
        let number = |key: &str| {
            model[key]
                .as_i64()
                .and_then(|number| i32::try_from(number).ok())
                .unwrap_or(0)
        };
        Self {
            audio_format: model["audioFormat"].as_str().map(str::to_owned),
            audio_bitrate: number("audioBitrate"),
            audio_channels: number("audioChannels"),
            audio_bits: number("audioBits"),
            audio_sample_rate: number("audioSampleRate"),
        }
    }
}

/// What Lidarr's `AudioTag.Read` keeps of a file. Text fields are `None`
/// when blank; numbers 0 when missing.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AudioTag {
    pub title: Option<String>,
    pub performers: Vec<String>,
    pub album_artists: Vec<String>,
    pub track: u32,
    pub track_count: u32,
    pub album: Option<String>,
    pub disc: u32,
    pub disc_count: u32,
    pub media: Option<String>,
    pub date: Option<NaiveDate>,
    pub original_release_date: Option<NaiveDate>,
    pub year: u32,
    pub original_year: u32,
    pub publisher: Option<String>,
    /// Seconds.
    pub duration: f64,
    pub genres: Vec<String>,
    /// Bytes of the first embedded picture.
    pub image_size: u64,
    pub musicbrainz_release_country: Option<String>,
    pub musicbrainz_release_status: Option<String>,
    pub musicbrainz_release_type: Option<String>,
    pub musicbrainz_release_id: Option<String>,
    pub musicbrainz_artist_id: Option<String>,
    pub musicbrainz_release_artist_id: Option<String>,
    pub musicbrainz_release_group_id: Option<String>,
    pub musicbrainz_track_id: Option<String>,
    pub musicbrainz_recording_id: Option<String>,
    pub musicbrainz_album_comment: Option<String>,
    /// False when the file couldn't be read: only the quality (from the
    /// path) is then known.
    pub is_valid: bool,
    pub quality: MusicQualityModel,
    pub media_info: MediaInfo,
}

/// The tags of a file, the primary one first: TagLib's combined tag
/// reads each field from the first tag that has it.
struct Tags<'a>(Vec<&'a Tag>);

impl<'a> Tags<'a> {
    fn of(file: &'a TaggedFile) -> Self {
        let primary = file.primary_tag();
        let others = file
            .tags()
            .iter()
            .filter(|tag| primary.is_none_or(|primary| !std::ptr::eq(primary, *tag)));
        Self(primary.into_iter().chain(others).collect())
    }

    fn text(&self, key: ItemKey) -> Option<String> {
        self.0
            .iter()
            .find_map(|tag| {
                tag.get_string(key)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
            })
            .map(str::to_owned)
    }

    /// Upstream's `ExclusiveOrDefault`: the value when there is exactly
    /// one.
    fn single(&self, key: ItemKey) -> Option<String> {
        self.0.iter().find_map(|tag| {
            let mut values = tag.get_strings(key);
            let first = values.next()?;
            values
                .next()
                .is_none()
                .then(|| first.trim().to_owned())
                .filter(|text| !text.is_empty())
        })
    }

    fn texts(&self, key: ItemKey) -> Vec<String> {
        self.0
            .iter()
            .map(|tag| {
                tag.get_strings(key)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            })
            .find(|values| !values.is_empty())
            .unwrap_or_default()
    }

    fn number(&self, read: impl Fn(&Tag) -> Option<u32>) -> u32 {
        self.0.iter().find_map(|tag| read(tag)).unwrap_or(0)
    }
}

/// Lidarr's `AudioTag.Read`. WMA, which `lofty` doesn't know, is read
/// from its ASF header ([`super::asf_tag`]), as TagLib reads it for
/// Lidarr. A file neither can read (corrupt, or another kind) gives an
/// invalid tag whose quality comes from the path, as upstream's.
#[must_use]
pub fn read_audio_tag(path: &Path) -> AudioTag {
    let read = if super::asf_tag::is_asf(path) {
        super::asf_tag::read(path).map(|asf| from_asf(path, &asf))
    } else {
        read_valid(path).map_err(std::io::Error::other)
    };
    match read {
        Ok(tag) => tag,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "tag reading failed");
            AudioTag {
                quality: parse_music_quality(&path.to_string_lossy(), None, 0, 0),
                ..AudioTag::default()
            }
        }
    }
}

fn read_valid(path: &Path) -> Result<AudioTag, FileParseError> {
    // By content, then extension: an `.ogg` may hold Opus (a Matroska
    // extract), which the extension's Vorbis reader refuses; TagLib, and
    // so Lidarr, reads the codec from the stream.
    let file = lofty::probe::Probe::open(path)?.guess_file_type()?.read()?;
    let tags = Tags::of(&file);
    let properties = file.properties();
    let duration = properties.duration().as_secs_f64();
    let some_or = |first: Option<String>, second: Option<String>| first.or(second);
    let mut tag = AudioTag {
        title: some_or(
            tags.text(ItemKey::TrackTitle),
            tags.text(ItemKey::TrackTitleSortOrder),
        ),
        performers: first_of(
            tags.texts(ItemKey::TrackArtist),
            tags.texts(ItemKey::TrackArtistSortOrder),
        ),
        album_artists: first_of(
            tags.texts(ItemKey::AlbumArtist),
            tags.texts(ItemKey::AlbumArtistSortOrder),
        ),
        track: tags.number(Accessor::track),
        track_count: tags.number(Accessor::track_total),
        album: some_or(
            tags.text(ItemKey::AlbumTitle),
            tags.text(ItemKey::AlbumTitleSortOrder),
        ),
        disc: tags.number(Accessor::disk),
        disc_count: tags.number(Accessor::disk_total),
        media: tags.single(ItemKey::OriginalMediaType),
        date: tags
            .text(ItemKey::RecordingDate)
            .as_deref()
            .and_then(parse_date),
        original_release_date: tags
            .text(ItemKey::OriginalReleaseDate)
            .as_deref()
            .and_then(parse_date),
        year: tags.number(|tag| {
            tag.date()
                .map(|date| u32::from(date.year))
                .filter(|year| plausible_year(*year))
        }),
        original_year: 0,
        publisher: some_or(tags.single(ItemKey::Label), tags.text(ItemKey::Publisher)),
        duration,
        genres: tags.texts(ItemKey::Genre),
        image_size: tags
            .0
            .iter()
            .find_map(|tag| tag.pictures().first())
            .map_or(0, |picture| picture.data().len() as u64),
        musicbrainz_release_country: tags.text(ItemKey::ReleaseCountry),
        musicbrainz_release_status: None,
        musicbrainz_release_type: tags.text(ItemKey::MusicBrainzReleaseType),
        musicbrainz_release_id: tags.text(ItemKey::MusicBrainzReleaseId),
        musicbrainz_artist_id: tags.text(ItemKey::MusicBrainzArtistId),
        musicbrainz_release_artist_id: tags.text(ItemKey::MusicBrainzReleaseArtistId),
        musicbrainz_release_group_id: tags.text(ItemKey::MusicBrainzReleaseGroupId),
        musicbrainz_track_id: tags.text(ItemKey::MusicBrainzTrackId),
        musicbrainz_recording_id: tags.text(ItemKey::MusicBrainzRecordingId),
        musicbrainz_album_comment: None,
        is_valid: true,
        quality: MusicQualityModel::default(),
        media_info: MediaInfo::default(),
    };
    tag.original_year = tag
        .original_release_date
        .map_or(0, |date| u32::try_from(date.year()).unwrap_or(0));
    let details = format_details(path, file.file_type());
    tag.musicbrainz_album_comment = details.album_comment;
    tag.musicbrainz_release_status = details.release_status;
    let description = details.description;
    let mut bitrate = i32::try_from(properties.audio_bitrate().unwrap_or(0)).unwrap_or(0);
    if bitrate == 0 {
        // TagLib can't read Opus's bitrate; neither may lofty.
        bitrate = estimate_bitrate(path, duration);
    }
    let bits = i32::from(properties.bit_depth().unwrap_or(0));
    tag.quality = parse_music_quality(
        &path.to_string_lossy(),
        description.as_deref(),
        bitrate,
        bits,
    );
    tag.media_info = MediaInfo {
        audio_format: description,
        audio_bitrate: bitrate,
        audio_channels: i32::from(properties.channels().unwrap_or(0)),
        audio_bits: bits,
        audio_sample_rate: i32::try_from(properties.sample_rate().unwrap_or(0)).unwrap_or(0),
    };
    Ok(tag)
}

/// A WMA file's tag: the attribute names Windows Media Player and
/// MusicBrainz Picard write, as TagLib maps them. The quality is read
/// from the path and the stream's bitrate, as Lidarr's for WMA.
fn from_asf(path: &Path, asf: &super::asf_tag::AsfTag) -> AudioTag {
    let number = |text: Option<String>| -> u32 {
        text.and_then(|text| {
            let digits: String = text
                .trim()
                .chars()
                .take_while(char::is_ascii_digit)
                .collect();
            digits.parse().ok()
        })
        .unwrap_or(0)
    };
    // `WM/PartOfSet` is "1" or "1/2".
    let part_of_set = asf.first("WM/PartOfSet").unwrap_or_default();
    let (disc, disc_count) = part_of_set
        .split_once('/')
        .map_or((part_of_set.as_str(), ""), |(disc, count)| (disc, count));
    let track = match number(asf.first("WM/TrackNumber")) {
        // `WM/Track` is the older, zero-based number.
        0 => asf
            .first("WM/Track")
            .and_then(|track| track.trim().parse::<u32>().ok())
            .map_or(0, |track| track + 1),
        track => track,
    };
    let original = asf
        .first("WM/OriginalReleaseTime")
        .or_else(|| asf.first("WM/OriginalReleaseYear"));
    let original_release_date = original.as_deref().and_then(parse_date);
    let bitrate = match i32::try_from(asf.bitrate).unwrap_or(0) {
        0 => estimate_bitrate(path, asf.duration),
        bitrate => bitrate,
    };
    let bits = i32::from(asf.bits);
    let performers = match asf.texts("Author") {
        texts if !texts.is_empty() => texts,
        _ => asf.author.iter().cloned().collect(),
    };
    AudioTag {
        title: asf.title.clone().or_else(|| asf.first("Title")),
        performers,
        album_artists: asf.texts("WM/AlbumArtist"),
        track,
        track_count: 0,
        album: asf.first("WM/AlbumTitle"),
        disc: number(Some(disc.to_owned())),
        disc_count: number(Some(disc_count.to_owned())),
        media: asf.first("WM/Media"),
        date: asf.first("WM/Year").as_deref().and_then(parse_date),
        original_release_date,
        year: Some(number(asf.first("WM/Year")))
            .filter(|year| plausible_year(*year))
            .unwrap_or(0),
        original_year: original_release_date.map_or_else(
            || {
                Some(number(original.clone()))
                    .filter(|year| plausible_year(*year))
                    .unwrap_or(0)
            },
            |date| u32::try_from(date.year()).unwrap_or(0),
        ),
        publisher: asf.first("WM/Publisher"),
        duration: asf.duration,
        genres: asf.texts("WM/Genre"),
        image_size: asf.bytes("WM/Picture").map_or(0, |bytes| bytes as u64),
        musicbrainz_release_country: asf.first("MusicBrainz/Album Release Country"),
        musicbrainz_release_status: asf.first("MusicBrainz/Album Status"),
        musicbrainz_release_type: asf.first("MusicBrainz/Album Type"),
        musicbrainz_release_id: asf.first("MusicBrainz/Album Id"),
        musicbrainz_artist_id: asf.first("MusicBrainz/Artist Id"),
        musicbrainz_release_artist_id: asf.first("MusicBrainz/Album Artist Id"),
        musicbrainz_release_group_id: asf.first("MusicBrainz/Release Group Id"),
        musicbrainz_track_id: asf.first("MusicBrainz/Release Track Id"),
        musicbrainz_recording_id: asf.first("MusicBrainz/Track Id"),
        musicbrainz_album_comment: asf.first("MusicBrainz/Album Comment"),
        is_valid: true,
        quality: parse_music_quality(&path.to_string_lossy(), None, bitrate, bits),
        media_info: MediaInfo {
            audio_format: None,
            audio_bitrate: bitrate,
            audio_channels: i32::from(asf.channels),
            audio_bits: bits,
            audio_sample_rate: i32::try_from(asf.sample_rate).unwrap_or(0),
        },
    }
}

fn first_of(first: Vec<String>, second: Vec<String>) -> Vec<String> {
    if first.is_empty() { second } else { first }
}

/// What .NET's `DateTime.TryParse` reads of a tag's date: a full date,
/// or a year and month (the first); a year alone is no date. A date
/// whose year isn't [`plausible_year`] is none.
fn parse_date(text: &str) -> Option<NaiveDate> {
    let date = text.get(..10).unwrap_or(text);
    NaiveDate::parse_from_str(date, "%Y-%m-%d")
        .or_else(|_| NaiveDate::parse_from_str(date, "%Y/%m/%d"))
        .ok()
        .or_else(|| NaiveDate::parse_from_str(&format!("{}-01", text.get(..7)?), "%Y-%m-%d").ok())
        .filter(|date| u32::try_from(date.year()).is_ok_and(plausible_year))
}

/// The earliest year a tag is believed: Lidarr's bound for an ID3 year
/// alone (`ReadId3Date`).
const EARLIEST_YEAR: u32 = 1860;

/// A tag's year from 1860 to next year, Lidarr's bound for an ID3 year
/// alone, here for every tag: taggers write `0001-01-01` for no date,
/// which would otherwise show as year 1 and beat the folder's year.
fn plausible_year(year: u32) -> bool {
    let next = u32::try_from(chrono::Utc::now().year() + 1).unwrap_or(u32::MAX);
    (EARLIEST_YEAR..=next).contains(&year)
}

/// Upstream's `EstimateBitrate`: the file's size over its duration, in
/// kbps (1024 bits); 0 when either is unknown.
fn estimate_bitrate(path: &Path, duration: f64) -> i32 {
    let Ok(metadata) = std::fs::metadata(path) else {
        return 0;
    };
    if duration <= 0.0 {
        return 0;
    }
    ((metadata.len() * 8) as f64 / (duration * 1024.0)) as i32
}

/// What a file kind's own tag and stream say beyond the common tag.
#[derive(Debug, Default)]
struct FormatDetails {
    /// TagLib's codec description, which Lidarr's quality parser reads
    /// (`MPEG Version 1 Audio, Layer 3 VBR`, `Flac Audio`, `MPEG-4 Audio
    /// (alac)`).
    description: Option<String>,
    album_comment: Option<String>,
    release_status: Option<String>,
}

/// The codec description of each kind, and the MusicBrainz album comment
/// and release status upstream reads from ID3v2 user text frames and
/// Vorbis comments (`lofty`'s common tag doesn't carry them).
fn format_details(path: &Path, file_type: FileType) -> FormatDetails {
    let described = |description: &str, details: Option<FormatDetails>| FormatDetails {
        description: Some(description.to_owned()),
        ..details.unwrap_or_default()
    };
    match file_type {
        FileType::Mpeg => mpeg_details(path).unwrap_or_default(),
        FileType::Mp4 => FormatDetails {
            description: mp4_description(path),
            ..FormatDetails::default()
        },
        FileType::Flac => described(
            "Flac Audio",
            read_concrete::<FlacFile>(path)
                .and_then(|file| file.vorbis_comments().map(vorbis_details)),
        ),
        FileType::Opus => described(
            "Opus Version 1 Audio",
            read_concrete::<OpusFile>(path).map(|file| vorbis_details(file.vorbis_comments())),
        ),
        FileType::Vorbis => described(
            "Vorbis Version 0 Audio",
            read_concrete::<VorbisFile>(path).map(|file| vorbis_details(file.vorbis_comments())),
        ),
        FileType::Speex => described("Speex Version 1 Audio", None),
        FileType::Aac => described("ADTS AAC", None),
        FileType::Aiff => described("AIFF Audio", None),
        FileType::Wav => described("PCM Audio", None),
        FileType::Ape => described("Monkey's Audio APE", None),
        FileType::WavPack => described("WavPack Audio", None),
        FileType::Mpc => described("MusePack Audio", None),
        FileType::Dsf | FileType::Dff => described("DSD Audio", None),
        _ => FormatDetails::default(),
    }
}

fn read_concrete<F: AudioFile>(path: &Path) -> Option<F> {
    let mut file = File::open(path).ok()?;
    F::read_from(&mut file, ParseOptions::new()).ok()
}

/// Upstream's Xiph fields, each when there is exactly one.
fn vorbis_details(comments: &VorbisComments) -> FormatDetails {
    let single = |key: &str| {
        let mut values = comments.get_all(key);
        let first = values.next()?;
        values.next().is_none().then(|| first.to_owned())
    };
    FormatDetails {
        description: None,
        album_comment: single("MUSICBRAINZ_ALBUMCOMMENT"),
        release_status: single("MUSICBRAINZ_ALBUMSTATUS").or_else(|| single("RELEASESTATUS")),
    }
}

fn mpeg_details(path: &Path) -> Option<FormatDetails> {
    let mpeg = read_concrete::<MpegFile>(path)?;
    let properties = mpeg.properties();
    let version = match properties.version() {
        MpegVersion::V1 => "1",
        MpegVersion::V2 => "2",
        MpegVersion::V2_5 => "2.5",
        _ => return None,
    };
    let layer = match properties.layer() {
        Layer::Layer1 => 1,
        Layer::Layer2 => 2,
        Layer::Layer3 => 3,
    };
    let vbr = if has_vbr_header(path) { " VBR" } else { "" };
    let user_text = |description: &str| {
        mpeg.id3v2()
            .and_then(|tag| tag.get_user_text(description))
            .map(str::to_owned)
    };
    Some(FormatDetails {
        description: Some(format!("MPEG Version {version} Audio, Layer {layer}{vbr}")),
        album_comment: user_text("MusicBrainz Album Comment"),
        release_status: user_text("MusicBrainz Album Status"),
    })
}

fn mp4_description(path: &Path) -> Option<String> {
    let mp4 = read_concrete::<Mp4File>(path)?;
    let properties = mp4.properties();
    let fourcc = if properties.is_drm_protected() {
        "drms"
    } else {
        match properties.codec() {
            Some(Mp4Codec::ALAC) => "alac",
            Some(Mp4Codec::FLAC) => "fLaC",
            _ => "mp4a",
        }
    };
    Some(format!("MPEG-4 Audio ({fourcc})"))
}

/// Whether the first MPEG frame carries a Xing or VBRI header, which
/// TagLib reports as " VBR" (a LAME `Info` header marks a CBR file).
fn has_vbr_header(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let mut start = 0u64;
    let mut id3 = [0u8; 10];
    if file.read_exact(&mut id3).is_ok() && &id3[..3] == b"ID3" {
        let size = id3[6..10]
            .iter()
            .fold(0u64, |size, byte| (size << 7) | u64::from(byte & 0x7f));
        let footer = if id3[5] & 0x10 == 0 { 0 } else { 10 };
        start = 10 + size + footer;
    }
    if file.seek(SeekFrom::Start(start)).is_err() {
        return false;
    }
    let mut buffer = Vec::new();
    if file.take(64 * 1024).read_to_end(&mut buffer).is_err() {
        return false;
    }
    let Some(frame) =
        (0..buffer.len().saturating_sub(4)).find(|&at| frame_header(&buffer[at..at + 4]).is_some())
    else {
        return false;
    };
    let Some(side_info) = frame_header(&buffer[frame..frame + 4]) else {
        return false;
    };
    let at = |offset: usize, magic: &[u8]| {
        buffer
            .get(frame + offset..frame + offset + 4)
            .is_some_and(|found| found == magic)
    };
    at(4 + side_info, b"Xing") || at(36, b"VBRI")
}

/// A valid MPEG audio frame header's side information size (bytes after
/// the header before a Xing header); `None` for anything else.
fn frame_header(bytes: &[u8]) -> Option<usize> {
    if bytes[0] != 0xff || bytes[1] & 0xe0 != 0xe0 {
        return None;
    }
    let version = (bytes[1] >> 3) & 0x03;
    let layer = (bytes[1] >> 1) & 0x03;
    let bitrate = bytes[2] >> 4;
    let sample_rate = (bytes[2] >> 2) & 0x03;
    if version == 1 || layer == 0 || bitrate == 0 || bitrate == 15 || sample_rate == 3 {
        return None;
    }
    let mono = bytes[3] >> 6 == 3;
    // Version bits 3 are MPEG 1.
    Some(match (version == 3, mono) {
        (true, false) => 32,
        (true, true) | (false, false) => 17,
        (false, true) => 9,
    })
}

/// Lidarr's `implicit operator ParsedTrackInfo` for what identification
/// reads: the album artist (else the first performer), the title cleaned
/// of featured artists, the country by `IsoCountries.Find`.
#[must_use]
pub fn file_track_info(tag: &AudioTag, country: impl Fn(&str) -> Option<String>) -> FileTrackInfo {
    if !tag.is_valid {
        return FileTrackInfo::default();
    }
    let artist = tag
        .album_artists
        .first()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| tag.performers.first())
        .cloned();
    FileTrackInfo {
        title: tag.title.clone(),
        clean_title: tag.title.as_deref().map(clean_track_title),
        artist_title: artist,
        album_title: tag.album.clone(),
        track_numbers: vec![i32::try_from(tag.track).unwrap_or(0)],
        disc_number: i32::try_from(tag.disc).unwrap_or(0),
        disc_count: i32::try_from(tag.disc_count).unwrap_or(0),
        country: tag.musicbrainz_release_country.as_deref().and_then(country),
        year: tag.year,
        label: tag.publisher.clone(),
        disambiguation: tag.musicbrainz_album_comment.clone(),
        album_mb_id: tag.musicbrainz_release_group_id.clone(),
        release_mb_id: tag.musicbrainz_release_id.clone(),
        recording_mb_id: tag.musicbrainz_recording_id.clone(),
        duration: tag.duration,
    }
}

/// Made-up audio files for tests.
#[cfg(test)]
pub(crate) mod test_files {
    use std::path::Path;

    /// A FLAC file of `seconds` at 44.1 kHz, 16 bits, stereo: the marker
    /// and a STREAMINFO block, no frames.
    pub(crate) fn flac(path: &Path, seconds: u64) {
        let mut bytes = b"fLaC".to_vec();
        bytes.extend([0x80, 0, 0, 34]);
        bytes.extend(4096u16.to_be_bytes());
        bytes.extend(4096u16.to_be_bytes());
        bytes.extend([0; 6]);
        let samples = 44_100 * seconds;
        let packed: u64 = (44_100 << 44) | (1 << 41) | (15 << 36) | samples;
        bytes.extend(packed.to_be_bytes());
        bytes.extend([0; 16]);
        std::fs::write(path, bytes).unwrap();
    }

    /// 50 frames of MPEG 1 Layer 3 at 128 kbps, 44.1 kHz, stereo; the
    /// first carrying a Xing header when `vbr`.
    pub(crate) fn mp3(path: &Path, vbr: bool) {
        let mut bytes = Vec::new();
        for index in 0..50 {
            let mut frame = vec![0u8; 417];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            if index == 0 && vbr {
                frame[36..40].copy_from_slice(b"Xing");
                frame[40..44].copy_from_slice(&3u32.to_be_bytes());
                frame[44..48].copy_from_slice(&50u32.to_be_bytes());
                frame[48..52].copy_from_slice(&(50u32 * 417).to_be_bytes());
            }
            bytes.extend(frame);
        }
        std::fs::write(path, bytes).unwrap();
    }

    /// An Ogg Opus stream of `seconds`, stereo: its `OpusHead`, an empty
    /// `OpusTags` and one audio page whose granule position ends it.
    pub(crate) fn opus(path: &Path, seconds: u64) {
        const PRE_SKIP: u16 = 312;
        let mut head = b"OpusHead".to_vec();
        head.extend([1, 2]);
        head.extend(PRE_SKIP.to_le_bytes());
        head.extend(48_000u32.to_le_bytes());
        // Output gain, then channel mapping family 0.
        head.extend([0, 0, 0]);
        let mut tags = b"OpusTags".to_vec();
        tags.extend(0u32.to_le_bytes());
        tags.extend(0u32.to_le_bytes());
        let end = u64::from(PRE_SKIP) + 48_000 * seconds;
        // Beginning of stream, then end of stream.
        let pages = [
            (2u8, 0u64, head),
            (0, 0, tags),
            (4, end, vec![0xfc, 0xff, 0xfe]),
        ];
        let mut bytes = Vec::new();
        for (sequence, (flags, granule, packet)) in (0u32..).zip(pages) {
            let mut page = b"OggS".to_vec();
            page.extend([0, flags]);
            page.extend(granule.to_le_bytes());
            page.extend(1u32.to_le_bytes());
            page.extend(sequence.to_le_bytes());
            page.extend([0; 4]);
            page.extend([1, u8::try_from(packet.len()).unwrap()]);
            page.extend(packet);
            let crc = ogg_crc(&page);
            page[22..26].copy_from_slice(&crc.to_le_bytes());
            bytes.extend(page);
        }
        std::fs::write(path, bytes).unwrap();
    }

    /// Ogg's page checksum: CRC-32, polynomial 0x04c11db7, unreflected.
    fn ogg_crc(bytes: &[u8]) -> u32 {
        let mut crc = 0u32;
        for byte in bytes {
            crc ^= u32::from(*byte) << 24;
            for _ in 0..8 {
                crc = if crc & 0x8000_0000 == 0 {
                    crc << 1
                } else {
                    (crc << 1) ^ 0x04c1_1db7
                };
            }
        }
        crc
    }
}

#[cfg(test)]
mod tests {
    use lofty::config::WriteOptions;
    use lofty::tag::{TagExt, TagType};

    use super::test_files::{flac, mp3, opus};
    use super::*;

    #[test]
    fn wma_attributes_map_as_taglibs() {
        use super::super::asf_tag::{AsfTag, Value};
        let text = |value: &str| vec![Value::Text(value.to_owned())];
        let asf = AsfTag {
            title: Some("High Voltage".to_owned()),
            author: Some("AC/DC".to_owned()),
            attributes: [
                ("WM/AlbumTitle", text("High Voltage")),
                ("WM/AlbumArtist", text("AC/DC")),
                ("WM/TrackNumber", vec![Value::Number(9)]),
                ("WM/PartOfSet", text("2/3")),
                ("WM/Year", text("1976")),
                ("WM/Genre", text("Rock")),
                ("MusicBrainz/Album Id", text("an-id")),
            ]
            .into_iter()
            .map(|(name, values)| (name.to_owned(), values))
            .collect(),
            duration: 255.5,
            channels: 2,
            sample_rate: 44_100,
            bitrate: 128,
            bits: 16,
        };
        let tag = from_asf(Path::new("/m/High Voltage/09 High Voltage.wma"), &asf);
        assert!(tag.is_valid, "read");
        assert_eq!(tag.title.as_deref(), Some("High Voltage"));
        assert_eq!(tag.performers, ["AC/DC"]);
        assert_eq!(tag.album_artists, ["AC/DC"]);
        assert_eq!(tag.album.as_deref(), Some("High Voltage"));
        assert_eq!((tag.track, tag.disc, tag.disc_count), (9, 2, 3));
        assert_eq!(tag.year, 1976);
        assert_eq!(tag.genres, ["Rock"]);
        assert_eq!(tag.musicbrainz_release_id.as_deref(), Some("an-id"));
        assert!((tag.duration - 255.5).abs() < f64::EPSILON, "the duration");
        assert_eq!(tag.media_info.audio_bitrate, 128);
        assert_eq!(
            tag.quality.quality,
            denkeeper_parser::music_quality::MusicQuality::WMA,
            "WMA by its extension"
        );
        let older = AsfTag {
            attributes: [("WM/Track".to_owned(), vec![Value::Number(0)])].into(),
            ..AsfTag::default()
        };
        assert_eq!(
            from_asf(Path::new("/m/01.wma"), &older).track,
            1,
            "the older WM/Track counts from zero"
        );
    }

    fn tag(tag_type: TagType) -> Tag {
        let mut tag = Tag::new(tag_type);
        tag.set_title("One (feat. Someone)".to_owned());
        tag.set_artist("Made Up Band".to_owned());
        tag.insert_text(ItemKey::AlbumArtist, "Made Up Band".to_owned());
        tag.set_album("First".to_owned());
        tag.set_track(2);
        tag.set_track_total(9);
        tag.set_disk(1);
        tag.insert_text(ItemKey::RecordingDate, "2001-03-04".to_owned());
        tag.insert_text(ItemKey::Label, "Made Up Records".to_owned());
        tag.insert_text(ItemKey::ReleaseCountry, "US".to_owned());
        tag.insert_text(ItemKey::MusicBrainzReleaseId, "release-1".to_owned());
        tag.insert_text(ItemKey::MusicBrainzRecordingId, "recording-2".to_owned());
        tag
    }

    fn country(value: &str) -> Option<String> {
        denkeeper_matching::iso_countries::find_iso_country(value).map(|c| c.name.to_owned())
    }

    #[test]
    fn flac_tags_and_quality_are_read() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("02 - One.flac");
        flac(&path, 30);
        tag(TagType::VorbisComments)
            .save_to_path(&path, WriteOptions::default())
            .unwrap();
        let read = read_audio_tag(&path);
        assert!(
            read.is_valid,
            "a FLAC file with Vorbis comments reads as a valid tag: {read:?}"
        );
        assert_eq!(read.title.as_deref(), Some("One (feat. Someone)"));
        assert_eq!(read.album_artists, ["Made Up Band"]);
        assert_eq!((read.track, read.track_count, read.disc), (2, 9, 1));
        assert_eq!(read.year, 2001);
        assert_eq!(read.date, NaiveDate::from_ymd_opt(2001, 3, 4));
        assert_eq!(read.publisher.as_deref(), Some("Made Up Records"));
        assert!((read.duration - 30.0).abs() < 0.01, "{}", read.duration);
        assert_eq!(read.media_info.audio_format.as_deref(), Some("Flac Audio"));
        // D182: as a track file's row keeps it, read back whole.
        assert_eq!(
            MediaInfo::from_json(&read.media_info.to_json()),
            read.media_info
        );
        assert_eq!(
            (
                read.media_info.audio_bits,
                read.media_info.audio_sample_rate
            ),
            (16, 44_100)
        );
        assert_eq!(read.quality.quality.name, "FLAC");
        let info = file_track_info(&read, country);
        assert_eq!(info.clean_title.as_deref(), Some("One"));
        assert_eq!(info.artist_title.as_deref(), Some("Made Up Band"));
        assert_eq!(info.track_numbers, [2]);
        assert_eq!(info.country.as_deref(), Some("United States"));
        assert_eq!(info.release_mb_id.as_deref(), Some("release-1"));
        assert_eq!(info.recording_mb_id.as_deref(), Some("recording-2"));
    }

    #[test]
    fn mp3_cbr_and_vbr_are_told_apart() {
        let folder = tempfile::tempdir().unwrap();
        for (vbr, description, quality) in [
            (false, "MPEG Version 1 Audio, Layer 3", "MP3-128"),
            (true, "MPEG Version 1 Audio, Layer 3 VBR", "MP3-VBR-V0"),
        ] {
            let path = folder.path().join(format!("track-{vbr}.mp3"));
            mp3(&path, vbr);
            tag(TagType::Id3v2)
                .save_to_path(&path, WriteOptions::default())
                .unwrap();
            let read = read_audio_tag(&path);
            assert!(read.is_valid, "{description}");
            assert_eq!(read.album.as_deref(), Some("First"));
            assert_eq!(read.musicbrainz_release_country.as_deref(), Some("US"));
            assert_eq!(read.media_info.audio_format.as_deref(), Some(description));
            assert_eq!(read.quality.quality.name, quality, "{description}");
        }
    }

    #[test]
    fn album_comments_and_statuses_come_from_the_formats_own_tags() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("one.flac");
        flac(&path, 10);
        let mut comments = lofty::ogg::tag::VorbisComments::default();
        comments.push("MUSICBRAINZ_ALBUMCOMMENT".to_owned(), "Deluxe".to_owned());
        comments.push("RELEASESTATUS".to_owned(), "official".to_owned());
        comments
            .save_to_path(&path, WriteOptions::default())
            .unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.musicbrainz_album_comment.as_deref(), Some("Deluxe"));
        assert_eq!(read.musicbrainz_release_status.as_deref(), Some("official"));
        assert_eq!(
            file_track_info(&read, country).disambiguation.as_deref(),
            Some("Deluxe")
        );

        let path = folder.path().join("one.mp3");
        mp3(&path, false);
        let mut id3 = lofty::id3::v2::Id3v2Tag::new();
        let _ = id3.insert_user_text("MusicBrainz Album Comment".to_owned(), "Deluxe".to_owned());
        let _ = id3.insert_user_text("MusicBrainz Album Status".to_owned(), "official".to_owned());
        id3.save_to_path(&path, WriteOptions::default()).unwrap();
        let read = read_audio_tag(&path);
        assert_eq!(read.musicbrainz_album_comment.as_deref(), Some("Deluxe"));
        assert_eq!(read.musicbrainz_release_status.as_deref(), Some("official"));
    }

    #[test]
    fn unreadable_files_take_their_quality_from_the_name() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("Made Up Band - First [FLAC].flac");
        std::fs::write(&path, b"not audio").unwrap();
        let read = read_audio_tag(&path);
        assert!(
            !read.is_valid,
            "a file that isn't audio reads as no valid tag"
        );
        assert_eq!(read.quality.quality.name, "FLAC");
        assert_eq!(file_track_info(&read, country), FileTrackInfo::default());
    }

    #[test]
    fn dates_read_as_dotnets() {
        assert_eq!(
            parse_date("2001-03-04"),
            NaiveDate::from_ymd_opt(2001, 3, 4)
        );
        assert_eq!(
            parse_date("2001-03-04T10:00:00"),
            NaiveDate::from_ymd_opt(2001, 3, 4)
        );
        assert_eq!(parse_date("2001-03"), NaiveDate::from_ymd_opt(2001, 3, 1));
        assert_eq!(parse_date("2001"), None);
        // Taggers write the first day of year 1 for no date.
        assert_eq!(parse_date("0001-01-01"), None);
        assert_eq!(parse_date("1859-12-31"), None);
        assert_eq!(
            parse_date("1860-01-01"),
            NaiveDate::from_ymd_opt(1860, 1, 1)
        );
    }

    #[test]
    fn opus_in_an_ogg_file_is_read_by_its_content() {
        let folder = tempfile::tempdir().unwrap();
        let written = folder.path().join("Made Up Song.opus");
        opus(&written, 30);
        tag(TagType::VorbisComments)
            .save_to_path(&written, WriteOptions::default())
            .unwrap();
        // As a Matroska extract names it: Opus under Vorbis's extension.
        let path = folder.path().join("Made Up Song.ogg");
        std::fs::rename(&written, &path).unwrap();
        let read = read_audio_tag(&path);
        assert!(
            read.is_valid,
            "Opus in an .ogg file reads as a valid tag: {read:?}"
        );
        assert_eq!(read.album_artists, ["Made Up Band"]);
        assert_eq!(read.album.as_deref(), Some("First"));
        assert!((read.duration - 30.0).abs() < 0.01, "{}", read.duration);
    }

    #[test]
    fn a_tag_year_before_1860_is_no_year() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("01 - One.flac");
        flac(&path, 30);
        let mut comments = VorbisComments::default();
        comments.push("DATE".to_owned(), "0001-01-01".to_owned());
        comments.push("ORIGINALDATE".to_owned(), "1980-01-01".to_owned());
        comments
            .save_to_path(&path, WriteOptions::default())
            .unwrap();
        let read = read_audio_tag(&path);
        assert!(
            read.is_valid,
            "the FLAC file reads as a valid tag: {read:?}"
        );
        assert_eq!((read.year, read.date), (0, None));
        assert_eq!(read.original_year, 1980);
    }
}
