//! [`LogFiles`]: the log folder as upstream's log file list sees it (live
//! daily files and the archived days, by their original names), and the
//! job that moves old days into the archive (D33).

use std::io;
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;

use chrono::{DateTime, NaiveDate, TimeDelta, Utc};
use tokio::io::AsyncWriteExt;
use tokio::sync::Mutex;

use crate::logs::log_archive::{self, ARCHIVE_NAME, DayHeader};
use crate::logs::zstd_frames::{self, Frame};

/// The daily files' names: `denkeeper.YYYY-MM-DD.txt` (upstream's log file
/// routes take `[-.a-zA-Z0-9]+.txt`).
pub const FILE_PREFIX: &str = "denkeeper";
/// The name before the rename (D85): such files are still listed, read and
/// archived.
pub const OLD_FILE_PREFIX: &str = "sonarr-rs";
pub const FILE_SUFFIX: &str = "txt";

#[derive(Debug, Clone)]
pub struct LogFiles {
    pub directory: PathBuf,
    /// Days a file stays as is (upstream's `LogFileRetentionDays`).
    pub retention_days: u32,
    pub level: u32,
    pub zstd_command: String,
    /// One archiving run at a time.
    running: Arc<Mutex<()>>,
}

/// A log file as the list shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogFileEntry {
    pub name: String,
    pub last_write: DateTime<Utc>,
    pub archived: bool,
}

/// What an archiving run did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ArchiveReport {
    pub archived: usize,
    /// Compressed by the built-in encoder because `zstd` wasn't usable.
    pub fallback: usize,
}

/// Upstream's file name rule: letters, digits, `-` and `.`, ending `.txt`;
/// nothing that could leave the folder.
pub fn valid_name(name: &str) -> bool {
    name.len() > 4
        && name.ends_with(".txt")
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
}

/// The day a daily file covers, from its name.
pub fn file_day(name: &str) -> Option<NaiveDate> {
    let date = name
        .strip_prefix(FILE_PREFIX)
        .or_else(|| name.strip_prefix(OLD_FILE_PREFIX))?
        .strip_prefix('.')?
        .strip_suffix(FILE_SUFFIX)?
        .strip_suffix('.')?;
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

impl LogFiles {
    pub fn new(directory: PathBuf, retention_days: u32, level: u32, zstd_command: String) -> Self {
        Self {
            directory,
            retention_days,
            level,
            zstd_command,
            running: Arc::default(),
        }
    }

    fn archive_path(&self) -> PathBuf {
        self.directory.join(ARCHIVE_NAME)
    }

    /// Live files and archived days, newest first; a day both live and
    /// archived (a run stopped before deleting) shows once, as live.
    ///
    /// # Errors
    /// I/O errors reading the folder or the archive.
    pub async fn list(&self) -> io::Result<Vec<LogFileEntry>> {
        let files = self.clone();
        tokio::task::spawn_blocking(move || files.list_blocking())
            .await
            .map_err(io::Error::other)?
    }

    fn list_blocking(&self) -> io::Result<Vec<LogFileEntry>> {
        let mut entries = Vec::new();
        let read_dir = match std::fs::read_dir(&self.directory) {
            Ok(read_dir) => read_dir,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(entries),
            Err(error) => return Err(error),
        };
        for item in read_dir {
            let item = item?;
            let name = item.file_name().to_string_lossy().into_owned();
            let metadata = item.metadata()?;
            if !metadata.is_file() || !valid_name(&name) {
                continue;
            }
            let last_write = metadata
                .modified()
                .map(DateTime::<Utc>::from)
                .unwrap_or_default();
            entries.push(LogFileEntry {
                name,
                last_write,
                archived: false,
            });
        }
        for day in log_archive::read_index(&self.archive_path())?.days {
            if entries.iter().any(|entry| entry.name == day.header.name) {
                continue;
            }
            entries.push(LogFileEntry {
                name: day.header.name,
                last_write: day.header.modified,
                archived: true,
            });
        }
        entries.sort_by(|a, b| b.last_write.cmp(&a.last_write).then(b.name.cmp(&a.name)));
        Ok(entries)
    }

    /// A file's text: the live file, else its day from the archive
    /// (decompressing only that day). `None` when neither has it.
    ///
    /// # Errors
    /// I/O errors, or an archived day that doesn't decompress.
    pub async fn read(&self, name: &str) -> io::Result<Option<Vec<u8>>> {
        if !valid_name(name) {
            return Ok(None);
        }
        let files = self.clone();
        let name = name.to_owned();
        tokio::task::spawn_blocking(move || {
            match std::fs::read(files.directory.join(&name)) {
                Ok(bytes) => return Ok(Some(bytes)),
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error),
            }
            let archive = files.archive_path();
            let index = log_archive::read_index(&archive)?;
            match index.days.iter().rev().find(|day| day.header.name == name) {
                Some(day) => log_archive::read_day(&archive, day).map(Some),
                None => Ok(None),
            }
        })
        .await
        .map_err(io::Error::other)?
    }

    /// Moves every daily file older than the retention into the archive,
    /// oldest first: compress, append (synced), then delete. A file whose
    /// day is already archived (a run stopped before deleting) is deleted.
    ///
    /// # Errors
    /// I/O errors; days archived before the error stay archived.
    pub async fn archive_old(&self, today: NaiveDate) -> io::Result<ArchiveReport> {
        let _running = self.running.lock().await;
        let cutoff = today - TimeDelta::days(i64::from(self.retention_days));
        let mut due: Vec<(NaiveDate, String)> = match std::fs::read_dir(&self.directory) {
            Ok(read_dir) => read_dir
                .filter_map(Result::ok)
                .filter_map(|item| {
                    let name = item.file_name().to_string_lossy().into_owned();
                    file_day(&name)
                        .filter(|day| *day < cutoff)
                        .map(|day| (day, name))
                })
                .collect(),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(ArchiveReport::default());
            }
            Err(error) => return Err(error),
        };
        due.sort();
        let archive = self.archive_path();
        let mut report = ArchiveReport::default();
        for (day, name) in due {
            let path = self.directory.join(&name);
            let archived_path = archive.clone();
            let already = tokio::task::spawn_blocking({
                let name = name.clone();
                move || {
                    log_archive::read_index(&archived_path)
                        .map(|index| index.days.iter().any(|day| day.header.name == name))
                }
            })
            .await
            .map_err(io::Error::other)??;
            if already {
                tokio::fs::remove_file(&path).await?;
                continue;
            }
            let content = tokio::fs::read(&path).await?;
            let modified = tokio::fs::metadata(&path)
                .await?
                .modified()
                .map(DateTime::<Utc>::from)
                .unwrap_or_default();
            let (compressed, used_fallback) = self.compress(&content).await;
            let header = DayHeader::new(&name, day, modified, &content, compressed.len() as u64);
            let archived_path = archive.clone();
            tokio::task::spawn_blocking(move || {
                log_archive::append_day(&archived_path, &header, &compressed)
            })
            .await
            .map_err(io::Error::other)??;
            tokio::fs::remove_file(&path).await?;
            report.archived += 1;
            report.fallback += usize::from(used_fallback);
        }
        Ok(report)
    }

    /// One zstd frame of `content`: from the `zstd` program at the
    /// configured level, else (missing, failing, or output that isn't one
    /// frame) the built-in encoder, which only knows zstd's fastest level.
    async fn compress(&self, content: &[u8]) -> (Vec<u8>, bool) {
        match self.run_zstd(content).await {
            Ok(frame) => (frame, false),
            Err(error) => {
                tracing::warn!(
                    command = %self.zstd_command,
                    %error,
                    "log archive: the zstd program isn't usable; using the built-in (much weaker) compressor"
                );
                let frame = ruzstd::encoding::compress_to_vec(
                    content,
                    ruzstd::encoding::CompressionLevel::Fastest,
                );
                (frame, true)
            }
        }
    }

    async fn run_zstd(&self, content: &[u8]) -> io::Result<Vec<u8>> {
        let mut command = tokio::process::Command::new(&self.zstd_command);
        command.arg(format!("-{}", self.level));
        if self.level > 19 {
            command.arg("--ultra");
        }
        let mut child = command
            .args(["-q", "-c", "--no-progress", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let mut stdin = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("no stdin"))?;
        let input = content.to_vec();
        let writer = tokio::spawn(async move {
            stdin.write_all(&input).await?;
            stdin.shutdown().await
        });
        let output = child.wait_with_output().await?;
        writer.await.map_err(io::Error::other)??;
        if !output.status.success() {
            return Err(io::Error::other(format!(
                "zstd failed ({}): {}",
                output.status,
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        // Exactly one data frame, so the archive's sizes hold.
        let mut reader = output.stdout.as_slice();
        match zstd_frames::next_frame(&mut reader)? {
            Some(Frame::Data { length }) if length == output.stdout.len() as u64 => {
                Ok(output.stdout)
            }
            _ => Err(io::Error::other("zstd's output isn't a single frame")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_follow_upstreams_rule() {
        assert!(
            valid_name("denkeeper.2026-12-01.txt"),
            "a day's log file has a valid name"
        );
        assert_eq!(
            file_day("sonarr-rs.2026-12-01.txt"),
            NaiveDate::from_ymd_opt(2026, 12, 1),
            "files from before the rename"
        );
        assert!(
            !valid_name("../secret.txt"),
            "a name that climbs out of the folder is refused"
        );
        assert!(
            !valid_name("archive.log.zst"),
            "a file that isn't a day's log is refused"
        );
        assert_eq!(
            file_day("denkeeper.2026-12-01.txt"),
            NaiveDate::from_ymd_opt(2026, 12, 1)
        );
        assert_eq!(file_day("other.2026-12-01.txt"), None);
    }

    async fn archive_with(command: &str) -> (tempfile::TempDir, LogFiles, ArchiveReport) {
        let folder = tempfile::tempdir().unwrap();
        for day in ["2026-11-01", "2026-11-02", "2026-12-06"] {
            let text = format!("{day}T10:00:00Z  INFO line for {day}\n").repeat(200);
            std::fs::write(folder.path().join(format!("denkeeper.{day}.txt")), text).unwrap();
        }
        let files = LogFiles::new(folder.path().to_path_buf(), 7, 19, command.to_owned());
        let today = NaiveDate::from_ymd_opt(2026, 12, 7).unwrap();
        let report = files.archive_old(today).await.unwrap();
        (folder, files, report)
    }

    #[tokio::test]
    async fn old_days_move_into_the_archive_and_still_list_and_open() {
        let (folder, files, report) = archive_with("zstd").await;
        assert_eq!(report.archived, 2, "only days older than seven");
        let installed = std::process::Command::new("zstd")
            .arg("--version")
            .output()
            .is_ok();
        if installed {
            assert_eq!(report.fallback, 0, "the zstd program compressed");
        }
        assert!(
            !folder.path().join("denkeeper.2026-11-01.txt").exists(),
            "an old day's text file is gone once archived"
        );
        assert!(
            folder.path().join("denkeeper.2026-12-06.txt").exists(),
            "a recent day's text file stays"
        );
        let names: Vec<(String, bool)> = files
            .list()
            .await
            .unwrap()
            .into_iter()
            .map(|entry| (entry.name, entry.archived))
            .collect();
        assert_eq!(
            names,
            [
                ("denkeeper.2026-12-06.txt".to_owned(), false),
                ("denkeeper.2026-11-02.txt".to_owned(), true),
                ("denkeeper.2026-11-01.txt".to_owned(), true),
            ],
            "newest first by last write; archived days keep their names"
        );
        let text = files
            .read("denkeeper.2026-11-01.txt")
            .await
            .unwrap()
            .unwrap();
        assert!(
            String::from_utf8(text)
                .unwrap()
                .starts_with("2026-11-01T10:00:00Z"),
            "an archived day still opens, with its lines"
        );
        assert_eq!(files.read("denkeeper.2020-01-01.txt").await.unwrap(), None);
        assert_eq!(files.read("../etc/passwd").await.unwrap(), None);
        // A second run has nothing to do.
        let again = files
            .archive_old(NaiveDate::from_ymd_opt(2026, 12, 7).unwrap())
            .await
            .unwrap();
        assert_eq!(again, ArchiveReport::default());
    }

    #[tokio::test]
    async fn without_the_zstd_program_the_built_in_encoder_steps_in() {
        let (_folder, files, report) = archive_with("/nonexistent/zstd").await;
        assert_eq!((report.archived, report.fallback), (2, 2));
        let text = files
            .read("denkeeper.2026-11-02.txt")
            .await
            .unwrap()
            .unwrap();
        assert!(
            String::from_utf8(text)
                .unwrap()
                .contains("line for 2026-11-02"),
            "a day the built-in encoder archived still opens, with its lines"
        );
    }

    #[tokio::test]
    async fn a_day_already_archived_is_only_deleted() {
        let (folder, files, _) = archive_with("/nonexistent/zstd").await;
        // As if a run stopped between appending and deleting.
        std::fs::write(folder.path().join("denkeeper.2026-11-01.txt"), "again\n").unwrap();
        let report = files
            .archive_old(NaiveDate::from_ymd_opt(2026, 12, 7).unwrap())
            .await
            .unwrap();
        assert_eq!(report.archived, 0);
        assert!(
            !folder.path().join("denkeeper.2026-11-01.txt").exists(),
            "a day already in the archive only loses its text file"
        );
        let index = log_archive::read_index(&folder.path().join(ARCHIVE_NAME)).unwrap();
        assert_eq!(index.days.len(), 2, "no duplicate day");
    }
}
