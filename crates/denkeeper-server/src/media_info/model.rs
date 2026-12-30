//! Upstream's `MediaInfoModel`, read from ffprobe's JSON as Radarr's and
//! Sonarr's `VideoFileInfoReader` reads it through FFMpegCore (D241).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Radarr's `CURRENT_MEDIA_INFO_SCHEMA_REVISION` (Sonarr's 14 lacks only
/// `videoMultiViewCount`).
pub const SCHEMA_REVISION: i32 = 16;

/// Upstream's `HdrFormat`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HdrFormat {
    #[default]
    None,
    Pq10,
    Hdr10,
    Hdr10Plus,
    Hlg10,
    DolbyVision,
    DolbyVisionHdr10,
    DolbyVisionSdr,
    DolbyVisionHlg,
    DolbyVisionHdr10Plus,
}

/// Upstream's `MediaInfoAudioStreamModel`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AudioStream {
    /// ISO 639 code as the file has it; `und` when it has none.
    pub language: String,
    pub format: Option<String>,
    pub codec_id: Option<String>,
    pub profile: Option<String>,
    pub bitrate: i64,
    pub channels: i32,
    pub channel_positions: Option<String>,
    pub title: Option<String>,
}

/// Upstream's `MediaInfoSubtitleStreamModel`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SubtitleStream {
    pub language: String,
    pub format: Option<String>,
    pub title: Option<String>,
    pub forced: Option<bool>,
    pub hearing_impaired: Option<bool>,
}

/// Upstream's `MediaInfoModel`, without `RawStreamData` (ffprobe's whole
/// answer, which made upstream's file tables slow to read; D241).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MediaInfoModel {
    pub schema_revision: i32,
    pub container_format: Option<String>,
    pub video_format: Option<String>,
    #[serde(rename = "videoCodecID")]
    pub video_codec_id: Option<String>,
    pub video_profile: Option<String>,
    pub video_bitrate: i64,
    pub video_bit_depth: i32,
    pub video_multi_view_count: i32,
    pub video_colour_primaries: Option<String>,
    pub video_transfer_characteristics: Option<String>,
    pub video_hdr_format: HdrFormat,
    pub height: i32,
    pub width: i32,
    /// Seconds.
    pub run_time: f64,
    pub video_fps: f64,
    pub audio_streams: Vec<AudioStream>,
    pub subtitle_streams: Vec<SubtitleStream>,
    pub scan_type: Option<String>,
    /// The container's title tag: read for quality, not stored, as
    /// upstream's `[JsonIgnore]`.
    #[serde(skip)]
    pub title: Option<String>,
}

const HDR_PRIMARIES: &[&str] = &["bt2020"];
const HLG_TRANSFERS: &[&str] = &["arib-std-b67"];
const PQ_TRANSFERS: &[&str] = &["smpte2084"];
const DOVI_SIDE_DATA: &str = "DOVI configuration record";
const HDR10_PLUS_SIDE_DATA: &str = "HDR Dynamic Metadata SMPTE2094-40 (HDR10+)";
const MASTERING_SIDE_DATA: &str = "Mastering display metadata";
const LIGHT_LEVEL_SIDE_DATA: &str = "Content light level metadata";

/// A tag's value, its key matched without case (FFMpegCore's tags).
fn tag<'a>(object: &'a Value, key: &str) -> Option<&'a str> {
    object
        .get("tags")?
        .as_object()?
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(key))
        .and_then(|(_, value)| value.as_str())
}

fn text(object: &Value, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
}

fn integer(object: &Value, key: &str) -> Option<i64> {
    match object.get(key)? {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
}

/// ffprobe's seconds (`"1420.5"`), else a Matroska `DURATION` tag
/// (`"00:23:40.500000000"`).
fn duration(object: &Value) -> Option<f64> {
    let seconds = object
        .get("duration")
        .and_then(Value::as_str)
        .and_then(|text| text.trim().parse::<f64>().ok())
        .filter(|seconds| *seconds > 0.0);
    seconds.or_else(|| tag(object, "DURATION").and_then(clock_seconds))
}

fn clock_seconds(text: &str) -> Option<f64> {
    let mut parts = text.trim().split(':');
    let hours: f64 = parts.next()?.parse().ok()?;
    let minutes: f64 = parts.next()?.parse().ok()?;
    let seconds: f64 = parts.next()?.parse().ok()?;
    (parts.next().is_none()).then_some(hours * 3600.0 + minutes * 60.0 + seconds)
}

/// Upstream's `GetBitrate`: the stream's, else its `BPS` tag.
fn bitrate(stream: &Value) -> i64 {
    integer(stream, "bit_rate")
        .filter(|rate| *rate > 0)
        .or_else(|| tag(stream, "BPS").and_then(|text| text.trim().parse().ok()))
        .unwrap_or_default()
}

/// `"24000/1001"` as a number; 0 when unreadable.
fn frame_rate(text: Option<&str>) -> f64 {
    let Some((numerator, denominator)) = text.and_then(|text| text.split_once('/')) else {
        return 0.0;
    };
    match (numerator.parse::<f64>(), denominator.parse::<f64>()) {
        (Ok(numerator), Ok(denominator)) if denominator > 0.0 => numerator / denominator,
        _ => 0.0,
    }
}

fn streams<'a>(analysis: &'a Value, kind: &str) -> Vec<&'a Value> {
    analysis
        .get("streams")
        .and_then(Value::as_array)
        .map(|streams| {
            streams
                .iter()
                .filter(|stream| stream.get("codec_type").and_then(Value::as_str) == Some(kind))
                .collect()
        })
        .unwrap_or_default()
}

/// Upstream's `GetPrimaryVideoStream`: the first, past cover images
/// (`mjpeg`, `png`) when there are several; with its place among the
/// video streams, for `-select_streams v:N`.
pub fn primary_video(analysis: &Value) -> Option<(usize, &Value)> {
    let video = streams(analysis, "video");
    if video.len() > 1
        && let Some(found) = video.iter().position(|stream| {
            !matches!(
                stream.get("codec_name").and_then(Value::as_str),
                Some("mjpeg" | "png")
            )
        })
    {
        return Some((found, video[found]));
    }
    video.first().map(|stream| (0, *stream))
}

/// The primary audio stream has no channel layout: upstream reads the
/// file again with a larger probe.
#[must_use]
pub fn needs_deeper_probe(analysis: &Value) -> bool {
    streams(analysis, "audio")
        .first()
        .and_then(|stream| text(stream, "channel_layout"))
        .is_none()
}

/// Whether the video looks like PQ, for which upstream reads the first
/// frame's side data to tell the HDR formats apart.
#[must_use]
pub fn needs_frames(model: &MediaInfoModel) -> bool {
    model
        .video_transfer_characteristics
        .as_deref()
        .is_some_and(|transfer| PQ_TRANSFERS.contains(&transfer))
}

fn side_data(object: &Value) -> impl Iterator<Item = &Value> {
    object
        .get("side_data_list")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

fn find_side_data<'a>(list: &[&'a Value], name: &str) -> Option<&'a Value> {
    list.iter().copied().find(|item| {
        item.get("side_data_type")
            .and_then(Value::as_str)
            .is_some_and(|kind| kind.eq_ignore_ascii_case(name))
    })
}

/// Upstream's `GetHdrFormat`.
#[must_use]
pub fn hdr_format(
    bit_depth: i32,
    primaries: Option<&str>,
    transfer: Option<&str>,
    side_data: &[&Value],
) -> HdrFormat {
    if bit_depth < 10 {
        return HdrFormat::None;
    }
    if let Some(dovi) = find_side_data(side_data, DOVI_SIDE_DATA) {
        let plus = find_side_data(side_data, HDR10_PLUS_SIDE_DATA).is_some();
        let hdr10 = if plus {
            HdrFormat::DolbyVisionHdr10Plus
        } else {
            HdrFormat::DolbyVisionHdr10
        };
        return match integer(dovi, "dv_bl_signal_compatibility_id") {
            Some(1 | 6) => hdr10,
            Some(2) => HdrFormat::DolbyVisionSdr,
            Some(4) => HdrFormat::DolbyVisionHlg,
            _ => HdrFormat::DolbyVision,
        };
    }
    let (Some(primaries), Some(transfer)) = (primaries, transfer) else {
        return HdrFormat::None;
    };
    if !HDR_PRIMARIES.contains(&primaries)
        || !(HLG_TRANSFERS.contains(&transfer) || PQ_TRANSFERS.contains(&transfer))
    {
        return HdrFormat::None;
    }
    if HLG_TRANSFERS.contains(&transfer) {
        return HdrFormat::Hlg10;
    }
    if find_side_data(side_data, HDR10_PLUS_SIDE_DATA).is_some() {
        return HdrFormat::Hdr10Plus;
    }
    if find_side_data(side_data, MASTERING_SIDE_DATA).is_some()
        || find_side_data(side_data, LIGHT_LEVEL_SIDE_DATA).is_some()
    {
        return HdrFormat::Hdr10;
    }
    HdrFormat::Pq10
}

/// The model of ffprobe's `-show_format -show_streams` answer, as
/// upstream's `GetMediaInfo` builds it. `bit_depth_of` gives a pixel
/// format's smallest component depth (ffprobe's `-show_pixel_formats`);
/// `frames` is the `-show_frames` answer read for PQ video.
#[must_use]
pub fn from_probe(
    analysis: &Value,
    frames: Option<&Value>,
    bit_depth_of: impl Fn(&str) -> Option<i32>,
) -> MediaInfoModel {
    let null = Value::Null;
    let format = analysis.get("format").unwrap_or(&null);
    let video = primary_video(analysis).map(|(_, stream)| stream);
    let audio = streams(analysis, "audio");
    let video_text = |key: &str| video.and_then(|stream| text(stream, key));
    let video_bit_depth = video
        .and_then(|stream| stream.get("pix_fmt").and_then(Value::as_str))
        .and_then(&bit_depth_of)
        .unwrap_or(8);
    let dimension = |key: &str| {
        video
            .and_then(|stream| integer(stream, key))
            .and_then(|value| i32::try_from(value).ok())
            .unwrap_or_default()
    };
    // Upstream's `GetBestRuntime`: the video's, else the first audio
    // stream's, else the container's.
    let run_time = video
        .and_then(duration)
        .or_else(|| audio.first().copied().and_then(duration))
        .or_else(|| duration(format))
        .unwrap_or_default();
    let titled = |stream: &Value| {
        tag(stream, "title")
            .or_else(|| tag(stream, "name"))
            .map(str::trim)
            .filter(|title| !title.is_empty())
            .map(str::to_owned)
    };
    let audio_streams = audio
        .iter()
        .map(|stream| AudioStream {
            language: tag(stream, "language")
                .map(str::trim)
                .filter(|language| !language.is_empty())
                .unwrap_or("und")
                .to_owned(),
            format: text(stream, "codec_name"),
            codec_id: text(stream, "codec_tag_string"),
            profile: text(stream, "profile"),
            bitrate: bitrate(stream),
            channels: integer(stream, "channels")
                .and_then(|channels| i32::try_from(channels).ok())
                .unwrap_or_default(),
            channel_positions: text(stream, "channel_layout"),
            title: titled(stream),
        })
        .collect();
    let disposition = |stream: &Value, key: &str| {
        stream
            .get("disposition")
            .and_then(|disposition| integer(disposition, key))
            .map(|flag| flag != 0)
    };
    let subtitle_streams = streams(analysis, "subtitle")
        .into_iter()
        .filter_map(|stream| {
            let language = tag(stream, "language")
                .map(str::trim)
                .filter(|language| !language.is_empty())?;
            Some(SubtitleStream {
                language: language.to_owned(),
                format: text(stream, "codec_name"),
                title: titled(stream),
                forced: disposition(stream, "forced"),
                hearing_impaired: disposition(stream, "hearing_impaired"),
            })
        })
        .collect();
    let primaries = video_text("color_primaries");
    let transfer = video_text("color_transfer");
    let mut sides: Vec<&Value> = video
        .map(|stream| side_data(stream).collect())
        .unwrap_or_default();
    if let Some(first) = frames
        .and_then(|frames| frames.get("frames"))
        .and_then(Value::as_array)
        .and_then(|frames| frames.first())
    {
        sides.extend(side_data(first));
    }
    MediaInfoModel {
        schema_revision: SCHEMA_REVISION,
        container_format: text(format, "format_name"),
        video_format: video_text("codec_name"),
        video_codec_id: video_text("codec_tag_string"),
        video_profile: video_text("profile"),
        video_bitrate: video.map(bitrate).unwrap_or_default(),
        video_bit_depth,
        video_multi_view_count: if video
            .and_then(|stream| tag(stream, "stereo_mode"))
            .is_some()
        {
            2
        } else {
            1
        },
        video_hdr_format: hdr_format(
            video_bit_depth,
            primaries.as_deref(),
            transfer.as_deref(),
            &sides,
        ),
        video_colour_primaries: primaries,
        video_transfer_characteristics: transfer,
        height: dimension("height"),
        width: dimension("width"),
        run_time,
        video_fps: frame_rate(video.and_then(|stream| stream.get("r_frame_rate")?.as_str())),
        audio_streams,
        subtitle_streams,
        scan_type: Some(
            match video.and_then(|stream| stream.get("field_order")?.as_str()) {
                Some("tt" | "bb" | "tb" | "bt") => "Interlaced",
                _ => "Progressive",
            }
            .to_owned(),
        ),
        title: tag(format, "title").map(str::to_owned),
    }
}

/// Each pixel format's smallest component depth, from ffprobe's
/// `-show_pixel_formats` answer.
#[must_use]
pub fn pixel_depths(answer: &Value) -> Vec<(String, i32)> {
    answer
        .get("pixel_formats")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|format| {
            let name = format.get("name")?.as_str()?.to_owned();
            let depth = format
                .get("components")?
                .as_array()?
                .iter()
                .filter_map(|component| integer(component, "bit_depth"))
                .min()?;
            Some((name, i32::try_from(depth).ok()?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use serde_json::json;

    use super::*;

    fn depth(format: &str) -> Option<i32> {
        match format {
            "yuv420p" => Some(8),
            "yuv420p10le" => Some(10),
            _ => None,
        }
    }

    /// A fictional film: 10-bit HEVC behind a cover image, English and
    /// Japanese audio, one titled subtitle and one without a language.
    fn film() -> Value {
        json!({
            "streams": [
                {"index": 0, "codec_type": "video", "codec_name": "mjpeg", "width": 600, "height": 900},
                {"index": 1, "codec_type": "video", "codec_name": "hevc", "codec_tag_string": "[0][0][0][0]",
                 "profile": "Main 10", "width": 1920, "height": 800, "pix_fmt": "yuv420p10le",
                 "r_frame_rate": "24000/1001", "field_order": "progressive",
                 "color_primaries": "bt709", "color_transfer": "bt709",
                 "tags": {"BPS": "4500000", "DURATION": "01:30:15.500000000"}},
                {"index": 2, "codec_type": "audio", "codec_name": "opus", "channels": 6,
                 "channel_layout": "5.1", "bit_rate": "384000", "tags": {"language": "eng"}},
                {"index": 3, "codec_type": "audio", "codec_name": "aac", "channels": 2,
                 "channel_layout": "stereo", "tags": {"LANGUAGE": "jpn", "title": " Director Commentary "}},
                {"index": 4, "codec_type": "subtitle", "codec_name": "ass",
                 "disposition": {"forced": 1, "hearing_impaired": 0},
                 "tags": {"language": "eng", "title": "Signs"}},
                {"index": 5, "codec_type": "subtitle", "codec_name": "subrip"}
            ],
            "format": {"format_name": "matroska,webm", "duration": "5415.6",
                       "tags": {"title": "A Fictional Film 2001 1080p BluRay"}}
        })
    }

    #[test]
    fn a_probe_reads_as_upstreams_model() {
        let model = from_probe(&film(), None, depth);
        assert_eq!(
            (model.width, model.height, model.video_bit_depth),
            (1920, 800, 10),
            "the HEVC stream, not the cover: {model:?}"
        );
        assert_eq!(model.video_format.as_deref(), Some("hevc"), "{model:?}");
        assert_eq!(model.video_bitrate, 4_500_000, "the BPS tag: {model:?}");
        assert!(
            (model.run_time - 5415.5).abs() < 0.01,
            "the video's DURATION tag first: {model:?}"
        );
        assert!(
            (model.video_fps - 23.976).abs() < 0.001,
            "24000/1001: {model:?}"
        );
        assert_eq!(model.scan_type.as_deref(), Some("Progressive"), "{model:?}");
        assert_eq!(model.video_multi_view_count, 1, "{model:?}");
        assert_eq!(
            model.container_format.as_deref(),
            Some("matroska,webm"),
            "{model:?}"
        );
        assert_eq!(
            model.title.as_deref(),
            Some("A Fictional Film 2001 1080p BluRay"),
            "{model:?}"
        );
        let languages: Vec<&str> = model
            .audio_streams
            .iter()
            .map(|stream| stream.language.as_str())
            .collect();
        assert_eq!(languages, ["eng", "jpn"], "tag keys match without case");
        assert_eq!(model.audio_streams[0].bitrate, 384_000, "{model:?}");
        assert_eq!(
            model.audio_streams[1].title.as_deref(),
            Some("Director Commentary"),
            "titles are trimmed"
        );
        assert_eq!(
            model.subtitle_streams,
            vec![SubtitleStream {
                language: "eng".to_owned(),
                format: Some("ass".to_owned()),
                title: Some("Signs".to_owned()),
                forced: Some(true),
                hearing_impaired: Some(false),
            }],
            "a subtitle without a language is left out"
        );
        assert_eq!(model.video_hdr_format, HdrFormat::None, "BT.709 is SDR");
        assert!(!needs_frames(&model), "only PQ is read frame by frame");
        assert!(!needs_deeper_probe(&film()), "the first audio has a layout");
    }

    #[test]
    fn the_stored_model_leaves_the_title_out_and_reads_back() {
        let model = from_probe(&film(), None, depth);
        let stored = serde_json::to_value(&model).unwrap();
        assert!(
            stored.get("title").is_none(),
            "upstream's [JsonIgnore]: {stored}"
        );
        assert_eq!(
            stored["videoCodecID"], "[0][0][0][0]",
            "upstream's name: {stored}"
        );
        let back: MediaInfoModel = serde_json::from_value(stored).unwrap();
        assert_eq!(
            back,
            MediaInfoModel {
                title: None,
                ..model
            }
        );
    }

    #[test]
    fn missing_parts_fall_back_as_upstreams() {
        let bare = json!({
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 720, "height": 480,
                 "pix_fmt": "unknownfmt", "field_order": "tt"},
                {"codec_type": "audio", "codec_name": "ac3", "duration": "60.0"}
            ],
            "format": {"duration": "61.0"}
        });
        let model = from_probe(&bare, None, depth);
        assert_eq!(model.video_bit_depth, 8, "an unknown pixel format is 8-bit");
        assert!(
            (model.run_time - 60.0).abs() < 0.01,
            "no video duration: the audio's: {model:?}"
        );
        assert_eq!(model.scan_type.as_deref(), Some("Interlaced"), "{model:?}");
        assert_eq!(model.audio_streams[0].language, "und", "no language tag");
        assert!(needs_deeper_probe(&bare), "no channel layout");
        assert_eq!(model.video_fps, 0.0, "no frame rate");
    }

    #[test]
    fn hdr_formats_are_told_apart_as_upstreams() {
        let dovi = json!({"side_data_type": "DOVI configuration record", "dv_bl_signal_compatibility_id": 1});
        let plus = json!({"side_data_type": "HDR Dynamic Metadata SMPTE2094-40 (HDR10+)"});
        let mastering = json!({"side_data_type": "Mastering display metadata"});
        let pq = (Some("bt2020"), Some("smpte2084"));
        // Bit depth, colour primaries and transfer, side data, the answer.
        type Case<'a> = (
            i32,
            (Option<&'a str>, Option<&'a str>),
            Vec<&'a Value>,
            HdrFormat,
        );
        let cases: Vec<Case<'_>> = vec![
            (8, pq, vec![&mastering], HdrFormat::None),
            (10, pq, vec![&dovi, &plus], HdrFormat::DolbyVisionHdr10Plus),
            (10, pq, vec![&dovi], HdrFormat::DolbyVisionHdr10),
            (10, pq, vec![&plus], HdrFormat::Hdr10Plus),
            (10, pq, vec![&mastering], HdrFormat::Hdr10),
            (10, pq, vec![], HdrFormat::Pq10),
            (
                10,
                (Some("bt2020"), Some("arib-std-b67")),
                vec![],
                HdrFormat::Hlg10,
            ),
            (
                10,
                (Some("bt709"), Some("smpte2084")),
                vec![],
                HdrFormat::None,
            ),
        ];
        for (depth, (primaries, transfer), side, expected) in cases {
            assert_eq!(
                hdr_format(depth, primaries, transfer, &side),
                expected,
                "{depth}-bit {primaries:?} {transfer:?} {side:?}"
            );
        }
        let sdr = json!({"side_data_type": "DOVI configuration record", "dv_bl_signal_compatibility_id": 2});
        assert_eq!(
            hdr_format(10, None, None, &[&sdr]),
            HdrFormat::DolbyVisionSdr
        );
    }

    #[test]
    fn a_pq_videos_first_frame_settles_its_format() {
        let mut film = film();
        film["streams"][1]["color_primaries"] = json!("bt2020");
        film["streams"][1]["color_transfer"] = json!("smpte2084");
        let first = from_probe(&film, None, depth);
        assert!(needs_frames(&first), "PQ asks for a frame");
        assert_eq!(first.video_hdr_format, HdrFormat::Pq10);
        let frames = json!({"frames": [{"side_data_list": [
            {"side_data_type": "Content light level metadata"}]}]});
        let read = from_probe(&film, Some(&frames), depth);
        assert_eq!(read.video_hdr_format, HdrFormat::Hdr10, "{read:?}");
        assert_eq!(
            primary_video(&film).map(|(index, _)| index),
            Some(1),
            "-select_streams v:1, past the cover"
        );
    }

    #[test]
    fn pixel_formats_give_their_smallest_depth() {
        let answer = json!({"pixel_formats": [
            {"name": "yuv420p", "components": [{"bit_depth": 8}, {"bit_depth": 8}]},
            {"name": "p010le", "components": [{"bit_depth": 10}, {"bit_depth": 10}]},
            {"name": "pal8"}
        ]});
        assert_eq!(
            pixel_depths(&answer),
            vec![("yuv420p".to_owned(), 8), ("p010le".to_owned(), 10)],
            "a format without components is left out"
        );
    }
}
