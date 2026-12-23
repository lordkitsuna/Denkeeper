//! Script import (D96): upstream's `ImportScriptService`. With
//! `useScriptImport` on, the media management settings' `scriptImportPath`
//! runs for each imported file with the source and destination as its
//! arguments and upstream's `Sonarr_*` environment (the names scripts
//! written for Sonarr read, so they stay; D85), and its output says what
//! it did.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::import::media_files::is_video;

/// Upstream's `ScriptImportDecision`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptDecision {
    /// The script placed the file (the default).
    MoveComplete,
    /// The script placed the file; it is renamed by the naming settings.
    RenameRequested,
    /// The script did nothing: the file is imported as without a script.
    DeferMove,
}

/// What the script's output said (upstream's `ScriptImportInfo`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptOutput {
    /// `[MediaFile] path`: where the file ended up, if not the destination.
    pub media_file: Option<PathBuf>,
    /// `[ExtraFile] path`s.
    pub extra_files: Vec<PathBuf>,
    pub decision: ScriptDecision,
    /// False after `[PreventExtraImport]`.
    pub import_extras: bool,
}

/// Upstream's `ProcessOutput`. A media file must be a video that exists,
/// and only one may be named; a missing extra file is only logged.
///
/// # Errors
/// Upstream's `ScriptImportException` messages.
pub fn read_output<'a>(lines: impl IntoIterator<Item = &'a str>) -> Result<ScriptOutput, String> {
    let mut output = ScriptOutput {
        media_file: None,
        extra_files: Vec::new(),
        decision: ScriptDecision::MoveComplete,
        import_extras: true,
    };
    for line in lines {
        if let Some(name) = tagged(line, "[MediaFile]") {
            if output.media_file.is_some() {
                return Err(
                    "Script output contains multiple media files. Only one media file can be returned."
                        .to_owned(),
                );
            }
            let path = PathBuf::from(name);
            if !is_video(&path) {
                return Err(format!("Script output contains invalid media file: {name}"));
            }
            if !path.is_file() {
                return Err(format!(
                    "Script output contains non-existent media file: {name}"
                ));
            }
            output.media_file = Some(path);
        } else if let Some(name) = tagged(line, "[ExtraFile]") {
            let path = PathBuf::from(name);
            if !path.is_file() {
                tracing::warn!(
                    file = name,
                    "script output contains non-existent possible extra file"
                );
            }
            output.extra_files.push(path);
        } else if line == "[PreventExtraImport]" {
            output.import_extras = false;
        } else if let Some(status) = tagged(line, "[MoveStatus]") {
            match status {
                "MoveComplete" => output.decision = ScriptDecision::MoveComplete,
                "RenameRequested" => output.decision = ScriptDecision::RenameRequested,
                "DeferMove" => output.decision = ScriptDecision::DeferMove,
                _ => {}
            }
        }
    }
    Ok(output)
}

/// The rest of a `tag` line, after at most one whitespace character
/// (upstream's `\[Tag\]\s?(.+)`); `None` when it is empty.
fn tagged<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    let rest = line.strip_prefix(tag)?;
    let rest = rest
        .strip_prefix(|c: char| c.is_whitespace())
        .unwrap_or(rest);
    (!rest.is_empty()).then_some(rest)
}

/// Runs the script and reads its output: stdout and stderr lines, as
/// upstream's `StartAndCapture`. Blocking.
///
/// # Errors
/// The script didn't start, exited with an error, or its output is wrong.
pub fn run(
    script: &Path,
    source: &Path,
    destination: &Path,
    environment: &[(String, String)],
) -> Result<ScriptOutput, String> {
    tracing::debug!(script = %script.display(), "executing import script");
    let mut command = Command::new(script);
    for (name, _) in std::env::vars_os() {
        if kept_from_scripts(&name) {
            command.env_remove(name);
        }
    }
    let ran = command
        .arg(source)
        .arg(destination)
        .envs(environment.iter().map(|(name, value)| (name, value)))
        .output()
        .map_err(|error| format!("Script {} couldn't start: {error}", script.display()))?;
    let stdout = String::from_utf8_lossy(&ran.stdout);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    tracing::debug!(%stdout, %stderr, "import script output");
    if !ran.status.success() {
        return Err(format!(
            "Script exited with non-zero exit code: {}",
            ran.status.code().unwrap_or(-1)
        ));
    }
    read_output(stdout.lines().chain(stderr.lines()))
}

/// Whether the variable `name` of Denkeeper's own environment is kept
/// from an import script (D182): its settings (`DENKEEPER_*`, and the
/// names from before the rename) hold the database's connection string
/// and the API keys, and PostgreSQL's `PG*` variables may hold a
/// password. A script gets the rest, as upstream's do.
fn kept_from_scripts(name: &std::ffi::OsStr) -> bool {
    let name = name.to_string_lossy();
    name.starts_with("DENKEEPER_")
        || name.starts_with("SONARR_RS_")
        || name.starts_with("PG")
        || name == "DATABASE_URL"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn denkeepers_settings_are_kept_from_scripts() {
        for name in [
            "DENKEEPER_DATABASE_URL",
            "DENKEEPER_API_KEY",
            "SONARR_RS_TMDB_API_KEY",
            "PGPASSWORD",
            "DATABASE_URL",
        ] {
            assert!(kept_from_scripts(name.as_ref()), "{name}");
        }
        for name in ["PATH", "HOME", "LANG", "Sonarr_EventType"] {
            assert!(!kept_from_scripts(name.as_ref()), "{name}");
        }
    }

    #[test]
    fn output_lines_set_the_decision_and_files() {
        let folder = tempfile::tempdir().unwrap();
        let video = folder.path().join("a.mkv");
        std::fs::write(&video, b"x").unwrap();
        let media = format!("[MediaFile] {}", video.display());
        let output = read_output([
            "hello",
            media.as_str(),
            "[ExtraFile]/nowhere/a.srt",
            "[PreventExtraImport]",
            "[MoveStatus] RenameRequested",
        ])
        .unwrap();
        assert_eq!(output.media_file, Some(video));
        assert_eq!(output.extra_files, [PathBuf::from("/nowhere/a.srt")]);
        assert_eq!(output.decision, ScriptDecision::RenameRequested);
        assert!(!output.import_extras);

        let plain = read_output(["[MoveStatus]DeferMove"]).unwrap();
        assert_eq!(plain.decision, ScriptDecision::DeferMove);
        assert!(plain.import_extras && plain.media_file.is_none());
        assert_eq!(
            read_output([]).unwrap().decision,
            ScriptDecision::MoveComplete
        );

        assert_eq!(
            read_output([media.as_str(), media.as_str()]),
            Err(
                "Script output contains multiple media files. Only one media file can be returned."
                    .to_owned()
            )
        );
        assert_eq!(
            read_output(["[MediaFile] /x/a.txt"]),
            Err("Script output contains invalid media file: /x/a.txt".to_owned())
        );
        assert_eq!(
            read_output(["[MediaFile] /x/a.mkv"]),
            Err("Script output contains non-existent media file: /x/a.mkv".to_owned())
        );
    }
}
