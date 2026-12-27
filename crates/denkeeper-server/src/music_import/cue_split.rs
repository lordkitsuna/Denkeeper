//! Single-file albums with a cue sheet (D191, 21e): the image cut into
//! one FLAC file a track, losslessly, and tagged from the sheet, so the
//! import identifies and places them as any album's tracks. Pure Rust:
//! symphonia decodes the image (FLAC, WAV or AIFF), `flacenc` encodes
//! each track a frame at a time straight to disk, lofty writes the tags.
//! Blocking: callers use `spawn_blocking`.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};

use denkeeper_parser::cue_sheet::{CueError, CueSheet, CueTrack, decode_cue_text, parse_cue_sheet};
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

/// The start of the folders tracks are cut into while they are imported:
/// each import's is `.denkeeper-split-<random>` in the download's (or
/// scanned) folder, on its disk, made new by [`create_staging_root`] so
/// nothing a download holds is ever reused or removed (D192). The dot
/// keeps the listings from finding them as downloads.
pub const STAGING_FOLDER: &str = ".denkeeper-split";

/// The largest cue sheet read; real ones are a few KiB (D192).
pub const MAX_CUE_SHEET_BYTES: u64 = 1024 * 1024;

/// The most bytes of a track's title in its file's name: with the
/// number and extension, well under the 255 file systems allow (D192).
const MAX_TITLE_BYTES: usize = 200;

/// `flacenc`'s limits: rates to 96 kHz, up to 8 channels, depths a
/// multiple of 4 bits; images past them are left whole (D192).
const MAX_SAMPLE_RATE: u32 = 96_000;
const MAX_CHANNELS: usize = 8;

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

/// Makes a staging folder in `root`: [`STAGING_FOLDER`], a dash and a
/// random suffix. `create_dir` refuses any entry already there, a link
/// included, so the folder is always a new one Denkeeper made (D192); a
/// taken name is tried again with another.
///
/// # Errors
/// The folder can't be made.
pub fn create_staging_root(root: &Path) -> io::Result<PathBuf> {
    const ATTEMPTS: u32 = 16;
    for attempt in 0..ATTEMPTS {
        let mut bytes = [0u8; 8];
        let suffix = match getrandom::fill(&mut bytes) {
            Ok(()) => u64::from_le_bytes(bytes),
            Err(_) => (u64::from(std::process::id()) << 32) | u64::from(attempt),
        };
        let path = root.join(format!("{STAGING_FOLDER}-{suffix:016x}"));
        match fs::create_dir(&path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no free staging folder name",
    ))
}

/// `relative` (an image's folder under the download, plain names only)
/// made inside `staging` (from [`create_staging_root`]), so the tracks
/// sit in folders of the image's folders' names, a set's `CD1` and `CD2`
/// last as the multi-disc grouping reads them (D192). Each folder is
/// made here or was by an earlier image of the import; one that is a
/// link or not a folder is refused.
///
/// # Errors
/// `relative` isn't plain names, or a folder can't be made or is taken.
pub fn create_image_folder(staging: &Path, relative: &Path) -> io::Result<PathBuf> {
    let mut folder = staging.to_path_buf();
    for component in relative.components() {
        let Component::Normal(name) = component else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "an image folder that isn't plain names",
            ));
        };
        folder.push(name);
        match fs::create_dir(&folder) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                if !fs::symlink_metadata(&folder)?.file_type().is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "a staging folder's name is taken by a link or file",
                    ));
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(folder)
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
    #[error("{0} Hz audio isn't cut")]
    Rate(u32),
    #[error("{0}-channel audio isn't cut")]
    Channels(usize),
    #[error("the image's audio doesn't match its MD5")]
    Mismatch,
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
/// be read (links, past [`MAX_CUE_SHEET_BYTES`], broken) are logged and
/// left out, the others still read. A sheet without `REM DISCNUMBER`
/// takes its image's disc folder's number (`CD2`, `Disc 2`).
#[must_use]
pub fn find_cue_images(cues: &[PathBuf], found: &[FoundFile]) -> Vec<CueImage> {
    let mut images = Vec::new();
    for cue in cues {
        let sheet = match read_cue_sheet(cue) {
            Ok(sheet) => sheet,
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
            let mut album = album.clone();
            if album.disc_number.is_none() {
                album.disc_number = image
                    .path
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|name| disc_from_folder(&name.to_string_lossy()));
            }
            images.push(CueImage {
                cue: cue.clone(),
                image: image.clone(),
                album,
                tracks: file.tracks,
            });
        }
    }
    images
}

/// Why a cue sheet wasn't read.
#[derive(Debug, thiserror::Error)]
enum SheetError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("not a regular file")]
    NotAFile,
    #[error("larger than {} bytes", MAX_CUE_SHEET_BYTES)]
    TooLarge,
    #[error("{0}")]
    Parse(#[from] CueError),
}

/// A cue sheet read: a regular file, not a link, of at most
/// [`MAX_CUE_SHEET_BYTES`] (checked before reading, and the read itself
/// stops past it, should the file grow meanwhile).
fn read_cue_sheet(cue: &Path) -> Result<CueSheet, SheetError> {
    use std::io::Read;

    let metadata = fs::symlink_metadata(cue)?;
    if !metadata.file_type().is_file() {
        return Err(SheetError::NotAFile);
    }
    if metadata.len() > MAX_CUE_SHEET_BYTES {
        return Err(SheetError::TooLarge);
    }
    let mut bytes = Vec::new();
    File::open(cue)?
        .take(MAX_CUE_SHEET_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_CUE_SHEET_BYTES {
        return Err(SheetError::TooLarge);
    }
    Ok(parse_cue_sheet(&decode_cue_text(&bytes))?)
}

/// A disc folder's number: `CD1`, `Disc 2`, `disk_03`, case ignored;
/// `None` for any other name.
fn disc_from_folder(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    let rest = ["disc", "disk", "cd"]
        .iter()
        .find_map(|marker| lower.strip_prefix(marker))?;
    let digits = rest.trim_start_matches([' ', '_', '-', '.']);
    if digits.is_empty() || !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    digits.parse::<u32>().ok().filter(|disc| *disc > 0)
}

/// `name` (a sheet's `FILE`) among `found` in `folder`, if it is of a
/// kind that is cut. Only its last component counts: a sheet made
/// elsewhere names `C:\Rips\Album.wav`, and nothing outside the sheet's
/// folder is ever cut (D192).
fn image_file<'a>(folder: &Path, name: &str, found: &'a [FoundFile]) -> Option<&'a FoundFile> {
    let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let written = folder.join(name);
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

/// Cuts `image` into its tracks in `folder` (made for it by
/// [`create_image_folder`]), tagged from the sheet; the files in track
/// order. Each file is new (an existing one is never written over) and
/// synced to disk, with the folder, before it is returned: an import may
/// move it by a hardlink (D192). Lossless: each track holds exactly its
/// samples at the image's rate, channels and depth, a decoded sample
/// deeper than the image's depth fails the cut, and a FLAC image's audio
/// is checked against its MD5. A track runs from its `INDEX 01` to the
/// next one's, the last to the image's end; audio before the first
/// track's is left out.
///
/// # Errors
/// The image can't be read or decoded or fails its MD5, its rate,
/// channels or depth aren't cut (to 96 kHz, 8 channels, 8 to 24 bits in
/// steps of 4), a track starts past its end, or a file can't be written
/// or tagged. The files made are removed then; `folder` is left for its
/// staging folder's removal.
pub fn split_image(image: &CueImage, folder: &Path) -> Result<Vec<PathBuf>, SplitError> {
    let mut created = Vec::new();
    let cut = cut_tracks(image, folder, &mut created).and_then(|paths| {
        for (path, track) in paths.iter().zip(&image.tracks) {
            tag_track(path, image, track)?;
            File::open(path)?.sync_all()?;
        }
        File::open(folder)?.sync_all()?;
        Ok(paths)
    });
    if cut.is_err() {
        for path in &created {
            let _ = fs::remove_file(path);
        }
    }
    cut
}

/// The tracks cut into `staging`, untagged; each file made is added to
/// `created` as it is, so a failed cut removes just those.
fn cut_tracks(
    image: &CueImage,
    staging: &Path,
    created: &mut Vec<PathBuf>,
) -> Result<Vec<PathBuf>, SplitError> {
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
    // What `flacenc` encodes, checked before any file is made (D192).
    if !(8..=24).contains(&bits) || bits % 4 != 0 {
        return Err(SplitError::Depth(bits));
    }
    if rate == 0 || rate > MAX_SAMPLE_RATE {
        return Err(SplitError::Rate(rate));
    }
    if channels > MAX_CHANNELS {
        return Err(SplitError::Channels(channels));
    }
    // Verifying: a FLAC image's MD5 is checked once it is all decoded.
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default().verify(true))?;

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
    // The bits below the image's depth: zero in every sample of a
    // lossless cut.
    let below_depth = (1i32 << shift) - 1;
    // Whether every packet was read, for the decoder's MD5 check.
    let mut complete = false;
    'packets: loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => {
                complete = true;
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = decoder.decode(&packet)?;
        if decoded.spec().channels().count() != channels {
            return Err(SplitError::Decode(
                "the channels change within the image".to_owned(),
            ));
        }
        samples.clear();
        decoded.copy_to_vec_interleaved(&mut samples);
        // The decoders fill all 32 bits; the image's depth is exact. A
        // frame claiming more bits than the image's would lose them.
        for sample in &mut samples {
            if *sample & below_depth != 0 {
                return Err(SplitError::Decode(format!(
                    "a frame holds more than the image's {bits} bits"
                )));
            }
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
                    let new_writer = TrackWriter::create(&target, rate, channels, bits)?;
                    created.push(target);
                    writer.insert(new_writer)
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
    if complete && decoder.finalize().verify_ok == Some(false) {
        return Err(SplitError::Mismatch);
    }
    Ok(paths)
}

/// `NN - Title.flac`, or `NN.flac` for a track without a title. The
/// title loses its control characters (a NUL can't be in a name) and is
/// cut to [`MAX_TITLE_BYTES`] at a character's end (D192).
fn track_file_name(track: &CueTrack) -> String {
    let title = track
        .title
        .as_deref()
        .map(|title| {
            let cleaned: String = clean_file_name(title)
                .chars()
                .filter(|character| !character.is_control())
                .collect();
            truncated(cleaned.trim(), MAX_TITLE_BYTES)
                .trim_end()
                .to_owned()
        })
        .filter(|title| !title.is_empty());
    match title {
        Some(title) => format!("{:02} - {title}.flac", track.number),
        None => format!("{:02}.flac", track.number),
    }
}

/// `text` cut to at most `max` bytes, at a character's end.
fn truncated(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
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
        // A new file only: nothing already there is written over (D192).
        let file = OpenOptions::new().write(true).create_new(true).open(path)?;
        let mut writer = Self {
            path: path.to_path_buf(),
            file: BufWriter::new(file),
            config,
            stream,
            buffer,
            pending: Vec::new(),
            block_size,
            channels,
        };
        if let Err(error) = writer.write_header() {
            let _ = fs::remove_file(path);
            return Err(error);
        }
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
        let staging = create_staging_root(folder.path()).unwrap();
        let staged_name = staging.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            staged_name.starts_with(".denkeeper-split-"),
            "{staged_name}"
        );
        let paths = split_image(&images[0], &staging).unwrap();
        let names: Vec<String> = paths
            .iter()
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            ["01 - One - Begin.flac", "02 - Two.flac", "03 - Three.flac"]
        );
        assert!(
            paths.iter().all(|path| path.parent() == Some(&*staging)),
            "every track is cut into the staging folder: {paths:?}"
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
        let staging = create_staging_root(folder.path()).unwrap();
        let paths = split_image(&images[0], &staging).unwrap();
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
        assert!(
            find_cue_images(std::slice::from_ref(&cue), &[found(&mp3)]).is_empty(),
            "an image of a lossy format is never cut"
        );
        let single = folder.path().join("single.cue");
        fs::write(
            &single,
            "FILE \"An Album.flac\" WAVE\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n",
        )
        .unwrap();
        assert!(
            find_cue_images(&[single], &[found(&flac)]).is_empty(),
            "a sheet of one track is no image to cut"
        );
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
        let staging = create_staging_root(folder.path()).unwrap();
        let error = split_image(&images[0], &staging).unwrap_err();
        assert!(matches!(error, SplitError::PastEnd(2)), "{error}");
        let left = fs::read_dir(&staging).unwrap().count();
        assert_eq!(left, 0, "the tracks made are removed");
    }

    /// A download's own `.denkeeper-split` (here a link out of it) is
    /// never reused: each staging folder is new, and a link inside one
    /// is refused rather than followed (D192).
    #[test]
    fn staging_never_follows_a_downloads_links() {
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(outside.path().join("An Album")).unwrap();
        fs::write(outside.path().join("An Album/keep.flac"), b"mine").unwrap();
        let download = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(outside.path(), download.path().join(STAGING_FOLDER)).unwrap();
        let first = create_staging_root(download.path()).unwrap();
        let second = create_staging_root(download.path()).unwrap();
        assert_ne!(first, second);
        for staging in [&first, &second] {
            assert_eq!(staging.parent(), Some(download.path()));
            let kind = fs::symlink_metadata(staging).unwrap().file_type();
            assert!(kind.is_dir(), "{}", staging.display());
        }
        // The disc folders keep their names, the disc last.
        let one = create_image_folder(&first, Path::new("An Album/CD1")).unwrap();
        let two = create_image_folder(&first, Path::new("An Album/CD2")).unwrap();
        assert_eq!(one, first.join("An Album/CD1"));
        assert_eq!(two, first.join("An Album/CD2"));
        assert_eq!(create_image_folder(&first, Path::new("")).unwrap(), first);
        std::os::unix::fs::symlink(outside.path(), second.join("Linked")).unwrap();
        assert!(
            create_image_folder(&second, Path::new("Linked/CD1")).is_err(),
            "a staging folder through a link out of the download is refused"
        );
        assert!(
            !outside.path().join("CD1").exists(),
            "nothing is made where the link points"
        );
        let escape = create_image_folder(&second, Path::new("../escape")).unwrap_err();
        assert_eq!(escape.kind(), io::ErrorKind::InvalidInput);
        assert!(
            !download.path().join("escape").exists(),
            "nothing is made above the download"
        );
        fs::remove_dir_all(&first).unwrap();
        fs::remove_dir_all(&second).unwrap();
        assert_eq!(
            fs::read(outside.path().join("An Album/keep.flac")).unwrap(),
            b"mine"
        );
    }

    /// A file already where a track goes is never written over: the cut
    /// fails, the tracks it made are removed and the file is kept (D192).
    #[test]
    fn a_file_in_the_way_is_never_written_over() {
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("An Album.wav");
        wav(&image, 44_100, 2, 44_100 * 3);
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        let staging = create_staging_root(folder.path()).unwrap();
        fs::write(staging.join("02 - Two.flac"), b"mine").unwrap();
        let error = split_image(&images[0], &staging).unwrap_err();
        let SplitError::Io(inner) = &error else {
            panic!("{error}");
        };
        assert_eq!(inner.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(staging.join("02 - Two.flac")).unwrap(), b"mine");
        assert!(
            !staging.join("01 - One - Begin.flac").exists(),
            "the tracks cut before the clash are removed"
        );
    }

    /// A rate `flacenc` can't encode is refused before any file is made.
    #[test]
    fn rates_past_96_khz_are_left_whole() {
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("An Album.wav");
        wav(&image, 192_000, 2, 192_000 * 3);
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        let staging = create_staging_root(folder.path()).unwrap();
        let error = split_image(&images[0], &staging).unwrap_err();
        assert!(matches!(error, SplitError::Rate(192_000)), "{error}");
        assert!(
            fs::read_dir(&staging).unwrap().next().is_none(),
            "a refused image leaves the staging folder empty"
        );
    }

    /// A FLAC image whose audio doesn't match its MD5 isn't cut (D192).
    #[test]
    fn a_flac_image_failing_its_md5_is_left_whole() {
        let folder = tempfile::tempdir().unwrap();
        let image = folder.path().join("An Album.flac");
        let samples: Vec<i32> = (0..44_100 * 3 * 2)
            .map(|index: i32| (index * 7) % 20_000 - 10_000)
            .collect();
        let mut writer = TrackWriter::create(&image, 44_100, 2, 16).unwrap();
        writer.push(&samples).unwrap();
        writer.finish().unwrap();
        let cue = folder.path().join("An Album.cue");
        fs::write(&cue, SHEET).unwrap();
        let images = find_cue_images(&[cue], &[found(&image)]);
        let staging = create_staging_root(folder.path()).unwrap();
        // Untouched, it cuts.
        let paths = split_image(&images[0], &staging).unwrap();
        assert_eq!(paths.len(), 3);
        for path in &paths {
            fs::remove_file(path).unwrap();
        }
        // "fLaC", the block header, then STREAMINFO's 18 bytes before
        // its MD5.
        let mut bytes = fs::read(&image).unwrap();
        assert_eq!(&bytes[..4], b"fLaC");
        bytes[26] ^= 0xFF;
        fs::write(&image, bytes).unwrap();
        let error = split_image(&images[0], &staging).unwrap_err();
        assert!(matches!(error, SplitError::Mismatch), "{error}");
        assert!(
            fs::read_dir(&staging).unwrap().next().is_none(),
            "an image failing its checksum leaves the staging folder empty"
        );
    }

    /// Titles lose control characters and are cut to fit a file name.
    #[test]
    fn long_and_control_titles_still_make_a_name() {
        let track = |title: &str| CueTrack {
            number: 7,
            title: Some(title.to_owned()),
            ..CueTrack::default()
        };
        let long = track(&format!("{}\0end", "曲".repeat(120)));
        let name = track_file_name(&long);
        assert!(name.len() <= 255, "{} bytes", name.len());
        assert!(
            !name.contains('\0'),
            "a control character never reaches a file name: {name:?}"
        );
        assert!(name.starts_with("07 - 曲"), "{name}");
        assert!(name.ends_with("曲.flac"), "{name}");
        assert_eq!(track_file_name(&track("\0\u{1}")), "07.flac");
        assert_eq!(track_file_name(&track("A\0B")), "07 - AB.flac");
        assert_eq!(truncated("ab曲", 4), "ab");
    }

    #[test]
    fn disc_folders_give_their_number() {
        assert_eq!(disc_from_folder("CD1"), Some(1));
        assert_eq!(disc_from_folder("Disc 2"), Some(2));
        assert_eq!(disc_from_folder("disk_03"), Some(3));
        assert_eq!(disc_from_folder("CD"), None);
        assert_eq!(disc_from_folder("CD0"), None);
        assert_eq!(disc_from_folder("CD1 Bonus"), None);
        assert_eq!(disc_from_folder("An Album"), None);
    }

    /// A sheet too large or a link is skipped while the others are read;
    /// a `FILE` with another machine's path is found by its name; a disc
    /// folder gives the disc number (D192).
    #[test]
    fn sheets_are_read_with_limits() {
        let folder = tempfile::tempdir().unwrap();
        let disc = folder.path().join("CD2");
        fs::create_dir(&disc).unwrap();
        let flac = disc.join("An Album.flac");
        let huge = disc.join("huge.cue");
        let mut text = SHEET.to_owned();
        text.push_str(&"REM COMMENT padding\n".repeat(60_000));
        assert!(
            text.len() as u64 > MAX_CUE_SHEET_BYTES,
            "the padded sheet is over the size limit: {} bytes",
            text.len()
        );
        fs::write(&huge, text).unwrap();
        let linked = disc.join("linked.cue");
        let elsewhere = folder.path().join("elsewhere.cue");
        fs::write(&elsewhere, SHEET).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        let windows = disc.join("windows.cue");
        fs::write(
            &windows,
            SHEET.replace("\"An Album.wav\"", "\"C:\\Rips\\An Album.wav\""),
        )
        .unwrap();
        let images = find_cue_images(&[huge, linked, windows.clone()], &[found(&flac)]);
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].cue, windows);
        assert_eq!(images[0].image.path, flac);
        assert_eq!(images[0].album.disc_number, Some(2));
        let escaping = disc.join("escaping.cue");
        fs::write(&escaping, SHEET.replace("\"An Album.wav\"", "\"..\"")).unwrap();
        assert!(
            find_cue_images(&[escaping], &[found(&flac)]).is_empty(),
            "a sheet naming a file outside its folder is no image"
        );
    }
}
