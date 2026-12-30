//! What media info tells an import (D241): Radarr's and Sonarr's
//! `AugmentQualityFromMediaInfo` and `AugmentLanguageFromMediaInfo`,
//! which are the same for both.

use crate::media_info::model::MediaInfoModel;

/// The resolution the video's size names (upstream's thresholds, either
/// side enough); `None` without a size.
#[must_use]
pub fn resolution(media: &MediaInfoModel) -> Option<i32> {
    let (width, height) = (media.width, media.height);
    if width >= 3200 || height >= 2100 {
        Some(2160)
    } else if width >= 1800 || height >= 1000 {
        Some(1080)
    } else if width >= 1200 || height >= 700 {
        Some(720)
    } else if width >= 1000 || height >= 560 {
        Some(576)
    } else if width > 0 && height > 0 {
        Some(480)
    } else {
        None
    }
}

/// The container's title, trimmed, when it has one: upstream reads its
/// source (and Radarr its modifier) as a release name.
#[must_use]
pub fn title(media: &MediaInfoModel) -> Option<&str> {
    media
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
}

/// The audio streams' language codes, once each in stream order, past
/// commentary tracks.
#[must_use]
pub fn audio_languages(media: &MediaInfoModel) -> Vec<&str> {
    let mut codes: Vec<&str> = Vec::new();
    for stream in &media.audio_streams {
        let commentary = stream
            .title
            .as_deref()
            .is_some_and(|title| title.to_lowercase().contains("commentary"));
        if commentary {
            tracing::trace!(language = %stream.language, "audio language of a commentary ignored");
            continue;
        }
        if !codes.contains(&stream.language.as_str()) {
            codes.push(&stream.language);
        }
    }
    codes
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media_info::model::AudioStream;

    fn sized(width: i32, height: i32) -> MediaInfoModel {
        MediaInfoModel {
            width,
            height,
            ..MediaInfoModel::default()
        }
    }

    #[test]
    fn a_videos_size_names_its_resolution_as_upstreams() {
        let cases = [
            ((3840, 1600), Some(2160)),
            ((1920, 800), Some(1080)),
            ((1440, 1080), Some(1080)),
            ((1280, 534), Some(720)),
            ((1024, 432), Some(576)),
            ((720, 480), Some(480)),
            ((0, 0), None),
        ];
        for ((width, height), expected) in cases {
            assert_eq!(
                resolution(&sized(width, height)),
                expected,
                "{width}x{height}"
            );
        }
    }

    #[test]
    fn audio_languages_skip_commentary_and_repeats() {
        let stream = |language: &str, title: Option<&str>| AudioStream {
            language: language.to_owned(),
            title: title.map(str::to_owned),
            ..AudioStream::default()
        };
        let media = MediaInfoModel {
            audio_streams: vec![
                stream("jpn", None),
                stream("eng", Some("English COMMENTARY")),
                stream("eng", Some("English 5.1")),
                stream("jpn", Some("Japanese 2.0")),
            ],
            ..MediaInfoModel::default()
        };
        assert_eq!(audio_languages(&media), ["jpn", "eng"]);
        assert_eq!(title(&MediaInfoModel::default()), None, "no title");
    }
}
