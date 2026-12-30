//! Backups (upstream's `BackupService`; D60): a zip of the config file
//! and, when `backup.database_dump` is on, a `pg_dump` of the database.
//! Upstream backs up only its config when the database is PostgreSQL; the
//! dump is Denkeeper's addition, optional because it needs a program
//! outside Denkeeper. A dump that can't be made never fails the backup:
//! the zip is written without it and a health warning says why.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use chrono::{DateTime, Local, Utc};
use denkeeper_api::GeneralSettingsResource;
use denkeeper_db::Secret;
use denkeeper_db::client_settings;
use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::sqlx::PgPool;

use crate::config::BackupConfig;
use crate::config_file;

/// Upstream's default `BackupFolder`, used when the setting is empty.
const DEFAULT_FOLDER: &str = "Backups";
/// The dump's name inside the zip.
pub const DUMP_NAME: &str = "denkeeper.dump";
/// The dump's name in backups made before the rename (D85), still restored.
pub const OLD_DUMP_NAME: &str = "sonarr-rs.dump";
/// The version in backup names; the one `/system/status` reports.
const VERSION: &str = "5.0.0.0";
/// The suffix of a zip or dump while it is written.
const PARTIAL_SUFFIX: &str = ".partial~";
/// How long a partial file stays untouched before it counts as left by a
/// crash. Backups run one at a time (a disk-access command), but one
/// given up on keeps writing in its blocking task, so a recent partial
/// may still be in use.
const STALE_PARTIAL: Duration = Duration::from_secs(86_400);

/// Upstream's `BackupType`: the subfolder and the API's `type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKind {
    Scheduled,
    Manual,
    Update,
}

impl BackupKind {
    pub const ALL: [Self; 3] = [Self::Scheduled, Self::Manual, Self::Update];

    /// The API's value and the subfolder's name.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Manual => "manual",
            Self::Update => "update",
        }
    }

    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == text)
    }

    /// .NET's `ToString`, which upstream's ids hash.
    fn enum_name(self) -> &'static str {
        match self {
            Self::Scheduled => "Scheduled",
            Self::Manual => "Manual",
            Self::Update => "Update",
        }
    }
}

/// A backup on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub name: String,
    pub kind: BackupKind,
    pub size: i64,
    pub time: DateTime<Utc>,
}

impl Backup {
    /// Upstream's `HashConverter.GetHashInt31($"backup-{type}-{name}")`.
    #[must_use]
    pub fn id(&self) -> i32 {
        crate::upstream_hash::hash_int31(&format!("backup-{}-{}", self.kind.enum_name(), self.name))
    }
}

/// How to dump the database.
#[derive(Debug, Clone)]
pub struct DumpSetup {
    pub pg_dump_command: String,
    pub database_url: Option<Secret>,
}

/// The dump setup when `backup.database_dump` is on; `None` when it's off.
static SETUP: OnceLock<Option<DumpSetup>> = OnceLock::new();
/// Why the last dump wasn't made; cleared by one that was.
static DUMP_FAILURE: Mutex<Option<String>> = Mutex::new(None);

/// Keeps the backup settings for [`create`]; `main` calls it once.
pub fn record(config: &BackupConfig, database_url: Option<Secret>) {
    let _ = SETUP.set(config.database_dump.then(|| DumpSetup {
        pg_dump_command: config.pg_dump_command.clone(),
        database_url,
    }));
}

fn remember_dump_failure(failure: Option<String>) {
    if let Ok(mut slot) = DUMP_FAILURE.lock() {
        *slot = failure;
    }
}

/// The backup folder: the setting, `Backups` when empty; a relative one
/// is under the config file's folder (upstream's app data folder), or the
/// working directory without a config file.
#[must_use]
pub fn root_folder(setting: Option<&str>) -> PathBuf {
    let setting = setting
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .unwrap_or(DEFAULT_FOLDER);
    let folder = Path::new(setting);
    if folder.is_absolute() {
        return folder.to_path_buf();
    }
    config_file::path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .filter(|parent| !parent.as_os_str().is_empty())
        .map_or_else(|| folder.to_path_buf(), |parent| parent.join(folder))
}

/// Upstream's `BackupFileRegex`:
/// `(nzbdrone|sonarr)_backup_(v[0-9.]+_)?[._0-9]+\.zip`, ignoring case.
#[must_use]
pub fn is_backup_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(rest) = lower
        .strip_prefix("sonarr_backup_")
        .or_else(|| lower.strip_prefix("nzbdrone_backup_"))
    else {
        return false;
    };
    let Some(rest) = rest.strip_suffix(".zip") else {
        return false;
    };
    let digits = |text: &str| {
        !text.is_empty()
            && text
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
    };
    if digits(rest) {
        return true;
    }
    // `v1.2.3_` then the date.
    rest.strip_prefix('v')
        .and_then(|rest| rest.split_once('_'))
        .is_some_and(|(version, date)| {
            !version.is_empty()
                && version.chars().all(|c| c.is_ascii_digit() || c == '.')
                && digits(date)
        })
}

/// Blocking: the backups under `root`, newest first.
#[must_use]
pub fn list(root: &Path) -> Vec<Backup> {
    let mut backups = Vec::new();
    for kind in BackupKind::ALL {
        let Ok(entries) = fs::read_dir(root.join(kind.as_str())) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if !metadata.is_file() || !is_backup_name(&name) {
                continue;
            }
            backups.push(Backup {
                name,
                kind,
                size: i64::try_from(metadata.len()).unwrap_or(i64::MAX),
                time: metadata
                    .modified()
                    .map_or_else(|_| Utc::now(), DateTime::<Utc>::from),
            });
        }
    }
    backups.sort_by_key(|backup| std::cmp::Reverse(backup.time));
    backups
}

/// The file of a backup.
#[must_use]
pub fn file(root: &Path, backup: &Backup) -> PathBuf {
    root.join(backup.kind.as_str()).join(&backup.name)
}

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("Backup folder {0} is not writable: {1}")]
    Folder(String, io::Error),
    #[error("Unable to write backup {0}: {1}")]
    Write(String, io::Error),
    #[error(
        "Nothing to back up: Denkeeper was started without a config file and backup.database_dump is off"
    )]
    Nothing,
    #[error(
        "Nothing to back up: Denkeeper was started without a config file and the database dump failed: {0}"
    )]
    DumpFailed(String),
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Created {
    pub path: PathBuf,
    /// Why the zip has no database dump, when one was asked for.
    pub dump_failure: Option<String>,
}

/// What goes in a backup.
#[derive(Debug, Clone, Default)]
pub struct Sources {
    /// The config file.
    pub config: Option<PathBuf>,
    /// Set when the database is to be dumped.
    pub dump: Option<DumpSetup>,
}

impl Sources {
    /// The running server's: its config file and the dump setup.
    #[must_use]
    pub fn running() -> Self {
        Self {
            config: config_file::path().filter(|path| path.is_file()),
            dump: SETUP.get().cloned().flatten(),
        }
    }
}

/// Which old backups [`create_with`] removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Retention {
    /// Those older than this many days; less than a day counts as a day.
    Days(i32),
    /// None: the general settings can't be read, so their retention isn't
    /// known, and backups are never removed on a default.
    Unknown,
}

impl Retention {
    /// The retention `settings` name; [`Retention::Unknown`] without them.
    #[must_use]
    pub fn of(settings: Option<&GeneralSettingsResource>) -> Self {
        settings.map_or(Self::Unknown, |settings| {
            Self::Days(settings.backup_retention)
        })
    }
}

/// [`create_with`] with a known retention, in days.
///
/// # Errors
/// As [`create_with`].
pub fn create(
    root: &Path,
    kind: BackupKind,
    retention_days: i32,
    now: DateTime<Local>,
    sources: &Sources,
) -> Result<Created, BackupError> {
    create_with(root, kind, Retention::Days(retention_days), now, sources)
}

/// Blocking: writes a backup of `kind` under `root`, then removes backups
/// of the same kind older than the retention (not manual ones, as
/// upstream; none when it is unknown). Unlike upstream, old backups go
/// only once the new one is written, and while dumps are on the newest
/// backup holding one stays whatever its age: a run of failed dumps
/// writes config-only backups, which must not age out the last copy of
/// the database.
///
/// # Errors
/// The folder or the zip can't be written, or there is nothing to put in it.
pub fn create_with(
    root: &Path,
    kind: BackupKind,
    retention: Retention,
    now: DateTime<Local>,
    sources: &Sources,
) -> Result<Created, BackupError> {
    let folder = root.join(kind.as_str());
    fs::create_dir_all(&folder)
        .map_err(|error| BackupError::Folder(folder.display().to_string(), error))?;
    clean_up_partials(root, SystemTime::now());
    let name = format!(
        "sonarr_backup_v{VERSION}_{}.zip",
        now.format("%Y.%m.%d_%H.%M.%S")
    );
    let path = folder.join(&name);
    let partial = folder.join(format!("{name}{PARTIAL_SUFFIX}"));
    let config = sources.config.as_deref();
    let (dump, dump_failure) = match &sources.dump {
        Some(setup) => match dump_database(setup, &folder) {
            Ok(dump) => (Some(dump), None),
            Err(failure) => (None, Some(failure)),
        },
        None => (None, None),
    };
    if config.is_none() && dump.is_none() {
        return Err(dump_failure.map_or(BackupError::Nothing, BackupError::DumpFailed));
    }
    let written =
        write_zip(&partial, config, dump.as_deref()).and_then(|()| fs::rename(&partial, &path));
    if let Some(dump) = &dump {
        let _ = fs::remove_file(dump);
    }
    if let Err(error) = written {
        let _ = fs::remove_file(&partial);
        return Err(BackupError::Write(path.display().to_string(), error));
    }
    match (kind, retention) {
        (BackupKind::Manual, _) => {}
        (_, Retention::Unknown) => {
            tracing::warn!(
                folder = %folder.display(),
                "the backup retention isn't known (general settings unreadable): old backups kept"
            );
        }
        (_, Retention::Days(retention_days)) => {
            let dumps = if sources.dump.is_some() {
                DumpBackups::KeepNewest
            } else {
                DumpBackups::AgeOut
            };
            clean_up(&folder, retention_days, SystemTime::now(), dumps);
        }
    }
    Ok(Created { path, dump_failure })
}

/// Whether [`clean_up`] spares the newest backup holding a database dump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DumpBackups {
    /// Dumps are on: the newest backup with one stays, however old.
    KeepNewest,
    /// Dumps are off: every backup ages out alike.
    AgeOut,
}

/// Upstream's `CleanupOldBackups`: by the file's last write. A retention
/// under a day (a stored 0, which the API refuses) keeps a day, so a new
/// backup never removes the ones just made.
fn clean_up(folder: &Path, retention_days: i32, now: SystemTime, dumps: DumpBackups) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    let keep = Duration::from_secs(u64::try_from(retention_days.max(1)).unwrap_or(1) * 86_400);
    let mut backups: Vec<(PathBuf, String, SystemTime)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_backup_name(&name) {
            continue;
        }
        let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) else {
            continue;
        };
        backups.push((entry.path(), name, modified));
    }
    backups.sort_by_key(|(_, _, modified)| std::cmp::Reverse(*modified));
    let spared = match dumps {
        DumpBackups::KeepNewest => backups.iter().position(|(path, _, _)| holds_dump(path)),
        DumpBackups::AgeOut => None,
    };
    for (index, (path, name, modified)) in backups.iter().enumerate() {
        if *modified + keep >= now {
            continue;
        }
        if spared == Some(index) {
            tracing::debug!(backup = %name, "keeping old backup: the newest with the database");
            continue;
        }
        tracing::debug!(backup = %name, "deleting old backup");
        if let Err(error) = fs::remove_file(path) {
            tracing::warn!(backup = %name, %error, "could not delete old backup");
        }
    }
}

/// A zip or dump [`create`] was writing: a backup's name or the dump's,
/// with [`PARTIAL_SUFFIX`].
fn is_partial_name(name: &str) -> bool {
    name.strip_suffix(PARTIAL_SUFFIX)
        .is_some_and(|written| written == DUMP_NAME || is_backup_name(written))
}

/// Removes the partial zips and dumps a crash left in `root`'s backup
/// folders, once untouched for [`STALE_PARTIAL`]. Their names are no
/// backup's, so retention never sees them; other files are left alone.
fn clean_up_partials(root: &Path, now: SystemTime) {
    for kind in BackupKind::ALL {
        let Ok(entries) = fs::read_dir(root.join(kind.as_str())) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if !is_partial_name(&name) {
                continue;
            }
            let stale = entry.metadata().is_ok_and(|metadata| {
                metadata.is_file()
                    && metadata
                        .modified()
                        .is_ok_and(|modified| modified + STALE_PARTIAL < now)
            });
            if !stale {
                continue;
            }
            tracing::info!(file = %name, "deleting a partial backup file left by a crash");
            if let Err(error) = fs::remove_file(entry.path()) {
                tracing::warn!(file = %name, %error, "could not delete a partial backup file");
            }
        }
    }
}

/// Whether the zip at `path` has a database dump in it; reads only its
/// central directory.
fn holds_dump(path: &Path) -> bool {
    File::open(path)
        .ok()
        .and_then(|file| zip::ZipArchive::new(file).ok())
        .is_some_and(|archive| {
            archive.index_for_name(DUMP_NAME).is_some()
                || archive.index_for_name(OLD_DUMP_NAME).is_some()
        })
}

/// Owner-only: a backup holds the database URL and the API key.
pub(crate) fn private_file(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
}

fn write_zip(path: &Path, config: Option<&Path>, dump: Option<&Path>) -> io::Result<()> {
    let mut zip = zip::ZipWriter::new(private_file(path)?);
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Stored)
        .large_file(true)
        .unix_permissions(0o600);
    let entries = config
        .map(|config| {
            let name = config.file_name().map_or_else(
                || "config.toml".into(),
                |name| name.to_string_lossy().into_owned(),
            );
            (name, config)
        })
        .into_iter()
        .chain(dump.map(|dump| (DUMP_NAME.to_owned(), dump)));
    for (name, source) in entries {
        zip.start_file(name, options).map_err(io::Error::other)?;
        io::copy(&mut File::open(source)?, &mut zip)?;
    }
    zip.finish().map_err(io::Error::other)?.sync_all()
}

/// A `postgres://` URL as `pg_dump` takes it: without the password, in
/// the user part or a `password=` parameter (it goes through
/// `PGPASSWORD`, kept out of the process list), and with sqlx's
/// spellings of libpq's parameters. Parameters only sqlx knows are left
/// out.
pub(crate) fn libpq_url(url: &str) -> Option<(String, Option<String>)> {
    let mut parsed = url::Url::parse(url).ok()?;
    let mut password = parsed.password().map(|password| {
        percent_encoding::percent_decode_str(password)
            .decode_utf8_lossy()
            .into_owned()
    });
    // A socket URL (`postgres:///db?host=...`) has no host, and the
    // setter refuses one without: only clear a password that's there.
    if password.is_some() {
        parsed.set_password(None).ok()?;
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (key, value) in parsed.query_pairs() {
        if key == "password" {
            password.get_or_insert_with(|| value.into_owned());
            continue;
        }
        pairs.push((key.into_owned(), value.into_owned()));
    }
    let pairs: Vec<(String, String)> = pairs
        .into_iter()
        .filter_map(|(key, value)| {
            let key = match key.as_str() {
                "ssl-mode" => "sslmode",
                "ssl-root-cert" => "sslrootcert",
                "ssl-cert" => "sslcert",
                "ssl-key" => "sslkey",
                "application-name" => "application_name",
                "statement-cache-capacity" | "extra-float-digits" => return None,
                other => other,
            };
            Some((key.to_owned(), value))
        })
        .collect();
    parsed.set_query(None);
    if !pairs.is_empty() {
        parsed.query_pairs_mut().extend_pairs(pairs);
    }
    Some((parsed.to_string(), password))
}

/// Runs `pg_dump` into `folder`; the reason when it can't.
fn dump_database(setup: &DumpSetup, folder: &Path) -> Result<PathBuf, String> {
    let url = setup
        .database_url
        .as_ref()
        .ok_or_else(|| "no database URL".to_owned())?;
    let (url, password) =
        libpq_url(url.expose()).ok_or_else(|| "the database URL can't be read".to_owned())?;
    let dump = folder.join(format!("{DUMP_NAME}{PARTIAL_SUFFIX}"));
    // Created first so the dump is owner-only from the start.
    private_file(&dump).map_err(|error| format!("{}: {error}", dump.display()))?;
    let mut process = Process::new(&setup.pg_dump_command);
    process
        .arg("--format=custom")
        .arg("--file")
        .arg(&dump)
        .arg("--dbname")
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    if let Some(password) = password {
        process.env("PGPASSWORD", password);
    }
    let output = process.output().map_err(|error| {
        let _ = fs::remove_file(&dump);
        format!("{} can't run: {error}", setup.pg_dump_command)
    })?;
    if !output.status.success() {
        let _ = fs::remove_file(&dump);
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "{} failed ({}): {}",
            setup.pg_dump_command,
            output.status,
            detail.trim()
        ));
    }
    Ok(dump)
}

/// Why database dumps aren't being made, when they are asked for: the
/// program can't run, or the last dump failed. `None` when dumps are off.
pub async fn dump_problem() -> Option<String> {
    let setup = SETUP.get()?.as_ref()?;
    program_problem(&setup.pg_dump_command)
        .await
        .or_else(|| DUMP_FAILURE.lock().ok().and_then(|failure| failure.clone()))
}

/// Whether `command --version` runs, asked at most every five minutes:
/// health is checked often (each `GET /health`, `CheckHealth` for every
/// library), and a program doesn't come and go between (D181).
async fn program_problem(command: &str) -> Option<String> {
    static CHECKED: Mutex<Option<(std::time::Instant, Option<String>)>> = Mutex::new(None);
    if let Ok(checked) = CHECKED.lock()
        && let Some((at, problem)) = checked.as_ref()
        && at.elapsed() < Duration::from_secs(300)
    {
        return problem.clone();
    }
    let problem = run_version(command).await;
    if let Ok(mut checked) = CHECKED.lock() {
        *checked = Some((std::time::Instant::now(), problem.clone()));
    }
    problem
}

async fn run_version(command: &str) -> Option<String> {
    let runs = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::process::Command::new(command)
            .arg("--version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .status(),
    )
    .await;
    match runs {
        Ok(Ok(status)) if status.success() => None,
        Ok(Ok(status)) => Some(format!("{command} --version failed ({status})")),
        Ok(Err(error)) => Some(format!("{command} can't run: {error}")),
        Err(_) => Some(format!("{command} --version did not answer")),
    }
}

/// The `Backup` command: scheduled runs make scheduled backups, the rest
/// manual ones (upstream's `BackupCommand.Type`).
///
/// # Errors
/// The settings can't be read, or [`create`] fails.
pub async fn run_backup(pool: &PgPool, command: &Command) -> HandlerResult {
    let kind = if command.trigger == Trigger::Scheduled {
        BackupKind::Scheduled
    } else {
        BackupKind::Manual
    };
    let stored = stored_settings(pool)
        .await
        .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
    // Unreadable settings still get a backup (in the default folder), but
    // their retention isn't known, so no old backup goes.
    let retention = Retention::of(stored.as_ref());
    let settings = stored.unwrap_or_default();
    let root = root_folder(settings.backup_folder.as_deref());
    let planned = crate::dry_run::Planned {
        library: None,
        kind: crate::dry_run::PlannedKind::Backup,
        subject: if kind == BackupKind::Scheduled {
            "Scheduled backup"
        } else {
            "Manual backup"
        },
        source: "",
        target: &root.to_string_lossy(),
    };
    if crate::dry_run::instead(pool, &planned).await {
        return Ok(Some(crate::dry_run::NOT_DONE.to_owned()));
    }
    let sources = Sources::running();
    let dumping = sources.dump.is_some();
    let created = tokio::task::spawn_blocking(move || {
        create_with(&root, kind, retention, Local::now(), &sources)
    })
    .await
    .map_err(|error| CommandError::new(format!("Backup task failed: {error}")))?
    .map_err(|error| CommandError::new(error.to_string()))?;
    if dumping {
        remember_dump_failure(created.dump_failure.clone());
    }
    let name = created
        .path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    Ok(Some(match created.dump_failure {
        Some(failure) => {
            tracing::warn!(%failure, "backup written without the database dump");
            format!("Backup {name} written without the database dump: {failure}")
        }
        None => format!("Backup {name} written"),
    }))
}

/// The general settings' backup folder, interval and retention;
/// upstream's defaults, logged, when they can't be read. Only for reading:
/// [`run_backup`] removes no backup on a default.
///
/// # Errors
/// The database.
pub async fn settings(pool: &PgPool) -> Result<GeneralSettingsResource, denkeeper_db::sqlx::Error> {
    Ok(stored_settings(pool).await?.unwrap_or_default())
}

/// The general settings as stored; `None`, logged, when they can't be read.
///
/// # Errors
/// The database.
async fn stored_settings(
    pool: &PgPool,
) -> Result<Option<GeneralSettingsResource>, denkeeper_db::sqlx::Error> {
    Ok(read_settings(
        client_settings::general_settings(pool).await?,
    ))
}

/// `stored` read as the general settings; `None`, logged, when it doesn't
/// read or isn't an object (an array could still read as the struct, all
/// defaults).
fn read_settings(stored: serde_json::Value) -> Option<GeneralSettingsResource> {
    if !stored.is_object() {
        tracing::warn!("general settings unreadable: not an object; old backups are kept");
        return None;
    }
    match denkeeper_api::case_insensitive::from_value(stored) {
        Ok(settings) => Some(settings),
        Err(error) => {
            tracing::warn!(
                %error,
                "general settings unreadable; the default backup folder is used and old \
                 backups are kept"
            );
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_match_upstreams_pattern() {
        assert!(
            is_backup_name("sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip"),
            "Sonarr's own backup name is a backup"
        );
        assert!(
            is_backup_name("Sonarr_Backup_2024.01.01_00.00.00.zip"),
            "an older name without a version, in another case, is a backup"
        );
        assert!(
            is_backup_name("nzbdrone_backup_2019.01.01.zip"),
            "NzbDrone's backup name, with a date only, is a backup"
        );
        assert!(
            !is_backup_name("sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip.partial~"),
            "a partial download of a backup is not one"
        );
        assert!(
            !is_backup_name("sonarr_backup_vX_2026.zip"),
            "a version that isn't numbers is not a backup"
        );
        assert!(
            !is_backup_name("notes.zip"),
            "any other zip is not a backup"
        );
    }

    #[test]
    fn ids_are_upstreams_hash() {
        use sha1::{Digest, Sha1};
        let backup = Backup {
            name: "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip".to_owned(),
            kind: BackupKind::Manual,
            size: 0,
            time: Utc::now(),
        };
        let hash = Sha1::digest(b"backup-Manual-sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip");
        let expected = i32::from_le_bytes([hash[0], hash[1], hash[2], hash[3]]) & 0x7fff_ffff;
        assert_eq!(backup.id(), expected);
        assert!(
            backup.id() >= 0,
            "the id is never negative: {}",
            backup.id()
        );
    }

    #[test]
    fn urls_lose_the_password_and_sqlx_only_parameters() {
        let (url, password) = libpq_url(
            "postgres://sonarr:p%40ss@db:5432/sonarr?ssl-mode=require&statement-cache-capacity=5",
        )
        .unwrap();
        assert_eq!(url, "postgres://sonarr@db:5432/sonarr?sslmode=require");
        assert_eq!(password.as_deref(), Some("p@ss"));
        let (url, password) =
            libpq_url("postgres://postgres@localhost:5439/sonarr?host=%2Ftmp%2Fpg").unwrap();
        assert_eq!(
            url,
            "postgres://postgres@localhost:5439/sonarr?host=%2Ftmp%2Fpg"
        );
        assert_eq!(password, None);
        // The form docs/install.md shows: the password as a parameter.
        let (url, password) =
            libpq_url("postgres:///denkeeper?host=/run/postgresql&password=s%26cret").unwrap();
        assert_eq!(url, "postgres:///denkeeper?host=%2Frun%2Fpostgresql");
        assert_eq!(password.as_deref(), Some("s&cret"), "kept out of the URL");
    }

    #[test]
    fn retention_is_a_day_at_least_and_none_unknown() {
        let folder = tempfile::tempdir().unwrap();
        let now = SystemTime::now();
        let backup = |name: &str, hours: u64| {
            let path = folder.path().join(name);
            fs::write(&path, b"x").unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(now - Duration::from_secs(hours * 3600))
                .unwrap();
            path
        };
        let recent = backup("sonarr_backup_v5.0.0.0_2026.12.14_00.00.00.zip", 12);
        let old = backup("sonarr_backup_v5.0.0.0_2026.12.12_00.00.00.zip", 48);
        clean_up(folder.path(), 0, now, DumpBackups::AgeOut);
        assert!(
            recent.exists(),
            "a retention of 0 keeps a day, so a backup 12 hours old stays: {recent:?}"
        );
        assert!(
            !old.exists(),
            "a backup two days old goes with a retention of 0: {old:?}"
        );

        assert_eq!(Retention::of(None), Retention::Unknown);
        let settings = GeneralSettingsResource {
            backup_retention: 14,
            ..GeneralSettingsResource::default()
        };
        assert_eq!(Retention::of(Some(&settings)), Retention::Days(14));
        assert_eq!(
            read_settings(serde_json::json!({"backupRetention": "forever"})),
            None,
            "settings that don't read give no retention, not the default 28 days"
        );
        assert_eq!(read_settings(serde_json::json!([1, 2])), None);
        assert_eq!(
            read_settings(serde_json::json!({"backupRetention": 3}))
                .map(|settings| settings.backup_retention),
            Some(3)
        );
    }

    #[test]
    fn unknown_retention_removes_no_backup() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, b"[server]\n").unwrap();
        let root = folder.path().join("Backups");
        let scheduled = root.join("scheduled");
        fs::create_dir_all(&scheduled).unwrap();
        let old = scheduled.join("sonarr_backup_v5.0.0.0_2020.01.01_00.00.00.zip");
        zip_with(&old, &["denkeeper.toml"]);
        set_age(&old, 400);
        let sources = Sources {
            config: Some(config),
            dump: None,
        };
        create_with(
            &root,
            BackupKind::Scheduled,
            Retention::Unknown,
            Local::now(),
            &sources,
        )
        .unwrap();
        assert!(
            old.exists(),
            "without a known retention no old backup goes: {old:?}"
        );
        create(&root, BackupKind::Scheduled, 7, Local::now(), &sources).unwrap();
        assert!(!old.exists(), "with one it does: {old:?}");
    }

    #[test]
    fn old_scheduled_backups_are_cleaned_up() {
        let folder = tempfile::tempdir().unwrap();
        let old = folder
            .path()
            .join("sonarr_backup_v5.0.0.0_2020.01.01_00.00.00.zip");
        let new = folder
            .path()
            .join("sonarr_backup_v5.0.0.0_2026.12.14_00.00.00.zip");
        let other = folder.path().join("keep.txt");
        for path in [&old, &new, &other] {
            fs::write(path, b"x").unwrap();
        }
        let later = SystemTime::now() + Duration::from_secs(10 * 86_400);
        File::options()
            .write(true)
            .open(&new)
            .unwrap()
            .set_modified(later)
            .unwrap();
        clean_up(folder.path(), 7, later, DumpBackups::AgeOut);
        assert!(
            !old.exists(),
            "a backup older than the 7 days kept is removed: {old:?}"
        );
        assert!(
            new.exists(),
            "a backup within the 7 days kept stays: {new:?}"
        );
        assert!(
            other.exists(),
            "a file that isn't a backup stays: {other:?}"
        );
    }

    fn zip_with(path: &Path, entries: &[&str]) {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        for name in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(b"x").unwrap();
        }
        zip.finish().unwrap();
    }

    fn set_age(path: &Path, days: u64) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(SystemTime::now() - Duration::from_secs(days * 86_400))
            .unwrap();
    }

    fn fake_pg_dump(folder: &Path) -> String {
        let program = folder.join("fake_pg_dump");
        crate::test_program::stand_in_program(
            &program,
            "#!/bin/sh\nwhile [ \"$1\" != --file ]; do shift; done\necho dump > \"$2\"\n",
        );
        program.display().to_string()
    }

    #[test]
    fn retention_keeps_the_newest_backup_with_the_database() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, b"[server]\n").unwrap();
        let root = folder.path().join("Backups");
        let scheduled = root.join("scheduled");
        fs::create_dir_all(&scheduled).unwrap();
        let with_dump = scheduled.join("sonarr_backup_v5.0.0.0_2020.01.01_00.00.00.zip");
        zip_with(&with_dump, &["denkeeper.toml", DUMP_NAME]);
        set_age(&with_dump, 30);
        let config_only = scheduled.join("sonarr_backup_v5.0.0.0_2020.01.02_00.00.00.zip");
        zip_with(&config_only, &["denkeeper.toml"]);
        set_age(&config_only, 20);
        let now = Local::now();

        // A write that fails removes nothing.
        let unwritable = Sources {
            config: Some(folder.path().join("missing.toml")),
            dump: None,
        };
        let failed = create(&root, BackupKind::Scheduled, 7, now, &unwritable);
        assert!(
            matches!(failed, Err(BackupError::Write(..))),
            "the zip can't be written: {failed:?}"
        );
        assert!(
            with_dump.exists(),
            "an old backup stays after a failed write"
        );
        assert!(
            config_only.exists(),
            "an old backup stays after a failed write"
        );

        // A dump that fails: the old backup with the database stays.
        let failing = Sources {
            config: Some(config.clone()),
            dump: Some(DumpSetup {
                pg_dump_command: folder.path().join("missing").display().to_string(),
                database_url: Some(Secret::new("postgres://u@localhost/db".to_owned())),
            }),
        };
        let created = create(
            &root,
            BackupKind::Scheduled,
            7,
            now + chrono::TimeDelta::seconds(1),
            &failing,
        )
        .unwrap();
        assert!(
            created.dump_failure.is_some(),
            "the dump failed: {created:?}"
        );
        assert!(
            with_dump.exists(),
            "the newest backup with the database is kept, however old"
        );
        assert!(
            !config_only.exists(),
            "an old backup without the database still ages out"
        );

        // A dump that works: the new backup holds the database, and the
        // old one ages out.
        let working = Sources {
            config: Some(config),
            dump: Some(DumpSetup {
                pg_dump_command: fake_pg_dump(folder.path()),
                database_url: Some(Secret::new("postgres://u@localhost/db".to_owned())),
            }),
        };
        let created = create(
            &root,
            BackupKind::Scheduled,
            7,
            now + chrono::TimeDelta::seconds(2),
            &working,
        )
        .unwrap();
        assert_eq!(created.dump_failure, None, "the dump worked");
        assert!(holds_dump(&created.path), "the new backup holds the dump");
        assert!(
            !with_dump.exists(),
            "the old backup with the database ages out once a newer one holds it"
        );
        assert_eq!(
            list(&root).len(),
            2,
            "the failed dump's backup and the new one: {:?}",
            list(&root)
        );
    }

    #[test]
    fn only_the_newest_backup_with_a_dump_is_spared_and_only_with_dumps_on() {
        let folder = tempfile::tempdir().unwrap();
        let with_dump = folder
            .path()
            .join("sonarr_backup_v5.0.0.0_2020.01.01_00.00.00.zip");
        zip_with(&with_dump, &[OLD_DUMP_NAME]);
        set_age(&with_dump, 30);
        let spared = folder
            .path()
            .join("sonarr_backup_v5.0.0.0_2020.01.02_00.00.00.zip");
        zip_with(&spared, &[DUMP_NAME]);
        set_age(&spared, 20);
        clean_up(folder.path(), 7, SystemTime::now(), DumpBackups::KeepNewest);
        assert!(
            !with_dump.exists(),
            "only the newest backup with a dump is spared"
        );
        assert!(spared.exists(), "the newest backup with a dump is spared");
        clean_up(folder.path(), 7, SystemTime::now(), DumpBackups::AgeOut);
        assert!(!spared.exists(), "with dumps off it ages out too");
    }

    #[test]
    fn partial_files_left_by_a_crash_are_removed() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, b"[server]\n").unwrap();
        let root = folder.path().join("Backups");
        let mut stale = Vec::new();
        let mut kept = Vec::new();
        for kind in ["scheduled", "manual"] {
            let kind_folder = root.join(kind);
            fs::create_dir_all(&kind_folder).unwrap();
            for name in [
                "sonarr_backup_v5.0.0.0_2020.01.01_00.00.00.zip.partial~",
                "denkeeper.dump.partial~",
            ] {
                let path = kind_folder.join(name);
                fs::write(&path, b"x").unwrap();
                set_age(&path, 2);
                stale.push(path);
            }
            // Recent: a backup given up on may still be writing it.
            let recent =
                kind_folder.join("sonarr_backup_v5.0.0.0_2020.01.02_00.00.00.zip.partial~");
            fs::write(&recent, b"x").unwrap();
            kept.push(recent);
            // Not a backup's: never touched.
            let other = kind_folder.join("notes.txt.partial~");
            fs::write(&other, b"x").unwrap();
            set_age(&other, 2);
            kept.push(other);
        }
        let sources = Sources {
            config: Some(config),
            dump: None,
        };
        create(&root, BackupKind::Manual, 7, Local::now(), &sources).unwrap();
        for path in &stale {
            assert!(!path.exists(), "a stale partial file is removed: {path:?}");
        }
        for path in &kept {
            assert!(path.exists(), "kept: {path:?}");
        }
    }

    fn unzip_names(path: &Path) -> Vec<String> {
        let archive = zip::ZipArchive::new(File::open(path).unwrap()).unwrap();
        let mut names: Vec<String> = archive
            .file_names()
            .map(|name| name.unwrap().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_backup_holds_the_config_and_a_dump_when_asked() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, b"[server]\n").unwrap();
        // A stand-in for pg_dump: writes its --file argument, and fails
        // when PGPASSWORD isn't what the URL held.
        let program = folder.path().join("fake_pg_dump");
        crate::test_program::stand_in_program(
            &program,
            "#!/bin/sh\n[ \"$PGPASSWORD\" = \"secret\" ] || exit 3\nwhile [ \"$1\" != --file ]; do shift; done\necho dump > \"$2\"\n",
        );
        let root = folder.path().join("Backups");
        let now = Local::now();
        let sources = Sources {
            config: Some(config),
            dump: Some(DumpSetup {
                pg_dump_command: program.display().to_string(),
                database_url: Some(Secret::new("postgres://u:secret@localhost/db".to_owned())),
            }),
        };
        let created = create(&root, BackupKind::Manual, 7, now, &sources).unwrap();
        assert_eq!(created.dump_failure, None);
        assert!(
            created.path.starts_with(root.join("manual")),
            "a manual backup goes to the manual folder: {:?}",
            created.path
        );
        assert_eq!(unzip_names(&created.path), [DUMP_NAME, "denkeeper.toml"]);
        let mode = fs::metadata(&created.path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
        let listed = list(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].kind, BackupKind::Manual);
        // Nothing but the backup is left in the folder.
        assert_eq!(fs::read_dir(root.join("manual")).unwrap().count(), 1);

        // A dump that fails leaves the config backup and says why.
        let failing = Sources {
            dump: Some(DumpSetup {
                pg_dump_command: folder.path().join("missing").display().to_string(),
                database_url: Some(Secret::new("postgres://u@localhost/db".to_owned())),
            }),
            ..sources
        };
        let created = create(
            &root,
            BackupKind::Scheduled,
            7,
            now + chrono::TimeDelta::seconds(1),
            &failing,
        )
        .unwrap();
        assert!(
            created.dump_failure.unwrap().contains("can't run"),
            "the failure says the dump program can't run"
        );
        assert_eq!(unzip_names(&created.path), ["denkeeper.toml"]);
        assert_eq!(fs::read_dir(root.join("scheduled")).unwrap().count(), 1);

        let nothing = create(&root, BackupKind::Manual, 7, now, &Sources::default());
        assert!(
            matches!(nothing, Err(BackupError::Nothing)),
            "a backup with nothing to hold is refused"
        );
    }
}
