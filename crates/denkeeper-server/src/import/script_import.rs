//! Script import (D96): upstream's `ImportScriptService`. With
//! `useScriptImport` on, the media management settings' `scriptImportPath`
//! runs for each imported file with the source and destination as its
//! arguments and its library's upstream environment (`Sonarr_*`,
//! `Radarr_*`, `Lidarr_*`: the names scripts written for those read, so
//! they stay; D85). Sonarr's and Radarr's scripts say what they did in
//! their output ([`run`]); Lidarr's by their exit code
//! ([`run_by_exit_code`]).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::sqlx::{self, PgPool};
use serde_json::Value;

use crate::import::media_files::is_video;
use crate::import::transfer::Mode;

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

/// The script to run for an import: the settings' path when script
/// import is on and the path isn't blank.
#[must_use]
pub fn configured(media: &MediaManagementSettingsResource) -> Option<PathBuf> {
    media
        .script_import_path
        .as_deref()
        .filter(|path| media.use_script_import && !path.trim().is_empty())
        .map(PathBuf::from)
}

/// Upstream's `TransferMode` name, for `*_TransferMode`.
#[must_use]
pub fn transfer_mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Move => "Move",
        Mode::Copy => "Copy",
        Mode::HardlinkOrCopy => "HardLinkOrCopy",
        Mode::Hardlink => "HardLink",
    }
}

/// The general settings' `applicationUrl`, for `*_ApplicationUrl`; empty
/// when unset.
///
/// # Errors
/// The database's.
pub async fn application_url(pool: &PgPool) -> Result<String, sqlx::Error> {
    let general = denkeeper_db::client_settings::general_settings(pool).await?;
    Ok(general
        .get("applicationUrl")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

/// Runs the script with the source and destination as its arguments and
/// `environment` over Denkeeper's own, less its settings (D182), as
/// upstream's `StartAndCapture`; what it wrote is logged. Blocking.
///
/// # Errors
/// The script didn't start.
fn execute(
    script: &Path,
    source: &Path,
    destination: &Path,
    environment: &[(String, String)],
) -> Result<Output, String> {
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
    tracing::debug!(
        stdout = %String::from_utf8_lossy(&ran.stdout),
        stderr = %String::from_utf8_lossy(&ran.stderr),
        code = ?ran.status.code(),
        "import script output"
    );
    Ok(ran)
}

/// Runs the script and reads its output: stdout and stderr lines, as
/// Sonarr's and Radarr's `TryImport`. Blocking.
///
/// # Errors
/// The script didn't start, exited with an error, or its output is wrong.
pub fn run(
    script: &Path,
    source: &Path,
    destination: &Path,
    environment: &[(String, String)],
) -> Result<ScriptOutput, String> {
    let ran = execute(script, source, destination, environment)?;
    if !ran.status.success() {
        return Err(format!(
            "Script exited with non-zero exit code: {}",
            ran.status.code().unwrap_or(-1)
        ));
    }
    let stdout = String::from_utf8_lossy(&ran.stdout);
    let stderr = String::from_utf8_lossy(&ran.stderr);
    read_output(stdout.lines().chain(stderr.lines()))
}

/// [`run`] on the blocking pool.
///
/// # Errors
/// As [`run`]'s.
pub async fn run_in_background(
    script: PathBuf,
    source: PathBuf,
    destination: PathBuf,
    environment: Vec<(String, String)>,
) -> Result<ScriptOutput, String> {
    tokio::task::spawn_blocking(move || run(&script, &source, &destination, &environment))
        .await
        .unwrap_or_else(|error| Err(error.to_string()))
}

/// A script that said it placed the file (`MoveComplete` or
/// `RenameRequested`) must have left one at `placed`, the `[MediaFile]`
/// it named or else the destination: nothing else is recorded. Upstream
/// records an unnamed destination unchecked. Looked at on the blocking
/// pool.
///
/// # Errors
/// No file is at `placed`.
pub async fn check_placed(placed: &Path) -> Result<(), String> {
    let check = placed.to_path_buf();
    let exists = tokio::task::spawn_blocking(move || check.is_file())
        .await
        .unwrap_or(false);
    if exists {
        Ok(())
    } else {
        Err(format!(
            "Script output media file doesn't exist: {}",
            placed.display()
        ))
    }
}

/// Lidarr's `TryImport`: the exit code is the decision (0 the file is in
/// place, 2 in place and to be named again, 3 left to Denkeeper); the
/// output is only logged. Blocking.
///
/// # Errors
/// The script didn't start or exited with another code (Lidarr's
/// message).
pub fn run_by_exit_code(
    script: &Path,
    source: &Path,
    destination: &Path,
    environment: &[(String, String)],
) -> Result<ScriptDecision, String> {
    let ran = execute(script, source, destination, environment)?;
    decision_of_exit_code(ran.status.code())
}

/// [`run_by_exit_code`] on the blocking pool.
///
/// # Errors
/// As [`run_by_exit_code`]'s.
pub async fn run_by_exit_code_in_background(
    script: PathBuf,
    source: PathBuf,
    destination: PathBuf,
    environment: Vec<(String, String)>,
) -> Result<ScriptDecision, String> {
    tokio::task::spawn_blocking(move || {
        run_by_exit_code(&script, &source, &destination, &environment)
    })
    .await
    .unwrap_or_else(|error| Err(error.to_string()))
}

/// Lidarr's exit codes. A script killed by a signal has none, shown as
/// -1 as [`run`] shows it.
fn decision_of_exit_code(code: Option<i32>) -> Result<ScriptDecision, String> {
    match code {
        Some(0) => Ok(ScriptDecision::MoveComplete),
        Some(2) => Ok(ScriptDecision::RenameRequested),
        Some(3) => Ok(ScriptDecision::DeferMove),
        other => Err(format!(
            "Moving with script failed! Exit code {}",
            other.unwrap_or(-1)
        )),
    }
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
    fn lidarrs_exit_codes_are_the_decision() {
        for (code, decision) in [
            (Some(0), Ok(ScriptDecision::MoveComplete)),
            (Some(2), Ok(ScriptDecision::RenameRequested)),
            (Some(3), Ok(ScriptDecision::DeferMove)),
            (
                Some(1),
                Err("Moving with script failed! Exit code 1".to_owned()),
            ),
            (
                None,
                Err("Moving with script failed! Exit code -1".to_owned()),
            ),
        ] {
            assert_eq!(decision_of_exit_code(code), decision, "exit code {code:?}");
        }
    }

    #[test]
    fn upstreams_transfer_mode_names() {
        for (mode, name) in [
            (Mode::Move, "Move"),
            (Mode::Copy, "Copy"),
            (Mode::HardlinkOrCopy, "HardLinkOrCopy"),
            (Mode::Hardlink, "HardLink"),
        ] {
            assert_eq!(transfer_mode_name(mode), name, "{mode:?}");
        }
    }

    #[test]
    fn a_script_is_configured_only_when_on_with_a_path() {
        let mut media = MediaManagementSettingsResource {
            use_script_import: true,
            script_import_path: Some("/scripts/import.sh".to_owned()),
            ..MediaManagementSettingsResource::default()
        };
        assert_eq!(
            configured(&media),
            Some(PathBuf::from("/scripts/import.sh")),
            "on, with a path"
        );
        media.script_import_path = Some("  ".to_owned());
        assert_eq!(configured(&media), None, "a blank path");
        media.script_import_path = Some("/scripts/import.sh".to_owned());
        media.use_script_import = false;
        assert_eq!(configured(&media), None, "turned off");
    }

    /// The script gets its arguments and environment; Sonarr's and
    /// Radarr's protocol reads its output, Lidarr's its exit code.
    #[test]
    fn a_script_runs_with_its_arguments_and_environment() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().unwrap();
        let script = folder.path().join("import.sh");
        let seen = folder.path().join("seen.txt");
        std::fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s|%s|%s\\n' \"$1\" \"$2\" \"$Radarr_Movie_Title\" > '{seen}'\n\
                 echo '[MoveStatus] DeferMove'\nexit \"$CODE\"\n",
                seen = seen.display()
            ),
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let title = ("Radarr_Movie_Title".to_owned(), "Possible Heist".to_owned());
        let environment = |code: &str| vec![title.clone(), ("CODE".to_owned(), code.to_owned())];
        let (source, destination) = (Path::new("/in/a.mkv"), Path::new("/out/b.mkv"));
        let output = run(&script, source, destination, &environment("0")).unwrap();
        assert_eq!(
            output.decision,
            ScriptDecision::DeferMove,
            "read from its output"
        );
        assert_eq!(
            std::fs::read_to_string(&seen).unwrap(),
            "/in/a.mkv|/out/b.mkv|Possible Heist\n",
            "its arguments and environment"
        );
        assert_eq!(
            run(&script, source, destination, &environment("2")),
            Err("Script exited with non-zero exit code: 2".to_owned()),
            "a failing script"
        );
        assert_eq!(
            run_by_exit_code(&script, source, destination, &environment("2")),
            Ok(ScriptDecision::RenameRequested),
            "Lidarr's: the exit code, not the output"
        );
        assert_eq!(
            run_by_exit_code(&script, source, destination, &environment("0")),
            Ok(ScriptDecision::MoveComplete),
            "Lidarr's 0"
        );
        assert_eq!(
            run_by_exit_code(&script, source, destination, &environment("5")),
            Err("Moving with script failed! Exit code 5".to_owned()),
            "Lidarr's failure"
        );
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
        assert!(
            !output.import_extras,
            "[PreventExtraImport] turns the extras' import off"
        );

        let plain = read_output(["[MoveStatus]DeferMove"]).unwrap();
        assert_eq!(plain.decision, ScriptDecision::DeferMove);
        assert!(
            plain.import_extras && plain.media_file.is_none(),
            "without output lines, extras import and no media file is named"
        );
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
