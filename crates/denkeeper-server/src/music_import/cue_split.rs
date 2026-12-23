//! Single-file albums with a cue sheet (D191, 21e): the image cut into
//! one FLAC file a track, losslessly, and tagged from the sheet, so the
//! import identifies and places them as any album's tracks. Pure Rust:
//! symphonia decodes the image (FLAC, WAV or AIFF), `flacenc` encodes
//! each track a frame at a time straight to disk, lofty writes the tags.
//! Blocking: callers use `spawn_blocking`.

use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use denkeeper_parser::cue_sheet::{CueSheet, CueTrack, decode_cue_text, parse_cue_sheet};
use flacenc::bitsink::ByteSink;
use flacenc::component::{BitRepr, Stream};
use flacenc::config::Encoder;
use flacenc::error::{Verified, Verify};
use flacenc::source::{Context, Fill, FrameBuf};
use lofty::config::WriteOptions;
use lofty::ogg::tag::VorbisComments;
use lofty::tag::TagExt;
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

use crate::import::media_files::FoundFile;
use crate::naming::clean_file_name;

/// The folder, beside an image, its tracks are cut into while they are
/// imported; a dot keeps the listings from finding them as downloads.
pub const STAGING_FOLDER: &str = ".denkeeper-split";

/// The image formats cut: lossless ones symphonia decodes. Monkey's
/// Audio, WavPack and TTA images, and lossy ones, are left whole.
const SPLIT_EXTENSIONS: [&str; 4] = ["flac", "wav", "aif", "aiff"];

/// An image a cue sheet cuts into two or more tracks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CueImage {
    pub cue: PathBuf,
    /// The audio file, as the download's listing found it.
    pub image: FoundFile,
    /// The sheet's album fields; its files are left empty.
    pub album: CueSheet,
    pub tracks: Vec<CueTrack>,
}

impl CueImage {
    /// Where its tracks are cut to: [`STAGING_FOLDER`] beside it, one
    /// folder an image.
    #[must_use]
    pub fn staging(&self) -> PathBuf {
        let folder = self.image.path.parent().unwrap_or_else(|| Path::new(""));
        let stem = self.image.path.file_stem().map_or_else(
            || "image".to_owned(),
            |stem| stem.to_string_lossy().into_owned(),
        );
        folder.join(STAGING_FOLDER).join(clean_file_name(&stem))
    }
}

/// Why an image wasn't cut.
#[derive(Debug, thiserror::Error)]
pub enum SplitError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("the image can't be decoded: {0}")]
    Decode(String),
    #[error("a track can't be encoded: {0}")]
    Encode(String),
    #[error("a track can't be tagged: {0}")]
    Tag(String),
    #[error("{0}-bit audio isn't cut")]
    Depth(u32),
    #[error("track {0} starts past the image's end")]
    PastEnd(u32),
}

impl From<DecodeError> for SplitError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error.to_string())
    }
}

/// The images `cues` (cue sheets under the download) cut, among `found`
/// (its audio files): each sheet's `FILE` with two or more audio tracks
/// whose audio is in `found` and of a kind that is cut. A `FILE` is
/// matched by name, ignoring case, else by its stem (sheets often name
/// the `.wav` a rip was made from beside a `.flac`). Sheets that can't
/// be read are logged and left out.
#[must_use]
pub fn find_cue_images(cues: &[PathBuf], found: &[FoundFile]) -> Vec<CueImage> {
    let mut images = Vec::new();
    for cue in cues {
        let sheet = match fs::read(cue).map(|bytes| parse_cue_sheet(&decode_cue_text(&bytes))) {
            Ok(Ok(sheet)) => sheet,
            Ok(Err(error)) => {
                tracing::warn!(cue = %cue.display(), %error, "cue sheet not read");
                continue;
            }
            Err(error) => {
                tracing::warn!(cue = %cue.display(), %error, "cue sheet not read");
                continue;
            }
        };
        let folder = cue.parent().unwrap_or_else(|| Path::new(""));
        let album = CueSheet {
            files: Vec::new(),
            ..sheet.clone()
        };
        for file in sheet.files {
            if file.tracks.len() < 2 {
                continue;
            }
            let Some(image) = image_file(folder, &file.name, found) else {
                continue;
            };
            if images
                .iter()
                .any(|known: &CueImage| known.image.path == image.path)
            {
                continue;
            }
            images.push(CueImage {
                cue: cue.clone(),
                image: image.clone(),
                album: album.clone(),
                tracks: file.tracks,
            });
        }
    }
    images
}

/// `name` (a sheet's `FILE`, relative to `folder`) among `found`, if it
/// is of a kind that is cut.
fn image_file<'a>(folder: &Path, name: &str, found: &'a [FoundFile]) -> Option<&'a FoundFile> {
    let written = folder.join(name.replace('\\', "/"));
    let stem = |path: &Path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().to_lowercase())
    };
    let beside = |file: &&FoundFile| file.path.parent() == written.parent();
    let splittable = |file: &&FoundFile| {
        file.path
            .extension()
            .and_then(|extension| extension.to_str())
            .is_some_and(|extension| {
                SPLIT_EXTENSIONS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(extension))
            })
    };
    let named = found.iter().filter(beside).find(|file| {
        file.path
            .file_name()
            .zip(written.file_name())
            .is_some_and(|(left, right)| {
                left.to_string_lossy().to_lowercase() == right.to_string_lossy().to_lowercase()
            })
    });
    named
        .or_else(|| {
            found
                .iter()
                .filter(beside)
                .find(|file| stem(&file.path) == stem(&written))
        })
        .filter(splittable)
}

/// Cuts `image` into its tracks under [`CueImage::staging`] (made
/// afresh), tagged from the sheet; the files in track order. Lossless:
/// each track holds exactly its samples at the image's rate, channels
/// and depth. A track runs from its `INDEX 01` to the next one's, the
/// last to the image's end; audio before the first track's is left out.
///
/// # Errors
/// The image can't be read or decoded, its depth isn't 8 to 24 bits, a
/// track starts past its end, or a file can't be written or tagged. The
/// staging folder is removed then.
pub fn split_image(image: &CueImage) -> Result<Vec<PathBuf>, SplitError> {
    let staging = image.staging();
    if staging.exists() {
        fs::remove_dir_all(&staging)?;
    }
    fs::create_dir_all(&staging)?;
    let cut = cut_tracks(image, &staging);
    if cut.is_err() {
        let _ = fs::remove_dir_all(&staging);
    }
    cut
}

fn cut_tracks(image: &CueImage, staging: &Path) -> Result<Vec<PathBuf>, SplitError> {
    let path = &image.image.path;
    let source = MediaSourceStream::new(Box::new(File::open(path)?), Default::default());
    let mut hint = Hint::new();
    if let Some(extension) = path.extension().and_then(|extension| extension.to_str()) {
        hint.with_extension(extension);
    }
    let mut format = symphonia::default::get_probe().probe(
        &hint,
        source,
        FormatOptions::default(),
        MetadataOptions::default(),
    )?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or_else(|| SplitError::Decode("no audio track".to_owned()))?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or_else(|| SplitError::Decode("no audio track".to_owned()))?
        .clone();
    let track_id = track.id;
    let rate = params
        .sample_rate
        .ok_or_else(|| SplitError::Decode("no sample rate".to_owned()))?;
    let channels = params
        .channels
        .as_ref()
        .map(|channels| channels.count())
        .filter(|count| *count > 0)
        .ok_or_else(|| SplitError::Decode("no channels".to_owned()))?;
    let bits = params.bits_per_sample.unwrap_or(0);
    if !(8..=24).contains(&bits) {
        return Err(SplitError::Depth(bits));
    }
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())?;

    let starts: Vec<u64> = image
        .tracks
        .iter()
        .map(|track| track.start_sample(rate))
        .collect();
    let mut paths = Vec::new();
    let mut current = 0usize;
    let mut writer: Option<TrackWriter> = None;
    // Frames (one sample a channel) of the image passed.
    let mut position: u64 = 0;
    let mut samples: Vec<i32> = Vec::new();
    let shift = 32 - bits;
    'packets: loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            Err(error) => return Err(error.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet)?;
        samples.clear();
        decoded.copy_to_vec_interleaved(&mut samples);
        // The decoders fill all 32 bits; the image's depth is exact.
        for sample in &mut samples {
            *sample >>= shift;
        }
        let mut chunk = samples.as_slice();
        while !chunk.is_empty() {
            let frames = (chunk.len() / channels) as u64;
            if position < starts[current] {
                // Before the first track (a hidden pregap): skipped.
                let skip = (starts[current] - position).min(frames);
                chunk = &chunk[usize::try_from(skip).unwrap_or(usize::MAX) * channels..];
                position += skip;
                continue;
            }
            let end = starts.get(current + 1).copied().unwrap_or(u64::MAX);
            let take = (end - position).min(frames);
            let take_samples = usize::try_from(take).unwrap_or(usize::MAX) * channels;
            let open = match writer.as_mut() {
                Some(open) => open,
                None => {
                    let target = staging.join(track_file_name(&image.tracks[current]));
                    writer.insert(TrackWriter::create(&target, rate, channels, bits)?)
                }
            };
            open.push(&chunk[..take_samples])?;
            chunk = &chunk[take_samples..];
            position += take;
            if position == end {
                let finished = writer.take().map(TrackWriter::finish).transpose()?;
                paths.extend(finished);
                current += 1;
                if current == image.tracks.len() {
                    break 'packets;
                }
            }
        }
    }
    if let Some(open) = writer.take() {
        paths.push(open.finish()?);
        current += 1;
    }
    if let Some(missing) = image.tracks.get(current) {
        return Err(SplitError::PastEnd(missing.number));
    }
    for (path, track) in paths.iter().zip(&image.tracks) {
        tag_track(path, image, track)?;
    }
    Ok(paths)
}

/// `NN - Title.flac`, or `NN.flac` for a track without a title.
fn track_file_name(track: &CueTrack) -> String {
    let title = track
        .title
        .as_deref()
        .map(clean_file_name)
        .filter(|title| !title.trim().is_empty());
    match title {
        Some(title) => format!("{:02} - {title}.flac", track.number),
        None => format!("{:02}.flac", track.number),
    }
}

/// The sheet's fields as the track's Vorbis comments, as a ripper
/// would have tagged a file a track.
fn tag_track(path: &Path, image: &CueImage, track: &CueTrack) -> Result<(), SplitError> {
    let album = &image.album;
    let mut comments = VorbisComments::default();
    let mut put = |key: &str, value: Option<&str>| {
        if let Some(value) = value.filter(|value| !value.trim().is_empty()) {
            comments.push(key.to_owned(), value.to_owned());
        }
    };
    put("TITLE", track.title.as_deref());
    put(
        "ARTIST",
        track.performer.as_deref().or(album.performer.as_deref()),
    );
    put("ALBUM", album.title.as_deref());
    put("ALBUMARTIST", album.performer.as_deref());
    put("TRACKNUMBER", Some(&track.number.to_string()));
    put("TRACKTOTAL", Some(&image.tracks.len().to_string()));
    put(
        "DISCNUMBER",
        album.disc_number.map(|disc| disc.to_string()).as_deref(),
    );
    put("DATE", album.date.as_deref());
    put("GENRE", album.genre.as_deref());
    comments
        .save_to_path(path, WriteOptions::default())
        .map_err(|error| SplitError::Tag(error.to_string()))
}

/// One track's FLAC file, written a frame at a time: the header first
/// as a placeholder, rewritten with the totals and MD5 at the end (its
/// size doesn't change).
struct TrackWriter {
    path: PathBuf,
    file: BufWriter<File>,
    config: Verified<Encoder>,
    stream: Stream,
    buffer: (FrameBuf, Context),
    pending: Vec<i32>,
    block_size: usize,
    channels: usize,
}

impl TrackWriter {
    fn create(path: &Path, rate: u32, channels: usize, bits: u32) -> Result<Self, SplitError> {
        let encode = |error: &dyn std::fmt::Debug| SplitError::Encode(format!("{error:?}"));
        let config = Encoder::default()
            .into_verified()
            .map_err(|(_, error)| encode(&error))?;
        let block_size = config.block_size;
        let bits = bits as usize;
        let mut stream =
            Stream::new(rate as usize, channels, bits).map_err(|error| encode(&error))?;
        stream
            .stream_info_mut()
            .set_block_sizes(block_size, block_size)
            .map_err(|error| encode(&error))?;
        let buffer = (
            FrameBuf::with_size(channels, block_size).map_err(|error| encode(&error))?,
            Context::new(bits, channels),
        );
        let mut writer = Self {
            path: path.to_path_buf(),
            file: BufWriter::new(File::create(path)?),
            config,
            stream,
            buffer,
            pending: Vec::new(),
            block_size,
            channels,
        };
        writer.write_header()?;
        Ok(writer)
    }

    fn write_header(&mut self) -> Result<(), SplitError> {
        let mut sink = ByteSink::new();
        self.stream
            .write(&mut sink)
            .map_err(|error| SplitError::Encode(format!("{error:?}")))?;
        self.file.write_all(sink.as_slice())?;
        Ok(())
    }

    /// Interleaved samples at the track's depth.
    fn push(&mut self, samples: &[i32]) -> Result<(), SplitError> {
        self.pending.extend_from_slice(samples);
        let block = self.block_size * self.channels;
        while self.pending.len() >= block {
            self.encode(block)?;
        }
        Ok(())
    }

    /// Encodes the first `count` pending samples as one frame.
    fn encode(&mut self, count: usize) -> Result<(), SplitError> {
        let encode = |error: &dyn std::fmt::Debug| SplitError::Encode(format!("{error:?}"));
        self.buffer
            .fill_interleaved(&self.pending[..count])
            .map_err(|error| encode(&error))?;
        let frame = flacenc::encode_fixed_size_frame(
            &self.config,
            &self.buffer.0,
            self.buffer.1.current_frame_number().unwrap_or(0),
            self.stream.stream_info(),
        )
        .map_err(|error| encode(&error))?;
        self.stream.stream_info_mut().update_frame_info(&frame);
        let mut sink = ByteSink::new();
        frame.write(&mut sink).map_err(|error| encode(&error))?;
        self.file.write_all(sink.as_slice())?;
        self.pending.drain(..count);
        Ok(())
    }

    fn finish(mut self) -> Result<PathBuf, SplitError> {
        if !self.pending.is_empty() {
            self.encode(self.pending.len())?;
        }
        let digest = self.buffer.1.md5_digest();
        let total = self.buffer.1.total_samples();
        let info = self.stream.stream_info_mut();
        info.set_md5_digest(&digest);
        info.set_total_samples(total);
        // A fixed block size, the last frame aside, as libFLAC writes
        // it: frame numbers then count in blocks for every decoder.
        info.set_block_sizes(self.block_size, self.block_size)
            .map_err(|error| SplitError::Encode(format!("{error:?}")))?;
        self.file.seek(SeekFrom::Start(0))?;
        self.write_header()?;
        self.file.flush()?;
        Ok(self.path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WAV of `frames` frames at `rate`, `channels` channels, 16 bits,
    /// each sample made from its position.
    fn wav(path: &Path, rate: u32, channels: u16, frames: u32) -> Vec<i32> {
        let samples: Vec<i32> = (0..frames * u32::from(channels))
            .map(|index| {
                let value = (index.wrapping_mul(2_654_435_761) >> 16) as i32;
                (value % 60_000) - 30_000
            })
            .collect();
        let data = samples.len() as u32 * 2;
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + data).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(channels.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * u32::from(channels) * 2).to_le_bytes());
        bytes.extend((channels * 2).to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend(data.to_le_bytes());
        for sample in &samples {
            bytes.extend(i16::try_from(*sample).unwrap().to_le_bytes());
        }
        fs::write(path, bytes).unwrap();
        samples
    }

    /// Every sample of a file, at its depth.
    fn decode(path: &Path) -> (Vec<i32>, u32) {
        let source =
            MediaSourceStream::new(Box::new(File::open(path).unwrap()), Default::default());
        let mut format = symphonia::default::get_probe()
            .probe(
                &Hint::new(),
                source,
                FormatOptions::default(),
                MetadataOptions::default(),
            )
            .unwrap();
        let track = format.default_track(TrackType::Audio).unwrap();
        let params = track
            .codec_params
            .as_ref()
            .unwrap()
            .audio()
            .unwrap()
            .clone();
        let bits = params.bits_per_sample.unwrap();
        let mut decoder = symphonia::default::get_codecs()
            .make_audio_decoder(&params, &AudioDecoderOptions::default())
            .unwrap();
        let mut all = Vec::new();
        let mut samples: Vec<i32> = Vec::new();
        while let Ok(Some(packet)) = format.next_packet() {
            decoder
                .decode(&packet)
                .unwrap()
                .copy_to_vec_interleaved(&mut samples);
            all.extend(samples.iter().map(|sample| sample >> (32 - bits)));
        }
        (all, params.sample_rate.unwrap())
    }

    fn found(path: &Path) -> FoundFile {
        FoundFile {
            path: path.to_path_buf(),
            relative_path: path.file_name().unwrap().to_string_lossy().into_owned(),
            size: 0,
            modified: None,
        }
    }

    const SHEET: &str = r#"PERFORMER "The Artist"
TITLE "An Album"
REM DATE 2001
FILE "An Album.wav" WAVE
  TRACK 01 AUDIO
    TITLE "One: Begin"
    INDEX 01 00:00:00
  TRACK 02 AUDIO
    TITLE "Two"
    INDEX 00 00:01:00
    INDEX 01 00:01:30
  TRACK 03 AUDIO
    TITLE "Three"
    PERFORMER "A Guest"
    INDEX 01 00:02:00
"#;

    /// Three tracks cut from a WAV image: every sample kept, each track
    /// where its INDEX 01 says, tagged from the sheet.
    #[test]
    fn an_image_is_cut_losslessly() {
        let folder = tempfile::tempdir().unwrap();
        let rate = 44_100;
        let image = folder.path().join("An Album.wav");
        // Three seconds: tracks at 0, 1.4 s (1 s + 30 frames) and 2 s.
        let original = wav(&image, rate, 2, rate * 3);
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        assert_eq!(images.len(), 1);
        let paths = split_image(&images[0]).unwrap();
        let names: Vec<String> = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["01 - One - Begin.flac", "02 - Two.flac", "03 - Three.flac"]
        );
        assert!(
            paths
                .iter()
                .all(|path| path.starts_with(images[0].staging()))
        );

        let mut joined = Vec::new();
        let mut lengths = Vec::new();
        for path in &paths {
            let (samples, track_rate) = decode(path);
            assert_eq!(track_rate, rate);
            lengths.push(samples.len() / 2);
            joined.extend(samples);
        }
        assert_eq!(
            lengths,
            [rate as usize * 7 / 5, rate as usize * 3 / 5, rate as usize]
        );
        assert!(
            joined == original,
            "the tracks hold the image's samples, in order"
        );

        let tags = crate::music_import::audio_tag::read_audio_tag(&paths[2]);
        assert_eq!(tags.title.as_deref(), Some("Three"));
        assert_eq!(tags.performers, ["A Guest"]);
        assert_eq!(tags.album_artists, ["The Artist"]);
        assert_eq!(tags.album.as_deref(), Some("An Album"));
        assert_eq!(tags.track, 3);
        assert_eq!(tags.track_count, 3);
        assert_eq!(tags.year, 2001);
    }

    /// A 24-bit FLAC image at 96 kHz (found by its stem, the sheet
    /// naming a `.wav`) cut as losslessly.
    #[test]
    fn a_24_bit_flac_image_is_cut_losslessly() {
        let folder = tempfile::tempdir().unwrap();
        let rate = 96_000;
        let image = folder.path().join("An Album.flac");
        let original: Vec<i32> = (0..rate * 3 * 2)
            .map(|index: u32| {
                let value = i64::from(index.wrapping_mul(2_654_435_761) >> 8);
                i32::try_from(value % 16_000_000).unwrap() - 8_000_000
            })
            .collect();
        let mut writer = TrackWriter::create(&image, rate, 2, 24).unwrap();
        writer.push(&original).unwrap();
        writer.finish().unwrap();
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        let paths = split_image(&images[0]).unwrap();
        let mut joined = Vec::new();
        for path in &paths {
            let (samples, track_rate) = decode(path);
            assert_eq!(track_rate, rate);
            joined.extend(samples);
        }
        assert_eq!(joined.len(), original.len());
        assert!(joined == original, "every 24-bit sample kept");
        assert_eq!(decode(&paths[1]).0.len(), 2 * 96_000 * 3 / 5);
    }

    /// A sheet naming the `.wav` beside a `.flac` finds it by stem; a
    /// file a track, or a lossy image, isn't cut.
    #[test]
    fn images_are_found_by_name_or_stem() {
        let folder = tempfile::tempdir().unwrap();
        let flac = folder.path().join("An Album.flac");
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(std::slice::from_ref(&cue), &[found(&flac)]);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].image.path, flac);
        assert_eq!(images[0].tracks.len(), 3);
        let mp3 = folder.path().join("An Album.mp3");
        assert!(find_cue_images(std::slice::from_ref(&cue), &[found(&mp3)]).is_empty());
        let single = folder.path().join("single.cue");
        fs::write(
            &single,
            "FILE \"An Album.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
        )
        .unwrap();
        assert!(find_cue_images(&[single], &[found(&flac)]).is_empty());
    }

    /// A track the image ends before fails the split and leaves nothing.
    #[test]
    fn a_track_past_the_end_fails_cleanly() {
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("An Album.wav");
        wav(&image, 44_100, 2, 44_100);
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        let error = split_image(&images[0]).unwrap_err();
        assert!(matches!(error, SplitError::PastEnd(2)), "{error}");
        assert!(!images[0].staging().exists());
    }
}
