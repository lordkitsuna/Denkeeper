//! A track file's audio fingerprint (D177, 19k): what Lidarr's
//! `FingerprintingService.GetFingerprint` reads from `fpcalc`, made in
//! process instead (the owner's choice): the audio decoded with
//! `symphonia`, its first 120 seconds fingerprinted with
//! `rusty-chromaprint` as `fpcalc`'s defaults do (Chromaprint's second
//! algorithm), compressed and base64-encoded as Chromaprint encodes it.
// Ported from Lidarr's Parser/FingerprintingService.cs (Copyright (c)
// Team Lidarr, GPLv3) and Chromaprint's fpcalc defaults and base64
// alphabet.

use std::fs::File;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use denkeeper_metadata::acoustid::AcoustIdClient;

use rusty_chromaprint::{Configuration, FingerprintCompressor, Fingerprinter};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::errors::Error as DecodeError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

/// `fpcalc`'s default `-length`: seconds of audio fingerprinted.
const MAX_SECONDS: u64 = 120;

/// Lidarr's `AllowFingerprinting` (`/api/v1/config/mediamanagement`'s
/// `allowFingerprinting`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AllowFingerprinting {
    Never,
    /// Lidarr's default: downloads and manual imports, not disk scans.
    #[default]
    NewFiles,
    AllFiles,
}

impl AllowFingerprinting {
    /// The stored setting's value; anything else is Lidarr's default.
    #[must_use]
    pub fn from_stored(value: Option<&str>) -> Self {
        match value {
            Some("never") => Self::Never,
            Some("allFiles") => Self::AllFiles,
            _ => Self::NewFiles,
        }
    }

    /// Lidarr's `FingerprintingAllowed`.
    #[must_use]
    pub fn allows(self, new_download: bool) -> bool {
        match self {
            Self::Never => false,
            Self::NewFiles => new_download,
            Self::AllFiles => true,
        }
    }
}

/// Fingerprinting as an import uses it: AcoustID with the user's key and
/// the setting.
#[derive(Debug, Clone)]
pub struct Fingerprinting {
    pub client: Arc<AcoustIdClient>,
    pub allow: AllowFingerprinting,
}

impl PartialEq for Fingerprinting {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.client, &other.client) && self.allow == other.allow
    }
}

impl Eq for Fingerprinting {}

/// The AcoustID client with the user's key, set once at startup when
/// there is a key (Lidarr's `IsSetup`, there `fpcalc`'s presence).
static ACOUSTID: OnceLock<Arc<AcoustIdClient>> = OnceLock::new();

/// Puts the AcoustID client in use; later calls are ignored.
pub fn set_acoustid_client(client: Arc<AcoustIdClient>) {
    let _ = ACOUSTID.set(client);
}

/// The AcoustID client in use, if the user gave a key.
#[must_use]
pub fn acoustid_client() -> Option<Arc<AcoustIdClient>> {
    ACOUSTID.get().cloned()
}

/// Lidarr's `AcoustId`: the file's length and its fingerprint.
#[derive(Debug, Clone, PartialEq)]
pub struct AcoustIdPrint {
    /// Seconds.
    pub duration: f64,
    /// Chromaprint's compressed fingerprint, URL-safe base64 without
    /// padding, as `fpcalc` prints it.
    pub fingerprint: String,
}

#[derive(Debug, thiserror::Error)]
pub enum FingerprintError {
    #[error("couldn't open the file: {0}")]
    Open(#[from] std::io::Error),
    /// No decoder or container for it here (Opus, APE, WavPack,
    /// Musepack, WMA, DSD) or a broken file.
    #[error("couldn't decode the audio: {0}")]
    Decode(String),
    #[error("the file has no audio")]
    NoAudio,
}

impl From<DecodeError> for FingerprintError {
    fn from(error: DecodeError) -> Self {
        Self::Decode(error.to_string())
    }
}

/// Chromaprint's `Base64Encode`: URL-safe alphabet, no padding.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let packed = chunk
            .iter()
            .enumerate()
            .fold(0u32, |packed, (index, byte)| {
                packed | (u32::from(*byte) << (16 - 8 * index))
            });
        for index in 0..=chunk.len() {
            let sextet = (packed >> (18 - 6 * index)) & 63;
            out.push(char::from(ALPHABET[sextet as usize]));
        }
    }
    out
}

/// The file's fingerprint, as `fpcalc -json` gives it. Blocking: it
/// decodes up to the whole file (the length when the container doesn't
/// say it). Not bit for bit `fpcalc`'s: the resampler differs, so a few
/// bits of some items do, which AcoustID's matching allows for.
///
/// # Errors
/// The file can't be opened, or has no audio this build decodes.
pub fn fingerprint_file(path: &Path) -> Result<AcoustIdPrint, FingerprintError> {
    let config = Configuration::preset_test2();
    let (raw, duration) = raw_fingerprint(path, &config)?;
    let compressed = FingerprintCompressor::from(&config).compress(&raw);
    Ok(AcoustIdPrint {
        duration,
        fingerprint: base64(&compressed),
    })
}

/// The uncompressed fingerprint (`fpcalc -raw`) and the duration.
fn raw_fingerprint(
    path: &Path,
    config: &Configuration,
) -> Result<(Vec<u32>, f64), FingerprintError> {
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
        .ok_or(FingerprintError::NoAudio)?;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .ok_or(FingerprintError::NoAudio)?
        .clone();
    let track_id = track.id;
    let known_frames = track.num_frames;
    let time_base = track.time_base;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(&params, &AudioDecoderOptions::default())?;

    let mut printer = Fingerprinter::new(config);
    let mut started: Option<(u32, usize)> = None;
    let mut fed: u64 = 0;
    let mut frames: u64 = 0;
    let mut samples: Vec<i16> = Vec::new();
    loop {
        let packet = match format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => break,
            // A truncated file ends where it breaks, as `fpcalc
            // -ignore-errors`.
            Err(DecodeError::IoError(_)) => break,
            Err(error) => return Err(error.into()),
        };
        if packet.track_id != track_id {
            continue;
        }
        let decoded = match decoder.decode(&packet) {
            Ok(decoded) => decoded,
            Err(DecodeError::DecodeError(_)) => continue,
            Err(error) => return Err(error.into()),
        };
        let rate = decoded.spec().rate();
        let channels = decoded.spec().channels().count();
        if rate == 0 || channels == 0 {
            continue;
        }
        frames += decoded.frames() as u64;
        let (rate, channels) = match started {
            Some(started) => started,
            None => {
                printer
                    .start(rate, u32::try_from(channels).unwrap_or(u32::MAX))
                    .map_err(|error| FingerprintError::Decode(format!("{error:?}")))?;
                started = Some((rate, channels));
                (rate, channels)
            }
        };
        let limit = MAX_SECONDS * u64::from(rate);
        if fed < limit {
            samples.clear();
            decoded.copy_to_vec_interleaved(&mut samples);
            let take = usize::try_from(limit - fed)
                .unwrap_or(usize::MAX)
                .min(samples.len() / channels);
            printer.consume(&samples[..take * channels]);
            fed += take as u64;
        } else if known_frames.is_some() {
            break;
        }
    }
    let Some((rate, _)) = started else {
        return Err(FingerprintError::NoAudio);
    };
    printer.finish();
    #[expect(clippy::cast_precision_loss, reason = "frames of audio")]
    let duration = match (known_frames, time_base) {
        (Some(known), Some(base)) => {
            known as f64 * f64::from(base.numer.get()) / f64::from(base.denom.get())
        }
        (Some(known), None) => known as f64 / f64::from(rate),
        _ => frames as f64 / f64::from(rate),
    };
    Ok((printer.fingerprint().to_vec(), duration))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 16-bit stereo WAV of a few seconds: two tones stepping up by a
    /// semitone four times a second, with a little noise.
    pub(crate) fn tone_wav(path: &Path, seconds: u32) {
        let rate = 44_100u32;
        let frames = rate * seconds;
        let mut bytes = Vec::new();
        bytes.extend(b"RIFF");
        bytes.extend((36 + frames * 4).to_le_bytes());
        bytes.extend(b"WAVEfmt ");
        bytes.extend(16u32.to_le_bytes());
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(2u16.to_le_bytes());
        bytes.extend(rate.to_le_bytes());
        bytes.extend((rate * 4).to_le_bytes());
        bytes.extend(4u16.to_le_bytes());
        bytes.extend(16u16.to_le_bytes());
        bytes.extend(b"data");
        bytes.extend((frames * 4).to_le_bytes());
        let mut noise: u32 = 7;
        for frame in 0..frames {
            let time = f64::from(frame) / f64::from(rate);
            let step = f64::from((time * 4.0) as u32 % 12);
            let pitch = 220.0 * (step / 12.0).exp2();
            noise = noise.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            let jitter = f64::from((noise >> 16) % 600) - 300.0;
            let value = 8000.0 * (std::f64::consts::TAU * pitch * time).sin()
                + 3000.0 * (std::f64::consts::TAU * pitch * 1.5 * time).sin()
                + jitter;
            let left = value as i16;
            bytes.extend(left.to_le_bytes());
            bytes.extend((left / 2).to_le_bytes());
        }
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn the_setting_allows_by_lidarrs_rule() {
        let stored = |value| AllowFingerprinting::from_stored(value);
        assert_eq!(stored(None), AllowFingerprinting::NewFiles);
        assert_eq!(stored(Some("never")), AllowFingerprinting::Never);
        assert_eq!(stored(Some("allFiles")), AllowFingerprinting::AllFiles);
        assert!(
            stored(Some("newFiles")).allows(true),
            "newFiles fingerprints a new file"
        );
        assert!(
            !stored(Some("newFiles")).allows(false),
            "newFiles leaves a file already in the library alone"
        );
        assert!(
            !stored(Some("never")).allows(true),
            "never fingerprints nothing, new or not"
        );
        assert!(
            stored(Some("allFiles")).allows(false),
            "allFiles fingerprints a file already in the library"
        );
    }

    #[test]
    fn base64_is_chromaprints() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg");
        assert_eq!(base64(b"fo"), "Zm8");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(&[0xfb, 0xff, 0xbf]), "-_-_");
    }

    #[test]
    fn wav_files_match_fpcalc() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("tone.wav");
        tone_wav(&path, 12);
        let print = fingerprint_file(&path).unwrap();
        assert!((print.duration - 12.0).abs() < 1e-9, "{}", print.duration);
        assert!(
            print.fingerprint.starts_with("AQAA"),
            "{}",
            print.fingerprint
        );
        // Chromaprint's own `fpcalc`, where installed, gives as many items
        // with nearly every bit the same.
        let Ok(output) = std::process::Command::new("fpcalc")
            .args(["-json", "-raw"])
            .arg(&path)
            .output()
        else {
            return;
        };
        let fpcalc: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let theirs: Vec<u32> = fpcalc["fingerprint"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| u32::try_from(item.as_u64().unwrap()).unwrap())
            .collect();
        let (ours, _) = raw_fingerprint(&path, &Configuration::preset_test2()).unwrap();
        assert_eq!(ours.len(), theirs.len());
        let differing: u32 = ours
            .iter()
            .zip(&theirs)
            .map(|(ours, theirs)| (ours ^ theirs).count_ones())
            .sum();
        let bits = ours.len() * 32;
        println!("{differing} of {bits} bits differ");
        assert!(
            differing as usize * 100 < bits,
            "{differing} of {bits} bits differ"
        );
    }

    #[test]
    fn non_audio_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.flac");
        std::fs::write(&path, b"not audio at all").unwrap();
        assert!(
            matches!(fingerprint_file(&path), Err(FingerprintError::Decode(_))),
            "a file that isn't audio fails to decode"
        );
        assert!(
            matches!(
                fingerprint_file(&folder.path().join("missing.flac")),
                Err(FingerprintError::Open(_))
            ),
            "a missing file fails to open"
        );
    }
}
