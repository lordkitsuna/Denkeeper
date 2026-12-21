//! A track file's place by the naming settings (Lidarr's
//! `BuildTrackFilePath` over a stored or imported file; D177), shared by
//! imports and renames.

use std::path::{Path, PathBuf};

use denkeeper_db::music::{MusicQualityDefinitionRow, ReleaseNaming, TrackFileRow};
use denkeeper_organizer::NamingFormat;
use denkeeper_organizer::track_file_name_builder::{
    MusicNamingConfig, NamingAudio, NamingTrackFile, TrackNameInput, build_track_file_path,
};
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::quality_profile::QualityProfile;
use serde_json::Value;

use crate::music_import::music_import_decision::stored_quality;
use crate::music_search::music_decision::track_file_formats;

/// What naming a file reads besides the file and its release.
#[derive(Clone, Copy)]
pub(crate) struct TrackNaming<'a> {
    pub config: &'a MusicNamingConfig,
    pub definitions: &'a [MusicQualityDefinitionRow],
    pub formats: &'a [CustomFormat],
    /// The artist's profile, for the `{Custom Formats}` token; none
    /// matches without it.
    pub profile: Option<&'a QualityProfile>,
}

/// The audio tokens' input from a file's stored media info; `None` when
/// it holds nothing.
#[must_use]
pub(crate) fn naming_audio(media_info: &Value) -> Option<NamingAudio> {
    let number = |key: &str| {
        media_info[key]
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .unwrap_or(0)
    };
    let audio = NamingAudio {
        format: media_info["audioFormat"]
            .as_str()
            .unwrap_or_default()
            .to_owned(),
        bitrate: number("audioBitrate"),
        channels: number("audioChannels"),
        bits: number("audioBits"),
        sample_rate: number("audioSampleRate"),
    };
    (audio != NamingAudio::default()).then_some(audio)
}

/// `file`'s place in `release` (Lidarr's `BuildTrackFilePath` with the
/// file's extension, for the file's tracks); `None` when the formats are
/// empty.
#[must_use]
pub(crate) fn track_file_path(
    naming: TrackNaming<'_>,
    release: &ReleaseNaming,
    file: &TrackFileRow,
) -> Option<PathBuf> {
    let tracks: Vec<_> = release
        .tracks
        .iter()
        .filter(|(id, _)| file.track_ids.contains(id))
        .map(|(_, track)| track.clone())
        .collect();
    let quality = stored_quality(file);
    let quality_title = naming
        .definitions
        .iter()
        .find(|definition| definition.quality == file.quality_id)
        .map_or_else(
            || quality.quality.name.to_owned(),
            |definition| definition.title.clone(),
        );
    let naming_file = NamingTrackFile {
        path: file.path.clone(),
        scene_name: file.scene_name.clone(),
        release_group: file.release_group.clone(),
        quality_title,
        revision_version: i32::from(file.revision_version),
        revision_is_repack: file.revision_is_repack,
        audio: naming_audio(&file.media_info),
    };
    let names: Vec<NamingFormat> = match naming.profile {
        Some(profile) => {
            let (matched, _) = track_file_formats(profile, naming.formats, file);
            matched
                .iter()
                .filter_map(|(id, _)| naming.formats.iter().find(|format| format.id == *id))
                .map(|format| NamingFormat {
                    name: format.name.clone(),
                    include_when_renaming: format.include_when_renaming,
                })
                .collect()
        }
        None => Vec::new(),
    };
    let extension = Path::new(&file.path)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy()))
        .unwrap_or_default();
    let input = TrackNameInput {
        config: naming.config,
        artist: &release.artist,
        album: &release.album,
        media: &release.media,
        tracks: &tracks,
        file: &naming_file,
        formats: &names,
    };
    build_track_file_path(&input, &release.artist_path, &extension)
        .ok()
        .map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stored_media_info_names_audio() {
        assert_eq!(naming_audio(&json!({"audioBitrate": 0})), None);
        let audio = naming_audio(&json!({"audioFormat": "FLAC", "audioBitrate": 900,
                                          "audioChannels": 2, "audioBits": 16,
                                          "audioSampleRate": 44100}))
        .unwrap();
        assert_eq!(
            (audio.format.as_str(), audio.bitrate, audio.sample_rate),
            ("FLAC", 900, 44100)
        );
    }
}
