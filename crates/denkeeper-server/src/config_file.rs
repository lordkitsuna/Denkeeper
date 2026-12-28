//! The config file the server started with, for `/api/v5/settings/general`
//! (D56): what is running, what the file holds, and rewriting the TOML for
//! a change (applied after a restart, as upstream's host settings).
//! `toml_edit` keeps the file's comments and layout.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};

use toml_edit::{Array, DocumentMut, Item, value};

use crate::config::{Config, ConfigError};

/// The general settings of a config: the one the server runs with, or the
/// one the file holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningGeneral {
    pub tcp_bind: Option<SocketAddr>,
    pub url_base: String,
    pub trusted_networks: Vec<String>,
    /// `server.allowed_hosts`, as `Config` normalized them.
    pub allowed_hosts: Vec<String>,
    pub log_level: String,
}

impl RunningGeneral {
    fn from_config(config: &Config) -> Self {
        Self {
            tcp_bind: config.server.tcp_bind,
            url_base: config.server.url_base.clone(),
            trusted_networks: config
                .server
                .trusted_networks
                .iter()
                .map(ToString::to_string)
                .collect(),
            allowed_hosts: config.server.allowed_hosts.clone(),
            log_level: config.log.level.clone(),
        }
    }
}

struct State {
    path: Option<PathBuf>,
    running: RunningGeneral,
}

static STATE: OnceLock<State> = OnceLock::new();

/// Recorded once by `main` after loading `config` from `path`.
pub fn record(path: Option<&Path>, config: &Config) {
    let state = State {
        path: path.map(Path::to_path_buf),
        running: RunningGeneral::from_config(config),
    };
    if STATE.set(state).is_err() {
        tracing::warn!("config file recorded twice; the first is kept");
    }
}

/// What the next start will run with: the file as it is now, read as
/// `Config::load` reads it (the environment over it). So a change saved
/// before a restart shows, and a change back to what runs is still a
/// change to the file. What runs when there is no file or it can't be
/// read (logged); `None` when `main` didn't record it (tests). Blocking.
#[must_use]
pub fn saved() -> Option<RunningGeneral> {
    let state = STATE.get()?;
    let Some(path) = &state.path else {
        return Some(state.running.clone());
    };
    Some(
        saved_in(path, |name| std::env::var(name).ok()).unwrap_or_else(|error| {
            match error {
                // Its message quotes the line, which may hold a password.
                ConfigError::Parse(_) => {
                    tracing::warn!("the config file isn't valid TOML; what runs is shown");
                }
                error => {
                    tracing::warn!(%error, "the config file can't be read; what runs is shown");
                }
            }
            state.running.clone()
        }),
    )
}

/// [`saved`] for the file at `path`, `env` standing for the environment.
///
/// # Errors
/// The file can't be read or isn't a valid config.
pub(crate) fn saved_in(
    path: &Path,
    env: impl Fn(&str) -> Option<String>,
) -> Result<RunningGeneral, ConfigError> {
    let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
        path: path.to_path_buf(),
        source,
    })?;
    let config = Config::from_sources(Some(&text), env)?;
    Ok(RunningGeneral::from_config(&config))
}

/// The file the server was started with.
#[must_use]
pub fn path() -> Option<PathBuf> {
    STATE.get().and_then(|state| state.path.clone())
}

/// A change to the config file's general settings; `None` keeps a value.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GeneralChange {
    /// `Some(None)` removes `tcp_bind` (Unix socket only).
    pub tcp_bind: Option<Option<SocketAddr>>,
    pub url_base: Option<String>,
    pub trusted_networks: Option<Vec<String>>,
    pub allowed_hosts: Option<Vec<String>>,
    pub log_level: Option<String>,
}

impl GeneralChange {
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self == &Self::default()
    }
}

/// Applies `change` to the TOML text, keeping everything else.
///
/// # Errors
/// The text isn't TOML.
pub fn apply(text: &str, change: &GeneralChange) -> Result<String, toml_edit::TomlError> {
    let mut document: DocumentMut = text.parse()?;
    let table = |document: &mut DocumentMut, name: &str| {
        if !document.contains_table(name) {
            document[name] = toml_edit::table();
        }
    };
    if let Some(bind) = change.tcp_bind {
        table(&mut document, "server");
        match bind {
            Some(bind) => document["server"]["tcp_bind"] = value(bind.to_string()),
            None => {
                if let Some(server) = document["server"].as_table_mut() {
                    server.remove("tcp_bind");
                }
            }
        }
    }
    if let Some(url_base) = &change.url_base {
        table(&mut document, "server");
        document["server"]["url_base"] = value(url_base.as_str());
    }
    if let Some(networks) = &change.trusted_networks {
        table(&mut document, "server");
        let array: Array = networks.iter().map(String::as_str).collect();
        document["server"]["trusted_networks"] = Item::Value(array.into());
    }
    if let Some(hosts) = &change.allowed_hosts {
        table(&mut document, "server");
        let array: Array = hosts.iter().map(String::as_str).collect();
        document["server"]["allowed_hosts"] = Item::Value(array.into());
    }
    if let Some(level) = &change.log_level {
        table(&mut document, "log");
        document["log"]["level"] = value(level.as_str());
    }
    Ok(document.to_string())
}

/// Why a change couldn't be saved.
#[derive(Debug, thiserror::Error)]
pub enum SaveError {
    #[error("Denkeeper was started without a config file (--config); set these in one")]
    NoFile,
    #[error("the config file {0} can't be read or written: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("the config file {0} isn't valid TOML: {1}")]
    Toml(PathBuf, toml_edit::TomlError),
}

/// Rewrites the config file with `change` (through a temporary file, so a
/// failure leaves it whole). Blocking.
///
/// # Errors
/// [`SaveError`].
pub fn save(change: &GeneralChange) -> Result<(), SaveError> {
    save_to(&path().ok_or(SaveError::NoFile)?, change)
}

/// One save at a time: each reads the file, changes it and puts the new
/// one in its place, so two at once (the UI and a client) could lose one.
static SAVING: Mutex<()> = Mutex::new(());

/// Runs `write` while no [`save`] runs: a backup's restore puts a whole
/// config file in place, and a save reading the file before it and
/// renaming after would put the old one back. `None` when an earlier save
/// panicked holding the lock (it isn't reached into; STYLE.md).
pub(crate) fn exclusive<T>(write: impl FnOnce() -> T) -> Option<T> {
    let _saving = SAVING.lock().ok()?;
    Some(write())
}

/// Numbers this process's temporary files.
static TEMPORARY: AtomicU64 = AtomicU64::new(0);

/// [`save`] to the file at `path`. A `path` that is a symbolic link
/// (a config kept elsewhere and linked in) stays one: the file it leads
/// to is rewritten, its new copy written beside it.
///
/// # Errors
/// [`SaveError`].
pub(crate) fn save_to(path: &Path, change: &GeneralChange) -> Result<(), SaveError> {
    // A save that panicked left the file whole (the new one is renamed
    // over it only once written), but a poisoned lock isn't reached into
    // (STYLE.md): saving waits for a restart.
    let Ok(_saving) = SAVING.lock() else {
        return Err(SaveError::Io(
            path.to_path_buf(),
            std::io::Error::other("an earlier save failed midway; restart Denkeeper"),
        ));
    };
    // Renamed over, a link would become a file of its own, and the file
    // it led to would keep the old settings.
    let path =
        std::fs::canonicalize(path).map_err(|error| SaveError::Io(path.to_path_buf(), error))?;
    let text =
        std::fs::read_to_string(&path).map_err(|error| SaveError::Io(path.clone(), error))?;
    let updated = apply(&text, change).map_err(|error| SaveError::Toml(path.clone(), error))?;
    // Its own name, so no other writer (another process, a backup's
    // restore) shares it.
    let temporary = path.with_extension(format!(
        "toml.{}-{}.partial~",
        std::process::id(),
        TEMPORARY.fetch_add(1, Ordering::Relaxed)
    ));
    // The file may hold the database password and API keys: the new one
    // keeps the old one's permissions, made private before anything is
    // written to it.
    let permissions = std::fs::metadata(&path)
        .map_err(|error| SaveError::Io(path.clone(), error))?
        .permissions();
    let written = (|| {
        use std::io::Write;
        // A leftover from a failed save would keep its own permissions.
        let _ = std::fs::remove_file(&temporary);
        let mut file = crate::backup::private_file(&temporary)?;
        file.write_all(updated.as_bytes())?;
        file.sync_all()?;
        std::fs::set_permissions(&temporary, permissions)
    })();
    let replaced = written.and_then(|()| std::fs::rename(&temporary, &path));
    if let Err(error) = replaced {
        let _ = std::fs::remove_file(&temporary);
        return Err(SaveError::Io(path, error));
    }
    // The rename lasts through a power cut only once the folder is on disk.
    let folder = match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    };
    std::fs::File::open(folder)
        .and_then(|folder| folder.sync_all())
        .map_err(|error| SaveError::Io(path.clone(), error))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn changes_keep_comments_and_other_keys() {
        let text = "# my config\n[server]\n# where to listen\ntcp_bind = \"127.0.0.1:8989\"\nsocket_path = \"/run/s.sock\"\n\n[database]\nurl = \"postgres://x\"\n";
        let change = GeneralChange {
            tcp_bind: Some(Some("0.0.0.0:9000".parse().expect("an address"))),
            url_base: Some("/tv".to_owned()),
            trusted_networks: Some(vec!["10.0.0.0/8".to_owned()]),
            allowed_hosts: Some(vec!["denkeeper.lan".to_owned()]),
            log_level: Some("debug".to_owned()),
        };
        let updated = apply(text, &change).expect("valid TOML");
        assert!(
            updated.contains("# my config") && updated.contains("# where to listen"),
            "{updated}"
        );
        assert!(updated.contains("tcp_bind = \"0.0.0.0:9000\""), "{updated}");
        assert!(
            updated.contains("socket_path = \"/run/s.sock\""),
            "{updated}"
        );
        assert!(updated.contains("url = \"postgres://x\""), "{updated}");
        assert!(updated.contains("url_base = \"/tv\""), "{updated}");
        assert!(
            updated.contains("trusted_networks = [\"10.0.0.0/8\"]"),
            "{updated}"
        );
        assert!(
            updated.contains("allowed_hosts = [\"denkeeper.lan\"]"),
            "{updated}"
        );
        assert!(updated.contains("[log]\nlevel = \"debug\""), "{updated}");
        let config = Config::from_sources(Some(&updated), |_| None).expect("still a valid config");
        assert_eq!(config.server.url_base, "/tv");
        assert_eq!(
            config.server.allowed_hosts,
            ["denkeeper.lan"],
            "read back as the sign-in gate takes them"
        );

        let removed = apply(
            &updated,
            &GeneralChange {
                tcp_bind: Some(None),
                ..GeneralChange::default()
            },
        )
        .expect("valid TOML");
        assert!(!removed.contains("tcp_bind"), "{removed}");
    }

    #[test]
    fn a_saved_file_is_replaced_whole() {
        use std::os::unix::fs::PermissionsExt;

        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("denkeeper.toml");
        std::fs::write(&file, "[log]\nlevel = \"info\"\n").expect("written");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("private");
        let change = GeneralChange {
            log_level: Some("debug".to_owned()),
            ..GeneralChange::default()
        };
        save_to(&file, &change).expect("saved");
        assert_eq!(
            std::fs::metadata(&file)
                .expect("there")
                .permissions()
                .mode()
                & 0o777,
            0o600,
            "still private"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "[log]\nlevel = \"debug\"\n"
        );
        assert_eq!(
            only_files(folder.path()),
            ["denkeeper.toml"],
            "no temporary file left"
        );
        std::fs::write(&file, "not = [toml").expect("written");
        assert!(
            matches!(save_to(&file, &change), Err(SaveError::Toml(..))),
            "a file that isn't TOML is refused, not overwritten"
        );
        assert_eq!(
            std::fs::read_to_string(&file).expect("read"),
            "not = [toml",
            "left whole"
        );
    }

    #[test]
    fn a_linked_file_is_saved_through_its_link() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let kept = folder.path().join("elsewhere");
        std::fs::create_dir(&kept).expect("made");
        let target = kept.join("denkeeper.toml");
        std::fs::write(&target, "[log]\nlevel = \"info\"\n").expect("written");
        let link = folder.path().join("denkeeper.toml");
        std::os::unix::fs::symlink(&target, &link).expect("linked");
        let change = GeneralChange {
            log_level: Some("debug".to_owned()),
            ..GeneralChange::default()
        };
        save_to(&link, &change).expect("saved");
        assert!(
            std::fs::symlink_metadata(&link)
                .expect("there")
                .file_type()
                .is_symlink(),
            "the link stays a link"
        );
        assert_eq!(
            std::fs::read_to_string(&target).expect("read"),
            "[log]\nlevel = \"debug\"\n",
            "the file it leads to has the change"
        );
        assert_eq!(
            only_files(&kept),
            ["denkeeper.toml"],
            "no temporary file left beside the file"
        );
    }

    fn only_files(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(folder)
            .expect("listed")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        names.sort();
        names
    }

    #[test]
    fn saves_at_once_both_land() {
        let folder = tempfile::tempdir().expect("a temporary folder");
        let file = folder.path().join("denkeeper.toml");
        std::fs::write(
            &file,
            "[server]\nurl_base = \"\"\n\n[log]\nlevel = \"info\"\n",
        )
        .expect("written");
        for round in 0..20 {
            let level = if round % 2 == 0 { "debug" } else { "warn" };
            let url_base = format!("/tv{round}");
            let start = std::sync::Barrier::new(2);
            std::thread::scope(|scope| {
                let levels = scope.spawn(|| {
                    start.wait();
                    let change = GeneralChange {
                        log_level: Some(level.to_owned()),
                        ..GeneralChange::default()
                    };
                    save_to(&file, &change)
                });
                let bases = scope.spawn(|| {
                    start.wait();
                    let change = GeneralChange {
                        url_base: Some(url_base.clone()),
                        ..GeneralChange::default()
                    };
                    save_to(&file, &change)
                });
                levels.join().expect("no panic").expect("level saved");
                bases.join().expect("no panic").expect("URL base saved");
            });
            let text = std::fs::read_to_string(&file).expect("read");
            let config = Config::from_sources(Some(&text), |_| None).expect("a whole config");
            assert_eq!(
                (config.log.level.as_str(), config.server.url_base.as_str()),
                (level, url_base.as_str()),
                "round {round}: both saves landed in {text}"
            );
        }
        assert_eq!(
            only_files(folder.path()),
            ["denkeeper.toml"],
            "no temporary file left"
        );
    }
}
