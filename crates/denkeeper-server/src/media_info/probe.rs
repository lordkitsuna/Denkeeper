//! Running ffprobe when the system has it (D241): looked for on `PATH`
//! once at startup, never required. Without it no file is read and
//! imports judge names alone, as before.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;
use tokio::process::Command;

use crate::media_info::model::{self, MediaInfoModel};

/// One ffprobe run's limit; a file it can't read in this long has none.
const RUN_LIMIT: Duration = Duration::from_secs(120);

/// Upstream's `DiskExtensions` and `StreamingExtensions`: images and
/// playlists, which it doesn't read.
const UNREAD_EXTENSIONS: &[&str] = &["img", "iso", "vob", "m3u", "strm"];

/// The ffprobe this process uses, with its pixel formats' depths.
#[derive(Debug)]
pub struct Probe {
    program: PathBuf,
    depths: HashMap<String, i32>,
}

static PROBE: OnceLock<Option<Probe>> = OnceLock::new();

/// Finds ffprobe on `PATH` and makes it the process's, logging whether
/// it was found. Later calls change nothing.
pub async fn init() {
    let found = match on_path("ffprobe") {
        Some(program) => Probe::new(program).await,
        None => None,
    };
    match &found {
        Some(probe) => tracing::info!(
            program = %probe.program.display(),
            "ffprobe found: media info is read"
        ),
        None => tracing::info!("ffprobe not found: media info isn't read"),
    }
    let _ = PROBE.set(found);
}

/// Makes `program` the process's ffprobe (a test's stand-in); `false` if
/// it doesn't answer or one is set already.
pub async fn init_with(program: PathBuf) -> bool {
    match Probe::new(program).await {
        Some(probe) => PROBE.set(Some(probe)).is_ok(),
        None => false,
    }
}

/// The ffprobe in use, for System > Status.
#[must_use]
pub fn program() -> Option<&'static Path> {
    PROBE
        .get()
        .and_then(Option::as_ref)
        .map(|probe| probe.program.as_path())
}

/// `path`'s media info, when ffprobe is there and reads it; `None`
/// otherwise (logged at debug: a file ffprobe can't read is common).
pub async fn read(path: &Path) -> Option<MediaInfoModel> {
    let probe = PROBE.get()?.as_ref()?;
    probe.read(path).await
}

fn on_path(name: &str) -> Option<PathBuf> {
    let paths = std::env::var_os("PATH")?;
    std::env::split_paths(&paths)
        .map(|folder| folder.join(name))
        .find(|candidate| is_program(candidate))
}

fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

impl Probe {
    /// `program` as an ffprobe: `None` unless it lists its pixel formats.
    pub async fn new(program: PathBuf) -> Option<Self> {
        let answer = run(&program, &["-show_pixel_formats"], None).await?;
        let depths = model::pixel_depths(&answer).into_iter().collect();
        Some(Self { program, depths })
    }

    /// Upstream's `GetMediaInfo`: the streams with a 50 MB probe, again
    /// with 150 MB and a longer analysis when the first audio stream has
    /// no channel layout, and the first frame of PQ video for its HDR
    /// format.
    pub async fn read(&self, path: &Path) -> Option<MediaInfoModel> {
        let extension = path
            .extension()
            .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
        if extension.is_some_and(|extension| UNREAD_EXTENSIONS.contains(&extension.as_str())) {
            return None;
        }
        let streams = ["-show_format", "-show_streams"];
        let mut analysis = run(
            &self.program,
            &[&streams[..], &["-probesize", "50000000"]].concat(),
            Some(path),
        )
        .await?;
        if model::needs_deeper_probe(&analysis)
            && let Some(deeper) = run(
                &self.program,
                &[
                    &streams[..],
                    &["-probesize", "150000000", "-analyzeduration", "150000000"],
                ]
                .concat(),
                Some(path),
            )
            .await
        {
            analysis = deeper;
        }
        let depth = |format: &str| self.depths.get(format).copied();
        let read = model::from_probe(&analysis, None, depth);
        if !model::needs_frames(&read) {
            return Some(read);
        }
        let index = model::primary_video(&analysis).map_or(0, |(index, _)| index);
        let select = format!("v:{index}");
        let frames = run(
            &self.program,
            &[
                "-show_frames",
                "-read_intervals",
                "%+#1",
                "-select_streams",
                &select,
            ],
            Some(path),
        )
        .await;
        Some(model::from_probe(&analysis, frames.as_ref(), depth))
    }
}

/// One ffprobe run's JSON answer; `None` when it fails, times out or
/// answers something else.
async fn run(program: &Path, arguments: &[&str], file: Option<&Path>) -> Option<Value> {
    let mut command = Command::new(program);
    command
        .args(["-loglevel", "error", "-print_format", "json"])
        .args(arguments);
    if let Some(file) = file {
        // A name starting with `-` is still a file.
        command.arg("--").arg(file);
    }
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(RUN_LIMIT, command.output()).await {
        Ok(Ok(output)) => output,
        Ok(Err(error)) => {
            tracing::warn!(program = %program.display(), %error, "ffprobe didn't run");
            return None;
        }
        Err(_) => {
            tracing::warn!(file = ?file, "ffprobe took too long; media info not read");
            return None;
        }
    };
    if !output.status.success() {
        tracing::debug!(
            file = ?file,
            status = %output.status,
            error = %String::from_utf8_lossy(&output.stderr).trim(),
            "ffprobe couldn't read the file"
        );
        return None;
    }
    serde_json::from_slice(&output.stdout).ok()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use denkeeper_test_support::program::stand_in_program;

    use super::*;
    use crate::media_info::model::HdrFormat;

    /// A stand-in ffprobe: its pixel formats; a PQ film for files named
    /// `film*`, with an HDR10+ first frame; nothing it can read
    /// otherwise. It logs its arguments beside itself.
    fn stand_in(folder: &Path) -> PathBuf {
        let program = folder.join("ffprobe");
        stand_in_program(
            &program,
            r#"#!/bin/sh
echo "$*" >> "$(dirname "$0")/calls"
case "$*" in
  *-show_pixel_formats*)
    echo '{"pixel_formats": [{"name": "yuv420p10le", "components": [{"bit_depth": 10}]}]}' ;;
  *-show_frames*)
    echo '{"frames": [{"side_data_list": [{"side_data_type": "HDR Dynamic Metadata SMPTE2094-40 (HDR10+)"}]}]}' ;;
  *film*)
    echo '{"streams": [{"codec_type": "video", "codec_name": "av1", "width": 1920, "height": 1040,
      "pix_fmt": "yuv420p10le", "color_primaries": "bt2020", "color_transfer": "smpte2084"},
      {"codec_type": "audio", "codec_name": "flac", "channel_layout": "stereo", "tags": {"language": "jpn"}}],
      "format": {"format_name": "matroska,webm"}}' ;;
  *) echo "Invalid data found" >&2; exit 1 ;;
esac
"#,
        );
        program
    }

    #[tokio::test]
    async fn a_stand_in_ffprobe_reads_a_film_as_upstream_does() {
        let folder = tempfile::tempdir().unwrap();
        let probe = Probe::new(stand_in(folder.path())).await.unwrap();
        let film = folder.path().join("film [BD] [AV1].mkv");
        std::fs::write(&film, b"not really a film").unwrap();
        let read = probe.read(&film).await.unwrap();
        assert_eq!((read.width, read.height), (1920, 1040), "{read:?}");
        assert_eq!(read.video_bit_depth, 10, "from the pixel formats: {read:?}");
        assert_eq!(
            read.video_hdr_format,
            HdrFormat::Hdr10Plus,
            "PQ settled by the first frame: {read:?}"
        );
        assert_eq!(read.audio_streams[0].language, "jpn", "{read:?}");
        let calls = std::fs::read_to_string(folder.path().join("calls")).unwrap();
        assert!(
            calls.contains("-probesize 50000000 -- ")
                && calls.contains("-select_streams v:0")
                && !calls.contains("150000000"),
            "upstream's probe, a frame for PQ, no second probe: {calls}"
        );
    }

    #[tokio::test]
    async fn what_ffprobe_cant_read_has_no_media_info() {
        let folder = tempfile::tempdir().unwrap();
        let probe = Probe::new(stand_in(folder.path())).await.unwrap();
        let other = folder.path().join("notes.mkv");
        std::fs::write(&other, b"text").unwrap();
        assert!(probe.read(&other).await.is_none(), "ffprobe failed");
        let image = folder.path().join("film.iso");
        std::fs::write(&image, b"disc").unwrap();
        assert!(
            probe.read(&image).await.is_none(),
            "disc images aren't read, as upstream"
        );
        let calls = std::fs::read_to_string(folder.path().join("calls")).unwrap();
        assert!(!calls.contains("film.iso"), "never asked: {calls}");
    }

    #[tokio::test]
    async fn a_program_that_isnt_ffprobe_is_not_used() {
        let folder = tempfile::tempdir().unwrap();
        let program = folder.path().join("ffprobe");
        stand_in_program(&program, "#!/bin/sh\nexit 1\n");
        assert!(
            Probe::new(program).await.is_none(),
            "it lists no pixel formats"
        );
        assert!(
            is_program(&folder.path().join("ffprobe"))
                && !is_program(&folder.path().join("missing")),
            "an executable file is a candidate"
        );
    }
}
