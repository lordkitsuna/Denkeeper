//! Lidarr's `FileNameBuilder`, `FileNameSampleService` and
//! `FileNameValidation` for tracks (D177): track file names and artist
//! folders from Lidarr's naming settings. Ported from Lidarr (GPLv3,
//! Copyright Team Lidarr).

use std::sync::LazyLock;

use denkeeper_parser::music_quality_parser::{Codec, parse_codec};
use denkeeper_parser::upstream_regex::{Options, UpstreamRegex};

use crate::file_name_builder::{
    Escape, MAX_FILE_NAME_BYTES, MAX_FILE_PATH_BYTES, NamingFormatError, SEASON_EPISODE_PATTERN,
    distinct_titles, episode_title, replace_number_token, replace_token, truncate,
};
use crate::naming_config::{ColonReplacement, NamingConfig};
use crate::naming_input::NamingFormat;
use crate::title_forms;
use crate::token_match::Tokens;

static TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<escaped>\{\{|\}\})|\{(?<prefix>[- ._\[(]*)(?<token>(?:[a-z0-9]+)(?:(?<separator>[- ._]+)(?:[a-z0-9]+))?)(?::(?<customFormat>[ a-z0-9+-]+(?<![- ])))?(?<suffix>[- ._)\]]*)\}",
        Options::IGNORE_CASE,
    )
});
static TRACK: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(?<track>\{track(?:\:0+)?})", Options::IGNORE_CASE));
static MEDIUM: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"(?<medium>\{medium(?:\:0+)?})", Options::IGNORE_CASE));
// Lidarr's, with `SortName` beside it (D191); `SortName` has no `The`
// form, as there is no such token (D192).
static ARTIST_NAME: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<token>\{(?:Artist)(?<separator>[- ._])(?:(Clean)?Name(The)?|SortName)(?::(?<customFormat>[0-9-]+))?\})",
        Options::IGNORE_CASE,
    )
});
static SORT_NAME_TOKEN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"\{Artist[- ._]SortName(?::[0-9-]+)?\}",
        Options::IGNORE_CASE,
    )
});
static TRACK_TITLE: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(?<token>\{(?:Track)(?<separator>[- ._])(Clean)?Title(?::(?<customFormat>[0-9-]+))?\})",
        Options::IGNORE_CASE,
    )
});
static ORIGINAL_TOKEN: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(
        r"(\{original[- ._](?:title|filename)\})",
        Options::IGNORE_CASE,
    )
});
static TRIM_SEPARATORS: LazyLock<UpstreamRegex> =
    LazyLock::new(|| UpstreamRegex::fixed(r"[- ._]+$", Options::NONE));
static MULTI_PART_CLEANUP: LazyLock<UpstreamRegex> = LazyLock::new(|| {
    UpstreamRegex::fixed(r"(?:\(\d+\)|(Part|Pt\.?)\s?\d+)$", Options::IGNORE_CASE)
});

/// Lidarr's `NamingConfig`; the API sends the colon replacement's number
/// (0 to 4: Lidarr has no custom replacement).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicNamingConfig {
    pub rename_tracks: bool,
    pub replace_illegal_characters: bool,
    pub colon_replacement: ColonReplacement,
    pub standard_track_format: String,
    pub multi_disc_track_format: String,
    pub artist_folder_format: String,
}

impl Default for MusicNamingConfig {
    /// Lidarr's `NamingConfig.Default`.
    fn default() -> Self {
        Self {
            rename_tracks: false,
            replace_illegal_characters: true,
            colon_replacement: ColonReplacement::Smart,
            standard_track_format: "{Album Title} ({Release Year})/{Artist Name} - {Album Title} - {track:00} - {Track Title}".to_owned(),
            multi_disc_track_format: "{Album Title} ({Release Year})/{Medium Format} {medium:00}/{Artist Name} - {Album Title} - {track:00} - {Track Title}".to_owned(),
            artist_folder_format: "{Artist Name}".to_owned(),
        }
    }
}

impl MusicNamingConfig {
    /// The shows' config with these cleaning rules, for the shared helpers.
    fn cleaning(&self) -> NamingConfig {
        NamingConfig {
            replace_illegal_characters: self.replace_illegal_characters,
            colon_replacement: self.colon_replacement,
            ..NamingConfig::default()
        }
    }
}

/// The artist fields naming reads (Lidarr's `Artist` and its metadata).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingArtist {
    pub name: String,
    /// MusicBrainz's sort name (`Beatles, The`), for `{Artist SortName}`
    /// (D191); empty reads as the name.
    pub sort_name: String,
    pub disambiguation: Option<String>,
    pub genres: Vec<String>,
    pub foreign_artist_id: String,
}

/// The album fields naming reads.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingAlbum {
    pub title: String,
    pub disambiguation: Option<String>,
    /// Lidarr's primary type name (`Album`, `EP`).
    pub album_type: String,
    /// Its secondary type names (`Live`, `Compilation`), for
    /// `{Album SecondaryTypes}` (D191).
    pub secondary_types: Vec<String>,
    pub genres: Vec<String>,
    pub foreign_album_id: String,
    /// `None` when the release date is unknown.
    pub release_year: Option<i32>,
}

/// A medium of the release (Lidarr's `Medium`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingMedium {
    pub number: i32,
    pub name: String,
    pub format: String,
}

/// A track the file holds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingTrack {
    pub title: String,
    pub absolute_track_number: i32,
    pub medium_number: i32,
    /// The track's own artist (various artists' albums); `None` names the
    /// album's.
    pub artist: Option<NamingArtist>,
}

/// The audio stream (Lidarr's `MediaInfoModel`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingAudio {
    /// TagLib's codec description.
    pub format: String,
    /// Kilobits per second.
    pub bitrate: i32,
    pub channels: i32,
    pub bits: i32,
    /// Hertz.
    pub sample_rate: i32,
}

/// The track file (Lidarr's `TrackFile`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct NamingTrackFile {
    pub path: String,
    pub scene_name: Option<String>,
    pub release_group: Option<String>,
    /// The quality definition's title (`FLAC`).
    pub quality_title: String,
    pub revision_version: i32,
    pub revision_is_repack: bool,
    /// `None` when none was read.
    pub audio: Option<NamingAudio>,
}

/// What a track file's name is built from.
#[derive(Debug, Clone, Copy)]
pub struct TrackNameInput<'a> {
    pub config: &'a MusicNamingConfig,
    pub artist: &'a NamingArtist,
    pub album: &'a NamingAlbum,
    /// The release's media.
    pub media: &'a [NamingMedium],
    pub tracks: &'a [NamingTrack],
    pub file: &'a NamingTrackFile,
    pub formats: &'a [NamingFormat],
}

/// Lidarr's `MediaInfoFormatter.CodecNames` over `ParseCodec`.
#[must_use]
pub fn audio_codec_name(format: &str) -> &'static str {
    match parse_codec(format) {
        Codec::Mp1 => "MP1",
        Codec::Mp2 => "MP2",
        Codec::Aac => "AAC",
        Codec::Alac => "ALAC",
        Codec::Ape => "APE",
        Codec::Flac => "FLAC",
        Codec::Mp3Cbr | Codec::Mp3Vbr => "MP3",
        Codec::Ogg => "OGG",
        Codec::Opus => "OPUS",
        Codec::Wav => "PCM",
        Codec::WavPack => "WavPack",
        Codec::Dsd => "DSD",
        Codec::Wma => "WMA",
        Codec::Unknown => "Unknown",
    }
}

/// Lidarr's `FormatAudioSampleRate`: kilohertz as .NET's `0.#`.
#[must_use]
pub fn audio_sample_rate(hertz: i32) -> String {
    let rate = format!("{:.1}", f64::from(hertz) / 1000.0);
    format!("{}kHz", rate.strip_suffix(".0").unwrap_or(&rate))
}

/// Lidarr's `BuildTrackFileName`: the file's name with `extension`,
/// folders from the format joined by `/`; the original title when
/// renaming is off.
///
/// # Errors
/// A track format is empty while renaming is on.
pub fn build_track_file_name(
    input: &TrackNameInput<'_>,
    extension: &str,
) -> Result<String, NamingFormatError> {
    build_within(input, extension, MAX_FILE_PATH_BYTES)
}

/// Lidarr's `BuildTrackFilePath`: the name under the artist's folder,
/// fitted to the path's longest.
///
/// # Errors
/// As [`build_track_file_name`].
pub fn build_track_file_path(
    input: &TrackNameInput<'_>,
    artist_path: &str,
    extension: &str,
) -> Result<String, NamingFormatError> {
    let remaining = MAX_FILE_PATH_BYTES.saturating_sub(artist_path.len() + 1);
    let name = build_within(input, extension, remaining)?;
    Ok(format!("{}/{name}", artist_path.trim_end_matches('/')))
}

fn build_within(
    input: &TrackNameInput<'_>,
    extension: &str,
    max_path: usize,
) -> Result<String, NamingFormatError> {
    let config = input.config;
    if !config.rename_tracks {
        return Ok(format!("{}{extension}", original_title(input.file)));
    }
    if config.standard_track_format.trim().is_empty()
        || config.multi_disc_track_format.trim().is_empty()
    {
        return Err(NamingFormatError(
            "Standard and Multi track formats cannot be empty",
        ));
    }
    let pattern = if input.media.len() > 1 {
        &config.multi_disc_track_format
    } else {
        &config.standard_track_format
    };
    // Lidarr orders by release and track number; one release's tracks by
    // their position.
    let mut tracks = input.tracks.to_vec();
    tracks.sort_by_key(|track| (track.medium_number, track.absolute_track_number));
    let Some(first) = tracks.first() else {
        return Ok(format!("{}{extension}", original_title(input.file)));
    };
    let cleaning = config.cleaning();
    let pieces: Vec<&str> = pattern
        .split(['\\', '/'])
        .filter(|piece| !piece.is_empty())
        .collect();
    let mut components = Vec::with_capacity(pieces.len());
    for (index, piece) in pieces.iter().enumerate() {
        let piece = TRACK.replace_with(piece, |found| {
            replace_number_token(found.value("track"), first.absolute_track_number)
        });
        let piece = MEDIUM.replace_with(&piece, |found| {
            replace_number_token(found.value("medium"), first.medium_number)
        });
        let mut tokens = Tokens::default();
        add_artist_tokens(&mut tokens, input.artist);
        add_album_tokens(&mut tokens, input.album);
        let medium = input
            .media
            .iter()
            .find(|medium| medium.number == first.medium_number);
        tokens.text(
            "{Medium Name}",
            medium.map(|medium| medium.name.clone()).unwrap_or_default(),
        );
        tokens.text(
            "{Medium Format}",
            medium
                .map(|medium| medium.format.clone())
                .unwrap_or_default(),
        );
        add_track_artist_tokens(&mut tokens, first.artist.as_ref().unwrap_or(input.artist));
        tokens.set("{Track Title}", |_| None);
        tokens.set("{Track CleanTitle}", |_| None);
        add_file_tokens(&mut tokens, input.file);
        add_quality_tokens(&mut tokens, input.file);
        add_media_info_tokens(&mut tokens, input.file);
        add_custom_format_tokens(&mut tokens, input.formats);

        let component = replace_tokens(&piece, &tokens, &cleaning, Escape::Yes);
        let component = component.trim();
        let mut max_segment = MAX_FILE_NAME_BYTES.min(max_path);
        if index == pieces.len() - 1 {
            max_segment = max_segment.saturating_sub(extension.len());
        }
        let max_title = i64::try_from(max_segment).unwrap_or(i64::MAX)
            - i64::try_from(length_without_track_title(component, &cleaning)).unwrap_or(0);
        let titles = track_titles(&tracks);
        let clean_titles: Vec<String> = titles
            .iter()
            .map(|title| title_forms::clean_title(title))
            .collect();
        tokens.set("{Track Title}", move |m| {
            Some(episode_title(&titles, "+", max_title, m))
        });
        tokens.set("{Track CleanTitle}", move |m| {
            Some(episode_title(&clean_titles, "and", max_title, m))
        });
        let component = replace_tokens(component, &tokens, &cleaning, Escape::No);
        let component = title_forms::collapse_separators(component.trim());
        let component = TRIM_SEPARATORS.replace_all(&component, "");
        let component = component.replace("{ellipsis}", "...");
        let component = title_forms::replace_reserved_device_names(&component);
        if !component.trim().is_empty() {
            components.push(component);
        }
    }
    Ok(format!("{}{extension}", components.join("/")))
}

/// Lidarr's `GetArtistFolder`: the folder (or folders, `/` between) the
/// artist folder format names.
#[must_use]
pub fn artist_folder(config: &MusicNamingConfig, artist: &NamingArtist) -> String {
    let mut tokens = Tokens::default();
    add_artist_tokens(&mut tokens, artist);
    let cleaning = config.cleaning();
    let mut components = Vec::new();
    for piece in config
        .artist_folder_format
        .split(['\\', '/'])
        .filter(|piece| !piece.is_empty())
    {
        let component = replace_tokens(piece, &tokens, &cleaning, Escape::No);
        let component = title_forms::clean_folder_name(&component);
        let component = title_forms::replace_reserved_device_names(&component);
        let component = component.replace("{ellipsis}", "...");
        if !component.trim().is_empty() {
            components.push(component);
        }
    }
    components.join("/")
}

fn add_artist_tokens<'a>(tokens: &mut Tokens<'a>, artist: &'a NamingArtist) {
    let name = artist.name.as_str();
    tokens.set("{Artist Name}", move |m| Some(truncate(name, m)));
    tokens.set("{Artist CleanName}", move |m| {
        Some(truncate(&title_forms::clean_title(name), m))
    });
    tokens.set("{Artist NameThe}", move |m| {
        Some(truncate(&title_forms::title_the(name), m))
    });
    tokens.set("{Artist CleanNameThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(name), m))
    });
    // Denkeeper's own (D191; Lidarr #590): folders by sort name.
    let sort_name = if artist.sort_name.trim().is_empty() {
        name
    } else {
        artist.sort_name.as_str()
    };
    tokens.set("{Artist SortName}", move |m| Some(truncate(sort_name, m)));
    tokens.text(
        "{Artist Genre}",
        artist.genres.first().cloned().unwrap_or_default(),
    );
    tokens.text(
        "{Artist NameFirstCharacter}",
        first_character(&title_forms::title_the(name)),
    );
    tokens.text("{Artist MbId}", artist.foreign_artist_id.clone());
    if let Some(disambiguation) = &artist.disambiguation {
        tokens.text("{Artist Disambiguation}", disambiguation.clone());
    }
}

/// Lidarr's `TitleFirstCharacter`; an empty name (which throws there) is
/// `_`.
fn first_character(title: &str) -> String {
    if title.is_empty() {
        "_".to_owned()
    } else {
        title_forms::title_first_character(title)
    }
}

fn add_album_tokens<'a>(tokens: &mut Tokens<'a>, album: &'a NamingAlbum) {
    let title = album.title.as_str();
    tokens.set("{Album Title}", move |m| Some(truncate(title, m)));
    tokens.set("{Album CleanTitle}", move |m| {
        Some(truncate(&title_forms::clean_title(title), m))
    });
    tokens.set("{Album TitleThe}", move |m| {
        Some(truncate(&title_forms::title_the(title), m))
    });
    tokens.set("{Album CleanTitleThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(title), m))
    });
    tokens.text("{Album Type}", album.album_type.clone());
    // Denkeeper's own (D191; Lidarr #1024, #3520): the primary type by
    // its name, the secondary ones joined; empty for an album with none.
    tokens.text("{Album PrimaryType}", album.album_type.clone());
    tokens.text("{Album SecondaryTypes}", album.secondary_types.join(", "));
    tokens.text(
        "{Album Genre}",
        album.genres.first().cloned().unwrap_or_default(),
    );
    tokens.text("{Album MbId}", album.foreign_album_id.clone());
    if let Some(disambiguation) = &album.disambiguation {
        tokens.text("{Album Disambiguation}", disambiguation.clone());
    }
    tokens.text(
        "{Release Year}",
        album
            .release_year
            .map_or_else(|| "Unknown".to_owned(), |year| year.to_string()),
    );
}

fn add_track_artist_tokens<'a>(tokens: &mut Tokens<'a>, artist: &'a NamingArtist) {
    let name = artist.name.as_str();
    tokens.set("{Track ArtistName}", move |m| Some(truncate(name, m)));
    tokens.set("{Track ArtistCleanName}", move |m| {
        Some(truncate(&title_forms::clean_title(name), m))
    });
    tokens.set("{Track ArtistNameThe}", move |m| {
        Some(truncate(&title_forms::title_the(name), m))
    });
    tokens.set("{Track ArtistCleanNameThe}", move |m| {
        Some(truncate(&title_forms::clean_title_the(name), m))
    });
    tokens.text("{Track ArtistMbId}", artist.foreign_artist_id.clone());
}

fn add_file_tokens<'a>(tokens: &mut Tokens<'a>, file: &'a NamingTrackFile) {
    tokens.text("{Original Title}", original_title(file));
    tokens.text("{Original Filename}", original_file_name(file));
    let group = file
        .release_group
        .as_deref()
        .filter(|group| !group.trim().is_empty());
    tokens.set("{Release Group}", move |m| {
        Some(match group {
            Some(group) => truncate(group, m),
            None => m.default_value("Lidarr"),
        })
    });
}

fn add_quality_tokens(tokens: &mut Tokens<'_>, file: &NamingTrackFile) {
    let proper = if file.revision_version > 1 {
        if file.revision_is_repack {
            "Repack"
        } else {
            "Proper"
        }
    } else {
        ""
    };
    tokens.text("{Quality Full}", file.quality_title.clone());
    tokens.text("{Quality Title}", file.quality_title.clone());
    tokens.text("{Quality Proper}", proper.to_owned());
}

fn add_media_info_tokens(tokens: &mut Tokens<'_>, file: &NamingTrackFile) {
    let Some(audio) = &file.audio else {
        return;
    };
    tokens.text(
        "{MediaInfo AudioCodec}",
        audio_codec_name(&audio.format).to_owned(),
    );
    tokens.text(
        "{MediaInfo AudioChannels}",
        if audio.channels > 0 {
            format!("{}.0", audio.channels)
        } else {
            String::new()
        },
    );
    tokens.text(
        "{MediaInfo AudioBitRate}",
        format!("{} kbps", audio.bitrate),
    );
    tokens.text(
        "{MediaInfo AudioBitsPerSample}",
        if audio.bits == 0 {
            String::new()
        } else {
            format!("{}bit", audio.bits)
        },
    );
    tokens.text(
        "{MediaInfo AudioSampleRate}",
        audio_sample_rate(audio.sample_rate),
    );
}

fn add_custom_format_tokens<'a>(tokens: &mut Tokens<'a>, formats: &'a [NamingFormat]) {
    tokens.set("{Custom Formats}", move |_| {
        let names: Vec<&str> = formats
            .iter()
            .filter(|format| format.include_when_renaming)
            .map(|format| format.name.as_str())
            .collect();
        Some(names.join(" "))
    });
    tokens.set("{Custom Format}", move |m| {
        Some(m.custom_format.as_deref().map_or_else(String::new, |name| {
            formats
                .iter()
                .find(|format| format.include_when_renaming && format.name == name)
                .map_or_else(String::new, |format| format.name.clone())
        }))
    });
}

/// Lidarr's `GetOriginalTitle`: the scene name, else the file's name.
fn original_title(file: &NamingTrackFile) -> String {
    match file
        .scene_name
        .as_deref()
        .filter(|name| !name.trim().is_empty())
    {
        Some(scene) => scene.to_owned(),
        None => original_file_name(file),
    }
}

/// Lidarr's `GetOriginalFileName`: the file's name without its
/// extension.
fn original_file_name(file: &NamingTrackFile) -> String {
    let name = file.path.rsplit(['/', '\\']).next().unwrap_or_default();
    match name.rfind('.') {
        Some(dot) => name[..dot].to_owned(),
        None => name.to_owned(),
    }
}

/// Lidarr's `GetTrackTitles`: one track's title, or several tracks'
/// titles with "(1)" and "Part 2" endings gone, once each.
fn track_titles(tracks: &[NamingTrack]) -> Vec<String> {
    let titles: Vec<&str> = tracks.iter().map(|track| track.title.as_str()).collect();
    distinct_titles(&titles, &MULTI_PART_CLEANUP)
}

fn length_without_track_title(pattern: &str, config: &NamingConfig) -> usize {
    let mut tokens = Tokens::default();
    tokens.text("{Track Title}", String::new());
    tokens.text("{Track CleanTitle}", String::new());
    tokens.text("{ellipsis}", "...".to_owned());
    replace_tokens(pattern, &tokens, config, Escape::No).len()
}

fn replace_tokens(
    pattern: &str,
    tokens: &Tokens<'_>,
    config: &NamingConfig,
    escape: Escape,
) -> String {
    TITLE.replace_with(pattern, |found| {
        replace_token(found, tokens, config, escape)
    })
}

/// Lidarr's `BasicNamingConfig` as its `GetBasicNamingConfig` reads the
/// standard format: only a season and episode pattern (which track
/// formats don't have) fills it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BasicMusicNaming {
    pub include_artist_name: bool,
    pub include_album_title: bool,
    pub include_quality: bool,
    pub replace_spaces: bool,
    pub separator: Option<String>,
}

#[must_use]
pub fn basic_naming(config: &MusicNamingConfig) -> BasicMusicNaming {
    let format = &config.standard_track_format;
    let Some(last) = SEASON_EPISODE_PATTERN
        .captures_all(format)
        .into_iter()
        .last()
    else {
        return BasicMusicNaming::default();
    };
    let mut basic = BasicMusicNaming {
        separator: Some(last.value("separator").to_owned()),
        ..BasicMusicNaming::default()
    };
    for found in TITLE.captures_all(format) {
        if found.value("separator") != " " {
            basic.replace_spaces = true;
        }
        // Lidarr reads the token group, which has no brace: these never
        // match.
        let token = found.value("token").to_lowercase();
        basic.include_artist_name |= token.starts_with("{artist");
        basic.include_album_title |= token.starts_with("{album");
        basic.include_quality |= token.starts_with("{quality");
    }
    basic
}

/// Lidarr's `FileNameSampleService`: "The Artist Name" (US Rock Band),
/// "The Album Title" released this year, track 3 "Track Title (1)", MP3-256
/// Proper by RlsGrp, formats "Surround Sound" and "x264", FLAC media info.
struct Sample {
    artist: NamingArtist,
    album: NamingAlbum,
    track: NamingTrack,
    file: NamingTrackFile,
    formats: Vec<NamingFormat>,
}

fn sample(year: i32) -> Sample {
    let artist = NamingArtist {
        name: "The Artist Name".to_owned(),
        sort_name: "Artist Name, The".to_owned(),
        disambiguation: Some("US Rock Band".to_owned()),
        genres: vec!["Pop".to_owned()],
        foreign_artist_id: "db92a151-1ac2-438b-bc43-b82e149ddd50".to_owned(),
    };
    Sample {
        artist: artist.clone(),
        album: NamingAlbum {
            title: "The Album Title".to_owned(),
            disambiguation: Some("The Best Album".to_owned()),
            album_type: "Album".to_owned(),
            secondary_types: vec!["Live".to_owned()],
            genres: vec!["Rock".to_owned()],
            foreign_album_id: "082c6aff-a7cc-36e0-a960-35a578ecd937".to_owned(),
            release_year: Some(year),
        },
        track: NamingTrack {
            title: "Track Title (1)".to_owned(),
            absolute_track_number: 3,
            medium_number: 1,
            artist: Some(artist),
        },
        file: NamingTrackFile {
            path: "/music/Artist.Name.Album.Name.TrackNum.Track.Title.MP3256.mp3".to_owned(),
            scene_name: Some("Artist.Name.Album.Name.TrackNum.Track.Title.MP3256".to_owned()),
            release_group: Some("RlsGrp".to_owned()),
            quality_title: "MP3-256".to_owned(),
            revision_version: 2,
            revision_is_repack: false,
            audio: Some(NamingAudio {
                format: "Flac Audio".to_owned(),
                bitrate: 875,
                channels: 2,
                bits: 24,
                sample_rate: 44_100,
            }),
        },
        formats: vec![
            NamingFormat {
                name: "Surround Sound".to_owned(),
                include_when_renaming: true,
            },
            NamingFormat {
                name: "x264".to_owned(),
                include_when_renaming: true,
            },
        ],
    }
}

/// Lidarr's `GetStandardTrackSample` (one medium) or
/// `GetMultiDiscTrackSample` (two); empty when a format is.
#[must_use]
pub fn track_sample(config: &MusicNamingConfig, multi_disc: bool, year: i32) -> String {
    let Sample {
        artist,
        album,
        track,
        file,
        formats,
    } = sample(year);
    let mut media = vec![NamingMedium {
        number: 1,
        name: "First Years".to_owned(),
        format: "CD".to_owned(),
    }];
    if multi_disc {
        media.push(NamingMedium {
            number: 2,
            name: "Second Best".to_owned(),
            format: "CD".to_owned(),
        });
    }
    let input = TrackNameInput {
        config,
        artist: &artist,
        album: &album,
        media: &media,
        tracks: std::slice::from_ref(&track),
        file: &file,
        formats: &formats,
    };
    build_track_file_name(&input, "").unwrap_or_default()
}

/// Lidarr's `GetArtistFolderSample`.
#[must_use]
pub fn artist_folder_sample(config: &MusicNamingConfig) -> String {
    artist_folder(config, &sample(0).artist)
}

/// Lidarr's `ValidStandardTrackFormatValidator`: a track title and number,
/// or an original title or file name.
#[must_use]
pub fn is_valid_track_format(format: &str) -> bool {
    (TRACK_TITLE.is_match(format) && TRACK.is_match(format)) || ORIGINAL_TOKEN.is_match(format)
}

/// Lidarr's artist folder rule: an artist name token.
#[must_use]
pub fn is_valid_artist_folder_format(format: &str) -> bool {
    ARTIST_NAME.is_match(format)
}

/// Whether the artist folder format reads MusicBrainz's sort name
/// (`{Artist SortName}`, any separator or case): a folder that can't be
/// built from the artist's name alone (D192).
#[must_use]
pub fn artist_folder_uses_sort_name(config: &MusicNamingConfig) -> bool {
    SORT_NAME_TOKEN.is_match(&config.artist_folder_format)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renaming() -> MusicNamingConfig {
        MusicNamingConfig {
            rename_tracks: true,
            ..MusicNamingConfig::default()
        }
    }

    #[test]
    fn the_default_samples_are_lidarrs() {
        let config = renaming();
        assert_eq!(
            track_sample(&config, false, 2026),
            "The Album Title (2026)/The Artist Name - The Album Title - 03 - Track Title (1)"
        );
        assert_eq!(
            track_sample(&config, true, 2026),
            "The Album Title (2026)/CD 01/The Artist Name - The Album Title - 03 - Track Title (1)"
        );
        assert_eq!(artist_folder_sample(&config), "The Artist Name");
        assert_eq!(
            track_sample(&MusicNamingConfig::default(), false, 2026),
            "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256",
            "not renaming: the original title"
        );
    }

    #[test]
    fn tokens_read_the_file_and_its_audio() {
        let config = MusicNamingConfig {
            standard_track_format: "{Artist CleanNameThe} - {track:000} [{Quality Full} {Quality Proper}] {MediaInfo AudioCodec} {MediaInfo AudioChannels} {MediaInfo AudioBitsPerSample} {MediaInfo AudioSampleRate} {MediaInfo AudioBitRate} [{Release Group}] {Custom Formats} {Album Type} {Artist Genre} {Album Genre} {ARTIST DISAMBIGUATION} {artist mbid}".to_owned(),
            ..renaming()
        };
        assert_eq!(
            track_sample(&config, false, 2026),
            "Artist Name, The - 003 [MP3-256 Proper] FLAC 2.0 24bit 44.1kHz 875 kbps [RlsGrp] Surround Sound x264 Album Pop Rock US ROCK BAND db92a151-1ac2-438b-bc43-b82e149ddd50"
        );
        let original = MusicNamingConfig {
            standard_track_format: "{Original Filename}".to_owned(),
            ..renaming()
        };
        assert_eq!(
            track_sample(&original, false, 2026),
            "Artist.Name.Album.Name.TrackNum.Track.Title.MP3256"
        );
    }

    /// Artist folders by sort name (D191): the token, and the folder
    /// rule taking it.
    #[test]
    fn artist_folders_by_sort_name() {
        let config = MusicNamingConfig {
            artist_folder_format: "{Artist SortName}".to_owned(),
            ..renaming()
        };
        assert!(
            is_valid_artist_folder_format(&config.artist_folder_format),
            "the sort name names an artist folder"
        );
        assert!(
            is_valid_artist_folder_format("{Artist.SortName}"),
            "the dotted sort name token names an artist folder"
        );
        assert!(
            is_valid_artist_folder_format("{Artist NameThe}"),
            "the name with The moved names an artist folder"
        );
        assert!(
            !is_valid_artist_folder_format("{Artist SortNameThe}"),
            "no such token: it would name no folder (D192)"
        );
        assert!(
            !is_valid_artist_folder_format("{Artist CleanSortName}"),
            "Lidarr has no clean sort name token"
        );
        assert!(
            artist_folder_uses_sort_name(&config),
            "a sort name format is seen as using the sort name"
        );
        assert!(
            !artist_folder_uses_sort_name(&renaming()),
            "the default artist folder does not use the sort name"
        );
        assert_eq!(artist_folder_sample(&config), "Artist Name, The");
        let unsorted = NamingArtist {
            name: "Solo".to_owned(),
            ..NamingArtist::default()
        };
        assert_eq!(
            artist_folder(&config, &unsorted),
            "Solo",
            "no sort name: the name"
        );
    }

    /// The album's primary and secondary types as their own tokens
    /// (D191).
    #[test]
    fn album_types_have_their_own_tokens() {
        let config = MusicNamingConfig {
            standard_track_format:
                "{Album PrimaryType} - {Album SecondaryTypes} - {track:00} {Track Title}".to_owned(),
            ..renaming()
        };
        assert_eq!(
            track_sample(&config, false, 2026),
            "Album - Live - 03 Track Title (1)"
        );
        assert!(
            is_valid_track_format(&config.standard_track_format),
            "the album type tokens make a valid track format"
        );
    }

    #[test]
    fn long_titles_are_shortened_to_fit() {
        let config = MusicNamingConfig {
            standard_track_format: "{track:00} - {Track Title}".to_owned(),
            ..renaming()
        };
        let artist = NamingArtist {
            name: "Artist".to_owned(),
            ..NamingArtist::default()
        };
        let album = NamingAlbum::default();
        let tracks = [NamingTrack {
            title: "x".repeat(300),
            absolute_track_number: 1,
            medium_number: 1,
            artist: None,
        }];
        let input = TrackNameInput {
            config: &config,
            artist: &artist,
            album: &album,
            media: &[],
            tracks: &tracks,
            file: &NamingTrackFile::default(),
            formats: &[],
        };
        let name = build_track_file_name(&input, ".flac").unwrap();
        assert_eq!(name.len(), 255);
        assert!(name.ends_with("x....flac"), "{name}");
        let empty = MusicNamingConfig {
            multi_disc_track_format: String::new(),
            ..config.clone()
        };
        assert_eq!(
            build_track_file_name(
                &TrackNameInput {
                    config: &empty,
                    ..input
                },
                ".flac"
            ),
            Err(NamingFormatError(
                "Standard and Multi track formats cannot be empty"
            ))
        );
    }

    #[test]
    fn folders_and_formats_follow_lidarrs_rules() {
        let config = MusicNamingConfig {
            artist_folder_format:
                "{Artist NameFirstCharacter}/{Artist Name}: {Artist Disambiguation}".to_owned(),
            ..renaming()
        };
        assert_eq!(
            artist_folder_sample(&config),
            "A/The Artist Name: US Rock Band",
            "only the tokens' values are cleaned"
        );
        assert!(
            is_valid_track_format("{track} {Track Title}"),
            "a track number and title make a valid track format"
        );
        assert!(
            is_valid_track_format("{Original Title}"),
            "an Original Title alone makes a valid track format"
        );
        assert!(
            !is_valid_track_format("{Track Title}"),
            "a title without a track number names no unique file"
        );
        assert!(
            is_valid_artist_folder_format("{Artist CleanNameThe}"),
            "the clean name with The moved names an artist folder"
        );
        assert!(
            !is_valid_artist_folder_format("{Album Title}"),
            "an artist folder needs an artist token"
        );
        assert_eq!(basic_naming(&config), BasicMusicNaming::default());
        assert_eq!(audio_sample_rate(48_000), "48kHz");
    }
}
