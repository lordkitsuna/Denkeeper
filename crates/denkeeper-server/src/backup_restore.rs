//! Restoring a backup (upstream's `BackupService.Restore`; D61). The config
//! file is put back at once, as upstream does; a database dump is staged
//! and loaded at the next start, before the migrations, by
//! [`apply_staged`]: in one `psql` transaction the public schema is
//! dropped, created again and filled from `pg_restore`'s script, so a
//! failure leaves the database as it was.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command as Process, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use denkeeper_db::Secret;

use crate::backup::{self, DUMP_NAME, OLD_DUMP_NAME};
use crate::config::BackupConfig;
use crate::config_file;

/// The staging folder's name, beside the config file
/// ([`Folders::restore_staging`](crate::folders::Folders::restore_staging)).
pub(crate) const STAGING_FOLDER: &str = "denkeeper-restore";
/// The end of an uploaded backup's name in the staging folder.
const UPLOAD_SUFFIX: &str = ".upload~";
/// The end of what [`stage`] writes before putting it in place.
const PARTIAL_SUFFIX: &str = ".partial~";

/// How long the restore's drops wait for other sessions' locks, unless
/// [`RestoreSetup::lock_timeout`] says otherwise.
pub const DEFAULT_LOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// What psql gets before `pg_restore`'s script (see [`restore_dump`]).
/// `DROP SCHEMA` needs every object's lock, and another session holding
/// one (a second instance, a psql shell) would keep the start waiting
/// forever: after `lock_timeout` (30 seconds by default) the drop fails
/// instead, the transaction is rolled back and the database stays as it
/// was. Only the drops wait on others; the script's own
/// `SET lock_timeout = 0` comes after them, when all it does is fill the
/// new, empty schema. The timeout is written in whole seconds when it is
/// one, in milliseconds otherwise; at least a millisecond, as PostgreSQL's
/// `0` would wait forever.
fn restore_start(lock_timeout: Duration) -> String {
    let millis = lock_timeout.as_millis().max(1);
    let timeout = if millis.is_multiple_of(1000) {
        format!("{}s", millis / 1000)
    } else {
        format!("{millis}ms")
    };
    format!(
        "BEGIN;\nSET LOCAL lock_timeout = '{timeout}';\nDROP SCHEMA public CASCADE;\nDROP SCHEMA IF EXISTS logs CASCADE;\nCREATE SCHEMA public;\n"
    )
}

/// What restoring a dump needs.
#[derive(Debug, Clone)]
pub struct RestoreSetup {
    pub pg_restore_command: String,
    pub psql_command: String,
    pub database_url: Option<Secret>,
    /// How long the restore's drops wait for another session's lock
    /// before giving up.
    pub lock_timeout: Duration,
}

impl Default for RestoreSetup {
    /// The programs on `PATH`, no database, [`DEFAULT_LOCK_TIMEOUT`].
    fn default() -> Self {
        Self {
            pg_restore_command: "pg_restore".to_owned(),
            psql_command: "psql".to_owned(),
            database_url: None,
            lock_timeout: DEFAULT_LOCK_TIMEOUT,
        }
    }
}

static SETUP: OnceLock<RestoreSetup> = OnceLock::new();
/// Why the last staged dump wasn't restored, until the next start.
static FAILURE: Mutex<Option<String>> = Mutex::new(None);

/// Keeps the restore programs; `main` calls it once.
pub fn record(config: &BackupConfig, database_url: Option<Secret>) {
    let _ = SETUP.set(RestoreSetup {
        pg_restore_command: config.pg_restore_command.clone(),
        psql_command: config.psql_command.clone(),
        database_url,
        ..RestoreSetup::default()
    });
}

#[derive(Debug, thiserror::Error)]
pub enum RestoreError {
    #[error("Not a Denkeeper backup: {0}")]
    NotBackup(String),
    /// A backup of only a config file, and the server runs without one.
    /// Upstream's message for a backup with nothing to restore leads it.
    #[error(
        "Unable to restore database file from backup: it holds only a config file, and Denkeeper was started without one"
    )]
    Nothing,
    #[error("The backup holds a database dump, but it can't be restored: {0}")]
    Programs(String),
    #[error("The backup's database dump can't be read: {0}")]
    UnreadableDump(String),
    #[error("Unable to restore {0}: {1}")]
    Io(String, io::Error),
}

/// Numbers this process's uploads.
static UPLOADS: AtomicU64 = AtomicU64::new(0);

/// Where an uploaded backup waits in `staging` until it is restored: a
/// name of its own (the process and a count, as the config file's saves
/// have), so two uploads at once never write one file. The caller removes
/// it.
#[must_use]
pub(crate) fn upload_file(staging: &Path) -> PathBuf {
    staging.join(format!(
        "backup.{}-{}.zip{UPLOAD_SUFFIX}",
        std::process::id(),
        UPLOADS.fetch_add(1, Ordering::Relaxed)
    ))
}

/// One restore at a time (the API's and the UI's, or two clients'): each
/// writes the same partial files and sets aside the dump staged before, so
/// two at once could stage parts of both or lose one's files midway. The
/// last to take it wins. Taken before `config_file::exclusive`'s lock,
/// never while holding it.
static RESTORING: Mutex<()> = Mutex::new(());

/// A restore refused because an earlier one panicked holding [`RESTORING`]
/// (it isn't reached into; STYLE.md).
fn interrupted(staging: &Path) -> RestoreError {
    RestoreError::Io(
        staging.display().to_string(),
        io::Error::other("an earlier restore failed midway; restart Denkeeper"),
    )
}

/// What [`stage`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Staged {
    /// The config file was replaced.
    pub config: bool,
    /// A dump waits for the next start.
    pub database: bool,
}

/// Blocking: puts back `zip`'s config file over `config_target` (when
/// there is one) and stages its dump in `staging`, replacing a dump staged
/// before (also when `zip` has none). All or nothing: both are written
/// beside where they go and put in place together, so on any failure the
/// config file and what was staged before stay as they were. The programs
/// are checked, and the dump read with `pg_restore --list`, first so a
/// dump that can't be restored here shows now, not at the restart. A
/// backup with nothing that can be restored here (only a config file,
/// without one in use) is refused. One restore at a time (`RESTORING`):
/// one that comes while another stages waits, then replaces it.
///
/// # Errors
/// See [`RestoreError`].
pub fn stage(
    zip: &Path,
    staging: &Path,
    config_target: Option<&Path>,
    setup: &RestoreSetup,
) -> Result<Staged, RestoreError> {
    let Ok(_restoring) = RESTORING.lock() else {
        return Err(interrupted(staging));
    };
    stage_alone(zip, staging, config_target, setup)
}

/// [`stage`], [`RESTORING`] held: what a restore cut short left is put
/// in order first ([`recover`]).
fn stage_alone(
    zip: &Path,
    staging: &Path,
    config_target: Option<&Path>,
    setup: &RestoreSetup,
) -> Result<Staged, RestoreError> {
    recover(staging, config_target);
    let not_backup = |detail: String| RestoreError::NotBackup(detail);
    let file =
        File::open(zip).map_err(|error| RestoreError::Io(zip.display().to_string(), error))?;
    let mut archive = zip::ZipArchive::new(file).map_err(|error| not_backup(error.to_string()))?;
    let mut dump_index = None;
    let mut config_index = None;
    for index in 0..archive.len() {
        let entry = archive
            .by_index_raw(index)
            .map_err(|error| not_backup(error.to_string()))?;
        let name = entry
            .name()
            .map_err(|error| not_backup(error.to_string()))?
            .into_owned();
        if name == DUMP_NAME || name == OLD_DUMP_NAME {
            dump_index = Some(index);
        } else if !name.contains('/')
            && Path::new(&name)
                .extension()
                .is_some_and(|extension| extension == "toml")
        {
            config_index = Some(index);
        }
    }
    if dump_index.is_none() && config_index.is_none() {
        return Err(not_backup(
            "it holds neither a config file nor a database dump".to_owned(),
        ));
    }
    if dump_index.is_none() && config_target.is_none() {
        return Err(RestoreError::Nothing);
    }
    if dump_index.is_some() {
        for command in [&setup.pg_restore_command, &setup.psql_command] {
            program_runs(command).map_err(RestoreError::Programs)?;
        }
        restricts_scripts(&setup.pg_restore_command).map_err(RestoreError::Programs)?;
    }
    let mut partials = Partials::default();
    let written = write_partials(
        &mut archive,
        Entries {
            dump: dump_index,
            config: config_index,
        },
        staging,
        config_target,
        setup,
        &mut partials,
    );
    if let Err(error) = written {
        partials.discard();
        return Err(error);
    }
    partials.commit(staging)
}

/// The indexes of a backup's entries that [`stage`] restores.
#[derive(Debug, Clone, Copy)]
struct Entries {
    dump: Option<usize>,
    config: Option<usize>,
}

/// The files [`stage`] wrote before putting them in place.
#[derive(Debug, Default)]
struct Partials {
    /// The dump, to go to the staging folder's [`DUMP_NAME`].
    dump: Option<PathBuf>,
    /// The config file and where it goes.
    config: Option<(PathBuf, PathBuf)>,
}

impl Partials {
    /// Removes what was written; nothing staged before is touched.
    fn discard(&self) {
        if let Some(partial) = &self.dump {
            let _ = fs::remove_file(partial);
        }
        if let Some((partial, _)) = &self.config {
            let _ = fs::remove_file(partial);
        }
    }

    /// Puts the dump and the config file in place together. A dump staged
    /// by an earlier restore is set aside first: it comes back when this
    /// one can't be put in place, and is removed when it is, even by a
    /// restore without a dump, so the next start applies what was
    /// restored last.
    ///
    /// A failure puts the earlier dump back before the partial files go,
    /// so a crash between the two still reads as a restore that didn't
    /// finish ([`recover`]).
    fn commit(self, staging: &Path) -> Result<Staged, RestoreError> {
        let staged_dump = staging.join(DUMP_NAME);
        let earlier = earlier_dump(staging);
        let had_earlier = match fs::rename(&staged_dump, &earlier) {
            Ok(()) => true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => false,
            Err(error) => {
                self.discard();
                return Err(RestoreError::Io(staged_dump.display().to_string(), error));
            }
        };
        let put_back = || {
            if had_earlier && let Err(error) = fs::rename(&earlier, &staged_dump) {
                tracing::warn!(%error, "could not put the dump staged before back");
            }
        };
        if let Some(partial) = &self.dump
            && let Err(error) = fs::rename(partial, &staged_dump)
        {
            put_back();
            self.discard();
            return Err(RestoreError::Io(staged_dump.display().to_string(), error));
        }
        if let Some((partial, target)) = &self.config
            && let Err(error) = fs::rename(partial, target)
        {
            if self.dump.is_some() {
                let _ = fs::remove_file(&staged_dump);
            }
            put_back();
            self.discard();
            return Err(RestoreError::Io(target.display().to_string(), error));
        }
        if had_earlier && let Err(error) = fs::remove_file(&earlier) {
            tracing::warn!(%error, "could not remove the dump staged before");
        }
        Ok(Staged {
            config: self.config.is_some(),
            database: self.dump.is_some(),
        })
    }
}

/// Where [`Partials::commit`] sets aside the dump staged before.
fn earlier_dump(staging: &Path) -> PathBuf {
    staging.join(format!("{DUMP_NAME}.earlier~"))
}

/// Where [`stage`] writes the config file before putting it in place.
fn config_partial(target: &Path) -> PathBuf {
    target.with_extension(format!("toml{PARTIAL_SUFFIX}"))
}

/// Blocking: puts `staging` in order after a restore cut short (a crash
/// or a power cut while [`stage`] ran). A dump that [`Partials::commit`]
/// set aside comes back when that restore hadn't finished, and goes when
/// it had (the last restore wins). It had finished once nothing it wrote
/// is left beside where it goes: the commit puts the dump, then the config
/// file, in place before it removes the set-aside dump, and a failure puts
/// that dump back before removing the partial files. Then the partial
/// files go. Only while no restore stages: under [`RESTORING`], or at
/// start.
fn recover(staging: &Path, config_target: Option<&Path>) {
    let earlier = earlier_dump(staging);
    let partial_config = config_target.map(config_partial);
    if earlier.is_file() {
        let unfinished = staging
            .join(format!("{DUMP_NAME}{PARTIAL_SUFFIX}"))
            .exists()
            || partial_config.as_deref().is_some_and(Path::exists);
        let recovered = if unfinished {
            fs::rename(&earlier, staging.join(DUMP_NAME))
        } else {
            fs::remove_file(&earlier)
        };
        match recovered {
            Ok(()) if unfinished => {
                tracing::warn!(
                    "a restore was cut short; the dump staged before it is staged again"
                );
            }
            Ok(()) => tracing::info!("a restore was cut short after it was in place; it stays"),
            Err(error) => tracing::warn!(%error, "could not recover a restore cut short"),
        }
    }
    remove_ending(staging, PARTIAL_SUFFIX);
    if let Some(partial) = partial_config
        && let Err(error) = fs::remove_file(&partial)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, "could not remove a partial config file");
    }
}

/// Blocking: removes the files in `folder` whose names end in `suffix`.
fn remove_ending(folder: &Path, suffix: &str) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name().to_string_lossy().ends_with(suffix)
            && let Err(error) = fs::remove_file(entry.path())
        {
            tracing::warn!(%error, file = %entry.path().display(), "could not remove a leftover file");
        }
    }
}

/// Blocking: [`recover`] at start, when nothing stages or uploads yet, so
/// uploads cut short go too.
fn tidy_at_start(staging: &Path, config_target: Option<&Path>) {
    recover(staging, config_target);
    remove_ending(staging, UPLOAD_SUFFIX);
}

/// Writes the backup's dump and config file beside where they go, each
/// recorded in `partials` as soon as it is created so a failure can
/// remove it. The dump is read with `pg_restore --list` before it counts.
fn write_partials(
    archive: &mut zip::ZipArchive<File>,
    entries: Entries,
    staging: &Path,
    config_target: Option<&Path>,
    setup: &RestoreSetup,
    partials: &mut Partials,
) -> Result<(), RestoreError> {
    let not_backup = |error: zip::result::ZipError| RestoreError::NotBackup(error.to_string());
    let io_error = |path: &Path| {
        let path = path.display().to_string();
        move |error: io::Error| RestoreError::Io(path, error)
    };
    if let Some(index) = entries.dump {
        fs::create_dir_all(staging).map_err(io_error(staging))?;
        let partial = staging.join(format!("{DUMP_NAME}{PARTIAL_SUFFIX}"));
        let mut entry = archive.by_index(index).map_err(not_backup)?;
        let mut out = backup::private_file(&partial).map_err(io_error(&partial))?;
        partials.dump = Some(partial.clone());
        io::copy(&mut entry, &mut out)
            .and_then(|_| out.sync_all())
            .map_err(io_error(&partial))?;
        drop(out);
        readable_dump(&setup.pg_restore_command, &partial).map_err(RestoreError::UnreadableDump)?;
    }
    if let (Some(index), Some(target)) = (entries.config, config_target) {
        let mut text = Vec::new();
        archive
            .by_index(index)
            .map_err(not_backup)?
            .read_to_end(&mut text)
            .map_err(io_error(target))?;
        let partial = config_partial(target);
        let mut out = backup::private_file(&partial).map_err(io_error(&partial))?;
        partials.config = Some((partial.clone(), target.to_path_buf()));
        out.write_all(&text)
            .and_then(|()| out.sync_all())
            .map_err(io_error(&partial))?;
    }
    Ok(())
}

/// The running server's [`stage`], into its staging folder `staging`
/// ([`Folders::restore_staging`](crate::folders::Folders::restore_staging)):
/// `RESTORING`, then the config file's save lock, are held while it runs.
///
/// # Errors
/// See [`RestoreError`].
pub fn stage_running(zip: &Path, staging: &Path) -> Result<Staged, RestoreError> {
    let setup = SETUP.get().cloned().unwrap_or_default();
    let config = config_file::path().filter(|path| path.is_file());
    let Ok(_restoring) = RESTORING.lock() else {
        return Err(interrupted(staging));
    };
    let save_failed = || {
        Err(RestoreError::Io(
            config
                .as_deref()
                .map_or_else(String::new, |path| path.display().to_string()),
            io::Error::other("an earlier settings save failed midway; restart Denkeeper"),
        ))
    };
    let staged = config_file::exclusive(|| stage_alone(zip, staging, config.as_deref(), &setup))
        .unwrap_or_else(save_failed)?;
    tracing::info!(
        config = staged.config,
        database = staged.database,
        "backup restored; it takes effect at the next start"
    );
    Ok(staged)
}

fn program_runs(command: &str) -> Result<(), String> {
    match Process::new(command)
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{command} --version failed ({status})")),
        Err(error) => Err(format!("{command} can't run: {error}")),
    }
}

/// Checks that `pg_restore --list` reads `dump` and lists something. It
/// reads only the archive's header and table of contents, so a dump cut
/// short in its data still passes; [`restore_dump`] then fails without a
/// change.
fn readable_dump(command: &str, dump: &Path) -> Result<(), String> {
    let output = Process::new(command)
        .arg("--list")
        .arg(dump)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{command} can't run: {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "{command} --list failed ({}): {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    if output.stdout.iter().all(u8::is_ascii_whitespace) {
        return Err(format!("{command} --list found nothing in it"));
    }
    Ok(())
}

/// Checks that `pg_restore` has the CVE-2025-8714 fix: its scripts
/// start with `\restrict`, so psql refuses meta-commands (such as `\!`,
/// which runs a shell) that a crafted dump could slip into them. Fixed
/// in 13.22, 14.19, 15.14, 16.10, 17.6 and 18.
fn restricts_scripts(command: &str) -> Result<(), String> {
    let output = Process::new(command)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|error| format!("{command} can't run: {error}"))?;
    let text = String::from_utf8_lossy(&output.stdout);
    let (major, minor) = postgres_version(&text)
        .ok_or_else(|| format!("{command}'s version can't be read: {}", text.trim()))?;
    let fixed_minor = match major {
        18.. => 0,
        17 => 6,
        16 => 10,
        15 => 14,
        14 => 19,
        13 => 22,
        _ => u32::MAX,
    };
    if minor < fixed_minor {
        return Err(format!(
            "{command} is {major}.{minor}: restoring needs one with the CVE-2025-8714 fix \
             (13.22, 14.19, 15.14, 16.10, 17.6 or 18 and later)"
        ));
    }
    Ok(())
}

/// `(major, minor)` from `pg_restore (PostgreSQL) 17.6 (Debian 17.6-1)`;
/// a development version (`19devel`, `19beta1`) is its major's `.0`.
fn postgres_version(text: &str) -> Option<(u32, u32)> {
    let word = text
        .split_whitespace()
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()))?;
    let number = |part: &str| {
        let digits: String = part.chars().take_while(char::is_ascii_digit).collect();
        digits.parse::<u32>().ok()
    };
    let mut parts = word.split('.');
    let major = number(parts.next()?)?;
    let minor = parts.next().and_then(number).unwrap_or(0);
    Some((major, minor))
}

/// Startup: restores a dump staged in `staging` (the server's
/// [`Folders::restore_staging`](crate::folders::Folders::restore_staging)),
/// if there is one, before the migrations. A failure never stops the start: the database is left as
/// it was, the dump is renamed `.failed` so it isn't tried again, and the
/// health check says why until the next start.
///
/// First the staging folder is put in order (`tidy_at_start`): a
/// restore cut short is undone or finished, and partial files and uploads
/// left behind go.
///
/// Not in dry run mode (D178): a dump staged before it was turned on
/// waits until it's off, and the health check says so (D181); the staging
/// folder isn't touched. The choice is read as the schema stands, before
/// the migrations; a schema without it has dry run off.
pub async fn apply_staged(pool: denkeeper_db::sqlx::PgPool, staging: PathBuf) {
    let Some(setup) = SETUP.get().cloned() else {
        return;
    };
    if restore_waits(&pool).await {
        let staged = staging.join(DUMP_NAME);
        if tokio::task::spawn_blocking(move || staged.is_file())
            .await
            .unwrap_or(false)
        {
            tracing::warn!("a database restore is staged; it waits until dry run mode is off");
            if let Ok(mut slot) = FAILURE.lock() {
                *slot = Some(
                    "dry run mode is on: the restore waits, staged, until it's turned off"
                        .to_owned(),
                );
            }
        }
        return;
    }
    let config = config_file::path();
    let applied = tokio::task::spawn_blocking(move || {
        tidy_at_start(&staging, config.as_deref());
        apply_from(&staging, &setup)
    })
    .await;
    let failure = match applied {
        Ok(Ok(false)) => return,
        Ok(Ok(true)) => None,
        Ok(Err(failure)) => Some(failure),
        Err(error) => Some(format!("restore task failed: {error}")),
    };
    if let Some(failure) = &failure {
        tracing::error!(%failure, "restoring the database backup failed; the database is unchanged");
    }
    if let Ok(mut slot) = FAILURE.lock() {
        *slot = failure;
    }
}

/// Whether a staged restore waits: dry run mode is on, by the schema as
/// it stands (before the migrations; one without the choice has it off).
/// Any other failure to read it is logged and the restore waits: dry run
/// mode may be on.
pub async fn restore_waits(pool: &denkeeper_db::sqlx::PgPool) -> bool {
    let read = denkeeper_db::sqlx::query_scalar::<_, bool>(
        "SELECT dry_run FROM host_settings WHERE id = 1",
    )
    .fetch_optional(pool)
    .await;
    match read {
        Ok(dry_run) => dry_run.unwrap_or(false),
        Err(error) => {
            let code = error.as_database_error().and_then(|db| db.code());
            if predates_dry_run(code.as_deref()) {
                return false;
            }
            tracing::warn!(%error, "dry run mode unreadable; a staged restore waits");
            true
        }
    }
}

/// Whether a failed read's SQLSTATE says the schema predates dry run
/// mode: no `dry_run` column (42703) or no `host_settings` table (42P01).
fn predates_dry_run(code: Option<&str>) -> bool {
    matches!(code, Some("42703" | "42P01"))
}

/// Blocking: whether a dump in `staging` was restored; the reason when it
/// couldn't be.
///
/// # Errors
/// Why the dump wasn't restored; the database is unchanged.
pub fn apply_from(staging: &Path, setup: &RestoreSetup) -> Result<bool, String> {
    let dump = staging.join(DUMP_NAME);
    if !dump.is_file() {
        return Ok(false);
    }
    tracing::info!(dump = %dump.display(), "restoring the database from a backup");
    let restored = restore_dump(&dump, setup);
    match &restored {
        Ok(()) => {
            if let Err(error) = fs::remove_file(&dump) {
                tracing::warn!(%error, "could not remove the restored dump");
            }
            tracing::info!("database restored from the backup");
        }
        Err(_) => {
            let failed = staging.join(format!("{DUMP_NAME}.failed"));
            if let Err(error) = fs::rename(&dump, &failed) {
                tracing::warn!(%error, "could not set the failed dump aside");
            }
        }
    }
    restored.map(|()| true)
}

/// Drops and refills the public schema and the database log's (D124) in
/// one transaction: psql gets `BEGIN`, the drops, `pg_restore`'s script,
/// and `COMMIT` only once `pg_restore` has exited successfully. When it
/// fails, psql's input ends without `COMMIT`: psql stops there, and the
/// server rolls back the transaction it leaves open, so a dump that can't
/// be read in full changes nothing. (`psql --single-transaction` would
/// commit whatever came before the end of its input.) `pg_restore`'s
/// script has no transaction commands of its own: it writes them only
/// with `--single-transaction` or around large objects, which the schema
/// has none of. A dump from before the log has no `logs` schema; its
/// migration then makes it again. The drops wait at most
/// [`RestoreSetup::lock_timeout`] for other sessions' locks.
fn restore_dump(dump: &Path, setup: &RestoreSetup) -> Result<(), String> {
    let url = setup
        .database_url
        .as_ref()
        .ok_or_else(|| "no database URL".to_owned())?;
    let (url, password) = backup::libpq_url(url.expose())
        .ok_or_else(|| "the database URL can't be read".to_owned())?;
    restricts_scripts(&setup.pg_restore_command)?;
    let mut script = Process::new(&setup.pg_restore_command)
        .args(["--no-owner", "--no-privileges", "--file=-"])
        .arg(dump)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("{} can't run: {error}", setup.pg_restore_command))?;
    let mut psql = Process::new(&setup.psql_command);
    psql.args([
        "--no-psqlrc",
        "--quiet",
        "--set=ON_ERROR_STOP=1",
        "--file=-",
        "--dbname",
    ])
    .arg(url)
    .stdin(Stdio::piped())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());
    if let Some(password) = password {
        psql.env("PGPASSWORD", password);
    }
    let mut psql = match psql.spawn() {
        Ok(psql) => psql,
        Err(error) => {
            let _ = script.kill();
            let _ = script.wait();
            return Err(format!("{} can't run: {error}", setup.psql_command));
        }
    };
    // Both stderr pipes are drained while the script streams across.
    let script_errors = drain(script.stderr.take());
    let psql_errors = drain(psql.stderr.take());
    let mut input = psql.stdin.take();
    let piped = (|| -> io::Result<()> {
        let input = input
            .as_mut()
            .ok_or_else(|| io::Error::other("no psql input"))?;
        input.write_all(restore_start(setup.lock_timeout).as_bytes())?;
        if let Some(mut output) = script.stdout.take() {
            io::copy(&mut output, input)?;
        }
        Ok(())
    })();
    // Closed first, so pg_restore can't block on a pipe nobody reads.
    drop(script.stdout.take());
    let script_status = script.wait();
    let complete = piped.is_ok() && matches!(&script_status, Ok(status) if status.success());
    let mut committed = Ok(());
    if complete && let Some(input) = input.as_mut() {
        committed = input.write_all(b"COMMIT;\n");
    }
    // The end of psql's input: without `COMMIT` before it, the
    // transaction is rolled back.
    drop(input);
    let psql_status = psql.wait().map_err(|error| error.to_string())?;
    let script_status =
        script_status.map_err(|error| format!("{} failed: {error}", setup.pg_restore_command))?;
    let script_errors = script_errors.join().unwrap_or_default();
    let psql_errors = psql_errors.join().unwrap_or_default();
    let script_failure = (!script_status.success()).then(|| {
        format!(
            "{} failed ({script_status}): {}",
            setup.pg_restore_command,
            script_errors.trim()
        )
    });
    if !psql_status.success() {
        // psql stopping (an SQL error, the lock timeout) is the cause; a
        // pg_restore whose output it no longer read fails as well.
        let mut failure = format!(
            "{} failed ({psql_status}): {}",
            setup.psql_command,
            psql_errors.trim()
        );
        if let Some(script_failure) = script_failure {
            failure = format!("{failure}; {script_failure}");
        }
        return Err(failure);
    }
    if let Some(failure) = script_failure {
        return Err(failure);
    }
    piped
        .and(committed)
        .map_err(|error| format!("feeding the dump to {}: {error}", setup.psql_command))
}

fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut text = String::new();
        if let Some(mut pipe) = pipe {
            let _ = pipe.read_to_string(&mut text);
        }
        text
    })
}

/// Why the dump staged for this start wasn't restored.
#[must_use]
pub fn restore_problem() -> Option<String> {
    FAILURE.lock().ok().and_then(|failure| failure.clone())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A stand-in program. A child process writes it: a file this
    /// process held open for writing could be inherited by another test's
    /// fork and make running it fail as busy (ETXTBSY).
    fn script(folder: &Path, name: &str, body: &str) -> String {
        let path = folder.join(name);
        let mut writer = Process::new("sh")
            .arg("-c")
            .arg("cat > \"$1\"")
            .arg("sh")
            .arg(&path)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(format!("#!/bin/sh\n{body}\n").as_bytes())
            .unwrap();
        assert!(
            writer.wait().unwrap().success(),
            "the stand-in {name} is written"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        path.display().to_string()
    }

    fn backup_zip(folder: &Path, entries: &[(&str, &[u8])]) -> PathBuf {
        let path = folder.join("sonarr_backup_v5.0.0.0_2026.12.14_11.00.00.zip");
        let mut zip = zip::ZipWriter::new(File::create(&path).unwrap());
        for (name, bytes) in entries {
            zip.start_file(*name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        path
    }

    #[test]
    fn staging_puts_the_config_back_and_keeps_the_dump() {
        let folder = tempfile::tempdir().unwrap();
        let ok = script(
            folder.path(),
            "ok",
            "[ \"$1\" = --version ] && echo 'pg_restore (PostgreSQL) 19.0'\n\
             [ \"$1\" = --list ] && echo '; Archive created at 2026-12-14 11:00:00 UTC'\n\
             exit 0",
        );
        let setup = RestoreSetup {
            pg_restore_command: ok.clone(),
            psql_command: ok,
            database_url: None,
            ..RestoreSetup::default()
        };
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, "[server]\nport = 1\n").unwrap();
        let zip = backup_zip(
            folder.path(),
            &[
                ("denkeeper.toml", b"[server]\nport = 2\n"),
                (DUMP_NAME, b"PGDMP"),
            ],
        );
        let staging = folder.path().join(STAGING_FOLDER);
        let staged = stage(&zip, &staging, Some(&config), &setup).unwrap();
        assert_eq!(
            staged,
            Staged {
                config: true,
                database: true
            }
        );
        assert_eq!(fs::read_to_string(&config).unwrap(), "[server]\nport = 2\n");
        assert_eq!(fs::read(staging.join(DUMP_NAME)).unwrap(), b"PGDMP");
        let mode = fs::metadata(staging.join(DUMP_NAME))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn nothing_changes_when_the_dump_cant_be_restored() {
        let folder = tempfile::tempdir().unwrap();
        let setup = RestoreSetup {
            pg_restore_command: folder.path().join("missing").display().to_string(),
            psql_command: "psql".to_owned(),
            database_url: None,
            ..RestoreSetup::default()
        };
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, "old").unwrap();
        let zip = backup_zip(
            folder.path(),
            &[("denkeeper.toml", b"new"), (DUMP_NAME, b"x")],
        );
        let staging = folder.path().join(STAGING_FOLDER);
        let refused = stage(&zip, &staging, Some(&config), &setup).unwrap_err();
        assert!(matches!(refused, RestoreError::Programs(_)), "{refused}");
        assert_eq!(fs::read_to_string(&config).unwrap(), "old");
        assert!(
            !staging.exists(),
            "a refused restore leaves no staging folder"
        );

        let other = backup_zip(folder.path(), &[("notes.txt", b"hi")]);
        assert!(
            matches!(
                stage(&other, &staging, Some(&config), &setup),
                Err(RestoreError::NotBackup(_))
            ),
            "a zip without a dump or config is no backup"
        );
        fs::write(folder.path().join("plain.zip"), b"not a zip").unwrap();
        assert!(
            matches!(
                stage(
                    &folder.path().join("plain.zip"),
                    &staging,
                    Some(&config),
                    &setup
                ),
                Err(RestoreError::NotBackup(_))
            ),
            "a file that isn't a zip is no backup"
        );
    }

    #[test]
    fn a_config_only_backup_without_a_config_file_in_use_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let setup = RestoreSetup {
            pg_restore_command: folder.path().join("missing").display().to_string(),
            psql_command: "psql".to_owned(),
            database_url: None,
            ..RestoreSetup::default()
        };
        let zip = backup_zip(folder.path(), &[("denkeeper.toml", b"new")]);
        let staging = folder.path().join(STAGING_FOLDER);
        let refused = stage(&zip, &staging, None, &setup).unwrap_err();
        assert!(
            matches!(refused, RestoreError::Nothing),
            "nothing can be restored: {refused}"
        );
        assert!(
            refused
                .to_string()
                .starts_with("Unable to restore database file from backup"),
            "upstream's message leads: {refused}"
        );
        assert!(!staging.exists(), "nothing is staged");
    }

    fn listing_setup(folder: &Path) -> RestoreSetup {
        let ok = script(
            folder,
            "ok",
            "[ \"$1\" = --version ] && echo 'pg_restore (PostgreSQL) 19.0'\n\
             [ \"$1\" = --list ] && echo '; Archive created at 2026-12-14 11:00:00 UTC'\n\
             exit 0",
        );
        RestoreSetup {
            pg_restore_command: ok.clone(),
            psql_command: ok,
            database_url: None,
            ..RestoreSetup::default()
        }
    }

    #[test]
    fn a_config_that_cant_be_put_back_stages_no_dump() {
        let folder = tempfile::tempdir().unwrap();
        let setup = listing_setup(folder.path());
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(DUMP_NAME), b"earlier").unwrap();
        // A folder where the config file should be: it can't be replaced.
        let config = folder.path().join("denkeeper.toml");
        fs::create_dir_all(&config).unwrap();
        let zip = backup_zip(
            folder.path(),
            &[("denkeeper.toml", b"new"), (DUMP_NAME, b"PGDMP")],
        );
        let refused = stage(&zip, &staging, Some(&config), &setup).unwrap_err();
        assert!(
            matches!(refused, RestoreError::Io(..)),
            "the config can't be written: {refused}"
        );
        assert_eq!(
            fs::read(staging.join(DUMP_NAME)).unwrap(),
            b"earlier",
            "the dump staged before stays, not this backup's"
        );
        let mut left: Vec<String> = fs::read_dir(&staging)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, [DUMP_NAME], "no partial or set-aside file is left");
        assert!(
            !folder.path().join("denkeeper.toml.partial~").exists(),
            "no partial config is left"
        );
        assert!(config.is_dir(), "the config target is untouched");
    }

    #[test]
    fn the_last_restore_is_what_is_staged() {
        let folder = tempfile::tempdir().unwrap();
        let setup = listing_setup(folder.path());
        let staging = folder.path().join(STAGING_FOLDER);
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, "old").unwrap();
        let with_dump = backup_zip(
            folder.path(),
            &[("denkeeper.toml", b"first"), (DUMP_NAME, b"PGDMP")],
        );
        let staged = stage(&with_dump, &staging, Some(&config), &setup).unwrap();
        assert!(
            staged.database && staged.config,
            "both restored: {staged:?}"
        );
        assert!(staging.join(DUMP_NAME).exists(), "the dump is staged");

        // A later backup of only the config: the earlier dump goes, so the
        // next start doesn't load a database from another backup.
        let config_only = backup_zip(folder.path(), &[("denkeeper.toml", b"second")]);
        let staged = stage(&config_only, &staging, Some(&config), &setup).unwrap();
        assert_eq!(
            staged,
            Staged {
                config: true,
                database: false
            },
            "only the config is restored"
        );
        assert_eq!(
            fs::read_to_string(&config).unwrap(),
            "second",
            "the last config"
        );
        assert!(
            !staging.join(DUMP_NAME).exists(),
            "the earlier staged dump is removed"
        );
        assert!(
            !staging.join(format!("{DUMP_NAME}.earlier~")).exists(),
            "nothing is left set aside"
        );
    }

    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn restores_at_once_stage_one_whole_backup() {
        let folder = tempfile::tempdir().unwrap();
        let setup = listing_setup(folder.path());
        let staging = folder.path().join(STAGING_FOLDER);
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, "old").unwrap();
        let backup = |name: &str| {
            let own = folder.path().join(name);
            fs::create_dir_all(&own).unwrap();
            backup_zip(
                &own,
                &[
                    ("denkeeper.toml", name.as_bytes()),
                    (DUMP_NAME, name.as_bytes()),
                ],
            )
        };
        let first = backup("first");
        let second = backup("second");
        for round in 0..10 {
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let one = scope.spawn(|| {
                    start.wait();
                    stage(&first, &staging, Some(&config), &setup)
                });
                let other = scope.spawn(|| {
                    start.wait();
                    stage(&second, &staging, Some(&config), &setup)
                });
                one.join().expect("no panic").expect("the first staged");
                other.join().expect("no panic").expect("the second staged");
            });
            let restored = fs::read_to_string(&config).unwrap();
            assert!(
                restored == "first" || restored == "second",
                "round {round}: one backup's config: {restored:?}"
            );
            assert_eq!(
                fs::read_to_string(staging.join(DUMP_NAME)).unwrap(),
                restored,
                "round {round}: the dump comes from the same backup as the config"
            );
            assert_eq!(
                names(&staging),
                [DUMP_NAME],
                "round {round}: no partial or set-aside file is left"
            );
            assert!(
                !folder.path().join("denkeeper.toml.partial~").exists(),
                "round {round}: no partial config is left"
            );
        }
    }

    #[test]
    fn uploads_get_names_of_their_own() {
        let staging = Path::new("staging");
        let one = upload_file(staging);
        let other = upload_file(staging);
        assert_ne!(one, other, "two uploads, two files");
        assert!(
            one.starts_with(staging)
                && one.to_string_lossy().ends_with(UPLOAD_SUFFIX)
                && !one.to_string_lossy().ends_with(".partial~"),
            "in the staging folder, never taken for a partial file: {one:?}"
        );
    }

    /// What `Partials::commit` leaves when it's cut short at each step,
    /// and what the next restore or start makes of it.
    #[test]
    fn a_restore_cut_short_is_undone_or_kept() {
        let folder = tempfile::tempdir().unwrap();
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        let config = folder.path().join("denkeeper.toml");
        let staged = staging.join(DUMP_NAME);
        let earlier = earlier_dump(&staging);
        let dump_partial = staging.join(format!("{DUMP_NAME}{PARTIAL_SUFFIX}"));
        let partial_config = config_partial(&config);
        let staged_text = || fs::read_to_string(&staged).unwrap();

        // Before the new dump was in place: the one staged before comes back.
        fs::write(&earlier, "earlier").unwrap();
        fs::write(&dump_partial, "new").unwrap();
        fs::write(&partial_config, "new config").unwrap();
        recover(&staging, Some(&config));
        assert_eq!(staged_text(), "earlier", "the dump staged before is back");
        assert_eq!(names(&staging), [DUMP_NAME], "nothing else is left");
        assert!(!partial_config.exists(), "the partial config is gone");

        // The new dump in place, not the config file: undone as well.
        fs::rename(&staged, &earlier).unwrap();
        fs::write(&staged, "new").unwrap();
        fs::write(&partial_config, "new config").unwrap();
        recover(&staging, Some(&config));
        assert_eq!(staged_text(), "earlier", "a half restore is undone");
        assert_eq!(names(&staging), [DUMP_NAME], "nothing else is left");
        assert!(!partial_config.exists(), "the partial config is gone");

        // Both in place: the restore had finished, and it stays.
        fs::rename(&staged, &earlier).unwrap();
        fs::write(&staged, "new").unwrap();
        recover(&staging, Some(&config));
        assert_eq!(staged_text(), "new", "the last restore is kept");
        assert_eq!(names(&staging), [DUMP_NAME], "the set-aside dump goes");

        // A restore of only a config file, before and after it was in place.
        fs::rename(&staged, &earlier).unwrap();
        fs::write(&partial_config, "new config").unwrap();
        recover(&staging, Some(&config));
        assert_eq!(staged_text(), "new", "before: the staged dump is back");
        fs::rename(&staged, &earlier).unwrap();
        recover(&staging, Some(&config));
        assert!(
            names(&staging).is_empty(),
            "after: no dump of another backup stays staged: {:?}",
            names(&staging)
        );
    }

    #[test]
    fn leftovers_go_before_a_restore_and_at_start() {
        let folder = tempfile::tempdir().unwrap();
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        let upload = upload_file(&staging);
        let upload_name = upload.file_name().unwrap().to_string_lossy().into_owned();
        let failed = format!("{DUMP_NAME}.failed");
        for name in [DUMP_NAME, failed.as_str(), "denkeeper.dump.partial~"] {
            fs::write(staging.join(name), name).unwrap();
        }
        fs::write(&upload, "zip").unwrap();
        // Before a restore an upload may be on its way: it stays.
        recover(&staging, None);
        let mut kept = vec![upload_name, DUMP_NAME.to_owned(), failed.clone()];
        kept.sort();
        assert_eq!(names(&staging), kept, "only the partial dump goes");
        tidy_at_start(&staging, None);
        assert_eq!(
            names(&staging),
            [DUMP_NAME.to_owned(), failed],
            "at start an upload cut short goes too"
        );
        assert_eq!(
            fs::read_to_string(staging.join(DUMP_NAME)).unwrap(),
            DUMP_NAME,
            "the staged dump is untouched"
        );
        // A folder not there yet is fine.
        tidy_at_start(&folder.path().join("missing"), None);
    }

    #[test]
    fn a_restore_recovers_one_cut_short_first() {
        let folder = tempfile::tempdir().unwrap();
        let setup = listing_setup(folder.path());
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        fs::write(earlier_dump(&staging), "earlier").unwrap();
        fs::write(staging.join(format!("{DUMP_NAME}{PARTIAL_SUFFIX}")), "new").unwrap();
        fs::write(folder.path().join("plain.zip"), b"not a zip").unwrap();
        let refused = stage(&folder.path().join("plain.zip"), &staging, None, &setup).unwrap_err();
        assert!(
            matches!(refused, RestoreError::NotBackup(_)),
            "not a backup: {refused}"
        );
        assert_eq!(
            fs::read_to_string(staging.join(DUMP_NAME)).unwrap(),
            "earlier",
            "the dump staged before the cut-short restore is staged again"
        );
        assert_eq!(names(&staging), [DUMP_NAME], "nothing else is left");
    }

    #[test]
    fn the_lock_timeout_is_written_in_seconds_or_milliseconds() {
        for (timeout, written) in [
            (DEFAULT_LOCK_TIMEOUT, "'30s'"),
            (Duration::from_secs(1), "'1s'"),
            (Duration::from_millis(1500), "'1500ms'"),
            (Duration::ZERO, "'1ms'"),
        ] {
            let start = restore_start(timeout);
            assert!(
                start.contains(&format!("SET LOCAL lock_timeout = {written};")),
                "{timeout:?} is written as {written}: {start}"
            );
        }
    }

    #[test]
    fn a_staged_dump_is_piped_into_one_transaction() {
        let folder = tempfile::tempdir().unwrap();
        let received = folder.path().join("received.sql");
        let setup = RestoreSetup {
            pg_restore_command: script(
                folder.path(),
                "pg_restore",
                "[ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 17.6 (Debian 17.6-1)'; exit 0; }\necho 'CREATE TABLE t ();'",
            ),
            psql_command: script(
                folder.path(),
                "psql",
                &format!(
                    "echo \"$@\" > '{0}.args'\n[ \"$PGPASSWORD\" = secret ] || exit 4\ncat > '{0}'",
                    received.display()
                ),
            ),
            database_url: Some(Secret::new("postgres://u:secret@db/sonarr".to_owned())),
            ..RestoreSetup::default()
        };
        let staging = folder.path().join(STAGING_FOLDER);
        assert_eq!(apply_from(&staging, &setup), Ok(false), "nothing staged");
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
        assert_eq!(apply_from(&staging, &setup), Ok(true));
        assert_eq!(
            fs::read_to_string(&received).unwrap(),
            "BEGIN;\nSET LOCAL lock_timeout = '30s';\nDROP SCHEMA public CASCADE;\nDROP SCHEMA IF EXISTS logs CASCADE;\nCREATE SCHEMA public;\nCREATE TABLE t ();\nCOMMIT;\n"
        );
        let args = fs::read_to_string(format!("{}.args", received.display())).unwrap();
        assert!(args.contains("--set=ON_ERROR_STOP=1"), "{args}");
        // psql's own transaction would commit at the end of its input.
        assert!(
            !args.contains("--single-transaction"),
            "the transaction is ours: {args}"
        );
        assert!(
            args.contains("postgres://u@db/sonarr"),
            "no password: {args}"
        );
        assert!(!staging.join(DUMP_NAME).exists(), "removed once restored");

        // A failure sets the dump aside so the next start doesn't retry it.
        fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
        let failing = RestoreSetup {
            psql_command: script(
                folder.path(),
                "bad_psql",
                "cat > /dev/null; echo 'ERROR: boom' >&2; exit 3",
            ),
            ..setup
        };
        let failure = apply_from(&staging, &failing).unwrap_err();
        assert!(failure.contains("ERROR: boom"), "{failure}");
        assert!(
            !staging.join(DUMP_NAME).exists(),
            "a failed dump no longer waits to be restored"
        );
        assert!(
            staging.join(format!("{DUMP_NAME}.failed")).exists(),
            "a failed dump is kept aside, renamed, for a look"
        );
    }

    #[test]
    fn a_failing_pg_restore_never_sends_commit() {
        let folder = tempfile::tempdir().unwrap();
        let received = folder.path().join("received.sql");
        let setup = RestoreSetup {
            pg_restore_command: script(
                folder.path(),
                "pg_restore",
                "[ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
                 echo 'CREATE TABLE t ();'\n\
                 echo 'pg_restore: error: could not read from input file: end of file' >&2\n\
                 exit 1",
            ),
            psql_command: script(
                folder.path(),
                "psql",
                &format!("cat > '{}'", received.display()),
            ),
            database_url: Some(Secret::new("postgres://u@db/sonarr".to_owned())),
            ..RestoreSetup::default()
        };
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
        let failure = apply_from(&staging, &setup).unwrap_err();
        assert!(
            failure.contains("could not read from input file"),
            "pg_restore's failure is named: {failure}"
        );
        assert_eq!(
            fs::read_to_string(&received).unwrap(),
            "BEGIN;\nSET LOCAL lock_timeout = '30s';\nDROP SCHEMA public CASCADE;\nDROP SCHEMA IF EXISTS logs CASCADE;\nCREATE SCHEMA public;\nCREATE TABLE t ();\n",
            "psql's input ends without COMMIT"
        );
        assert!(
            staging.join(format!("{DUMP_NAME}.failed")).exists(),
            "the dump is set aside"
        );
    }

    #[test]
    fn psql_stopping_is_named_before_pg_restore_cut_off() {
        let folder = tempfile::tempdir().unwrap();
        let setup = RestoreSetup {
            pg_restore_command: script(
                folder.path(),
                "pg_restore",
                "[ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
                 echo 'CREATE TABLE t ();'\n\
                 echo 'pg_restore: error: could not write to output file: Broken pipe' >&2\n\
                 exit 1",
            ),
            psql_command: script(
                folder.path(),
                "psql",
                "cat > /dev/null\n\
                 echo 'psql:<stdin>:3: ERROR:  canceling statement due to lock timeout' >&2\n\
                 exit 3",
            ),
            database_url: Some(Secret::new("postgres://u@db/sonarr".to_owned())),
            ..RestoreSetup::default()
        };
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
        let failure = apply_from(&staging, &setup).unwrap_err();
        assert!(
            failure.starts_with(&format!("{} failed", setup.psql_command)),
            "psql's failure comes first: {failure}"
        );
        assert!(
            failure.contains("lock timeout") && failure.contains("Broken pipe"),
            "both failures are named: {failure}"
        );
    }

    #[test]
    fn staging_refuses_a_dump_pg_restore_cant_list() {
        let folder = tempfile::tempdir().unwrap();
        let config = folder.path().join("denkeeper.toml");
        fs::write(&config, "old").unwrap();
        let zip = backup_zip(
            folder.path(),
            &[("denkeeper.toml", b"new"), (DUMP_NAME, b"PGDMP")],
        );
        let staging = folder.path().join(STAGING_FOLDER);
        fs::create_dir_all(&staging).unwrap();
        fs::write(staging.join(DUMP_NAME), b"earlier").unwrap();
        let listing = |name: &str, list: &str| {
            let command = script(
                folder.path(),
                name,
                &format!(
                    "[ \"$1\" = --version ] && {{ echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }}\n{list}"
                ),
            );
            RestoreSetup {
                pg_restore_command: command.clone(),
                psql_command: command,
                database_url: None,
                ..RestoreSetup::default()
            }
        };
        let unreadable = listing(
            "unreadable",
            "echo 'pg_restore: error: input file does not appear to be a valid archive' >&2\nexit 1",
        );
        let empty = listing("empty", "exit 0");
        for (setup, reason) in [
            (&unreadable, "does not appear to be a valid archive"),
            (&empty, "found nothing"),
        ] {
            let refused = stage(&zip, &staging, Some(&config), setup).unwrap_err();
            assert!(
                matches!(&refused, RestoreError::UnreadableDump(detail) if detail.contains(reason)),
                "refused for {reason:?}: {refused}"
            );
            assert_eq!(
                fs::read_to_string(&config).unwrap(),
                "old",
                "the config file is kept"
            );
            assert_eq!(
                fs::read(staging.join(DUMP_NAME)).unwrap(),
                b"earlier",
                "the dump staged before is kept"
            );
            assert!(
                !staging.join(format!("{DUMP_NAME}.partial~")).exists(),
                "no partial dump is left"
            );
        }
    }

    /// Folders beside no config file (`Folders::beside_config(None)`)
    /// stage restores in the working directory: the crate's while tests
    /// run. The folder a test staging there leaves behind is never removed
    /// (and, empty, git doesn't show it), so this fails on the next run,
    /// in the suite that needs no database.
    #[test]
    fn no_test_stages_in_the_crate_directory() {
        let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join(STAGING_FOLDER);
        assert!(
            !folder.exists(),
            "{folder:?} was left by a test that restored or uploaded a backup without \
             folders of its own: give its app `Folders::under` a temporary folder \
             (`TestApp::with_folders`), then remove this one"
        );
    }

    #[test]
    fn versions_are_read_from_pg_restore() {
        assert_eq!(
            postgres_version("pg_restore (PostgreSQL) 19.0\n"),
            Some((19, 0))
        );
        assert_eq!(
            postgres_version("pg_restore (PostgreSQL) 17.6 (Debian 17.6-1.pgdg120+1)"),
            Some((17, 6))
        );
        assert_eq!(
            postgres_version("pg_restore (PostgreSQL) 19devel"),
            Some((19, 0))
        );
        assert_eq!(
            postgres_version("pg_restore (PostgreSQL) 9.6.24"),
            Some((9, 6))
        );
        assert_eq!(postgres_version("pg_restore"), None);
    }

    #[test]
    fn a_pg_restore_without_the_restrict_fix_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let version = |name: &str, text: &str| {
            script(
                folder.path(),
                name,
                &format!("echo 'pg_restore (PostgreSQL) {text}'"),
            )
        };
        assert!(
            restricts_scripts(&version("old17", "17.5")).is_err(),
            "pg_restore 17.5 lacks the restrict fix"
        );
        assert!(
            restricts_scripts(&version("old16", "16.9")).is_err(),
            "pg_restore 16.9 lacks the restrict fix"
        );
        assert!(
            restricts_scripts(&version("old12", "12.22")).is_err(),
            "pg_restore 12.22 lacks the restrict fix"
        );
        assert!(
            restricts_scripts(&version("fixed17", "17.6")).is_ok(),
            "pg_restore 17.6 has the restrict fix"
        );
        assert!(
            restricts_scripts(&version("fixed13", "13.22")).is_ok(),
            "pg_restore 13.22 has the restrict fix"
        );
        assert!(
            restricts_scripts(&version("new", "18.0")).is_ok(),
            "a major version after 17 has the restrict fix"
        );
        assert!(
            restricts_scripts(&script(folder.path(), "mute", "exit 0")).is_err(),
            "a pg_restore that prints no version is refused"
        );
    }

    #[test]
    fn only_a_schema_before_dry_run_reads_as_off() {
        assert!(
            predates_dry_run(Some("42703")),
            "no dry_run column: an older schema"
        );
        assert!(
            predates_dry_run(Some("42P01")),
            "no host_settings table: an older schema"
        );
        for code in [Some("57P01"), Some("08006"), Some("42501"), None] {
            assert!(
                !predates_dry_run(code),
                "{code:?} is a failure, not an older schema"
            );
        }
    }
}
