//! Files a download should not hold (D95): upstream's
//! `RejectedFileExtensionService`, `RejectedImportService` and the
//! torrent clients' `ValidateFileNames`, read against an indexer's
//! `failDownloads`.

use std::path::Path;

use serde_json::{Map, Value};

/// Upstream's `FileExtensions.DangerousExtensions`.
const DANGEROUS: [&str; 7] = [".arj", ".lnk", ".lzh", ".ps1", ".scr", ".vbs", ".zipx"];
/// Upstream's `FileExtensions.ExecutableExtensions`.
const EXECUTABLE: [&str; 4] = [".bat", ".cmd", ".exe", ".sh"];

/// Upstream's `FailDownloads`, the values an indexer's `failDownloads`
/// holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Executable = 0,
    Dangerous = 1,
    UserRejected = 2,
}

/// Upstream's `ImportRejection` for the files of a download.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRejection {
    pub kind: Kind,
    pub message: String,
}

/// A file's extension, lower case with its dot (upstream's
/// `Path.GetExtension`, compared ignoring case).
fn extension(file: &str) -> Option<String> {
    Path::new(file)
        .extension()
        .map(|extension| format!(".{}", extension.to_string_lossy().to_lowercase()))
}

/// The extensions of the files, once each, in the order first seen.
fn extensions<'a>(files: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for found in files.into_iter().filter_map(extension) {
        if !out.contains(&found) {
            out.push(found);
        }
    }
    out
}

/// Upstream's `GetRejection`: dangerous files first, then executables,
/// then the user's rejected extensions (`user_rejected` as
/// `media_settings::rejected_extensions` reads them).
#[must_use]
pub fn rejection<'a>(
    files: impl IntoIterator<Item = &'a str>,
    user_rejected: &[String],
) -> Option<FileRejection> {
    let found = extensions(files);
    let matching = |list: &dyn Fn(&str) -> bool| -> Vec<&str> {
        found
            .iter()
            .map(String::as_str)
            .filter(|extension| list(extension))
            .collect()
    };
    let dangerous = matching(&|extension| DANGEROUS.contains(&extension));
    if !dangerous.is_empty() {
        return Some(FileRejection {
            kind: Kind::Dangerous,
            message: format!(
                "Caution: Found potentially dangerous file with extension: {}",
                dangerous.join(", ")
            ),
        });
    }
    let executable = matching(&|extension| EXECUTABLE.contains(&extension));
    if !executable.is_empty() {
        return Some(FileRejection {
            kind: Kind::Executable,
            message: format!(
                "Caution: Found executable file with extension: {}",
                executable.join(", ")
            ),
        });
    }
    let user = matching(&|extension| user_rejected.iter().any(|rejected| rejected == extension));
    if !user.is_empty() {
        return Some(FileRejection {
            kind: Kind::UserRejected,
            message: format!(
                "Caution: Found file with user defined rejected extension: {}",
                user.join(", ")
            ),
        });
    }
    None
}

/// An indexer's `failDownloads` (an integer list; anything else is none).
#[must_use]
pub fn fail_downloads(settings: &Map<String, Value>) -> Vec<i64> {
    settings
        .get("failDownloads")
        .and_then(Value::as_array)
        .map(|values| values.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

/// Whether the indexer fails downloads holding this kind of file.
#[must_use]
pub fn fails(kind: Kind, fail_downloads: &[i64]) -> bool {
    fail_downloads.contains(&(kind as i64))
}

/// Upstream's `ValidateFileNames`: a torrent's files checked at grab time
/// against the kinds the indexer fails. The message to blocklist the
/// release with, if any.
#[must_use]
pub fn torrent_rejection(
    file_names: &[String],
    fail_downloads: &[i64],
    user_rejected: &[String],
) -> Option<String> {
    let mut dangerous = Vec::new();
    let mut executable = Vec::new();
    let mut user = Vec::new();
    for found in extensions(file_names.iter().map(String::as_str)) {
        let list = if fails(Kind::Dangerous, fail_downloads) && DANGEROUS.contains(&found.as_str())
        {
            &mut dangerous
        } else if fails(Kind::Executable, fail_downloads) && EXECUTABLE.contains(&found.as_str()) {
            &mut executable
        } else if fails(Kind::UserRejected, fail_downloads) && user_rejected.contains(&found) {
            &mut user
        } else {
            continue;
        };
        list.push(found);
    }
    let mut lines = Vec::new();
    if !dangerous.is_empty() {
        lines.push(format!(
            "Found potentially dangerous files with extensions: {}",
            dangerous.join(", ")
        ));
    }
    if !executable.is_empty() {
        lines.push(format!(
            "Found executables with extensions: {}",
            executable.join(", ")
        ));
    }
    if !user.is_empty() {
        lines.push(format!(
            "Found files with user defined rejected extensions: {}",
            user.join(", ")
        ));
    }
    (!lines.is_empty()).then(|| format!("Caution:\n{}", lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn dangerous_files_come_before_executables_and_user_extensions() {
        let user = vec![".nfo".to_owned()];
        let files = ["a/Setup.EXE", "b.lnk", "c.nfo", "d.LNK"];
        let found = rejection(files, &user).expect("rejected");
        assert_eq!(found.kind, Kind::Dangerous);
        assert_eq!(
            found.message,
            "Caution: Found potentially dangerous file with extension: .lnk"
        );
        let found = rejection(["a.exe", "b.sh", "c.nfo"], &user).expect("rejected");
        assert_eq!(found.kind, Kind::Executable);
        assert_eq!(
            found.message,
            "Caution: Found executable file with extension: .exe, .sh"
        );
        let found = rejection(["c.nfo", "d.txt"], &user).expect("rejected");
        assert_eq!(found.kind, Kind::UserRejected);
        assert_eq!(
            found.message,
            "Caution: Found file with user defined rejected extension: .nfo"
        );
        assert_eq!(rejection(["d.txt", "README"], &user), None);
    }

    #[test]
    fn torrents_are_checked_only_for_the_kinds_the_indexer_fails() {
        let names: Vec<String> = ["Show/a.exe", "Show/b.scr", "Show/c.nfo", "Show/d.mkv"]
            .map(str::to_owned)
            .to_vec();
        let user = vec![".nfo".to_owned()];
        assert_eq!(torrent_rejection(&names, &[], &user), None);
        assert_eq!(
            torrent_rejection(&names, &[0, 1, 2], &user).as_deref(),
            Some(
                "Caution:\nFound potentially dangerous files with extensions: .scr\n\
                 Found executables with extensions: .exe\n\
                 Found files with user defined rejected extensions: .nfo"
            )
        );
        assert_eq!(
            torrent_rejection(&names, &[0], &user).as_deref(),
            Some("Caution:\nFound executables with extensions: .exe")
        );
    }

    #[test]
    fn fail_downloads_read_from_the_settings() {
        let settings = |value: Value| value.as_object().cloned().unwrap_or_default();
        assert_eq!(
            fail_downloads(&settings(json!({"failDownloads": [0, 1]}))),
            [0, 1]
        );
        assert!(
            fail_downloads(&settings(json!({}))).is_empty(),
            "no stored choice fails no download"
        );
        assert!(
            fails(Kind::UserRejected, &[2]),
            "a user rejection fails the download when chosen"
        );
        assert!(
            !fails(Kind::Dangerous, &[0, 2]),
            "a dangerous file fails the download only when chosen"
        );
    }
}
