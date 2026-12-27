//! Runtime configuration: an optional TOML file, then environment overrides.
//!
//! Precedence, lowest first: built-in defaults, the config file, `DENKEEPER_*`
//! environment variables. An environment variable set to an empty string counts
//! as unset, so a deployment can blank a value without knowing the file's contents.
//! Each `DENKEEPER_*` variable also answers to its name from before the
//! rename, `SONARR_RS_*`, when unset (D85).

use std::fmt;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::{Path, PathBuf};

use denkeeper_db::Secret;
use ipnet::IpNet;
use serde::Deserialize;

/// TCP fallback address when no socket is configured: loopback on Sonarr's
/// default port, kept so existing habits and firewall rules carry over.
pub const DEFAULT_TCP_BIND: SocketAddr =
    SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 8989));

/// Owner and group may connect; nginx joins through the group.
pub const DEFAULT_SOCKET_MODE: u32 = 0o660;

pub const DEFAULT_LOG_LEVEL: &str = "info";

pub const DEFAULT_DATABASE_MAX_CONNECTIONS: u32 = 10;

/// Fully resolved configuration. `Default` is what an empty file and
/// environment give.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    pub auth: AuthConfig,
    pub metadata: MetadataConfig,
    pub log: LogConfig,
    pub history: HistoryConfig,
    pub backup: BackupConfig,
}

/// Backups (D60). The config file is always backed up, as upstream does
/// with PostgreSQL; a database dump is added only when asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BackupConfig {
    /// Adds a `pg_dump` of the database to each backup. Off by default;
    /// without the program the backup still runs, without the dump, and
    /// a health warning says why.
    pub database_dump: bool,
    /// The `pg_dump` program; found on `PATH` by default.
    pub pg_dump_command: String,
    /// The programs restoring a backup's dump at the next start (D61).
    pub pg_restore_command: String,
    pub psql_command: String,
}

impl Default for BackupConfig {
    fn default() -> Self {
        Self {
            database_dump: false,
            pg_dump_command: "pg_dump".to_owned(),
            pg_restore_command: "pg_restore".to_owned(),
            psql_command: "psql".to_owned(),
        }
    }
}

/// Activity history (D34).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryConfig {
    /// Days an event stays in the history table before `ArchiveHistory`
    /// packs it into the compressed archive (still shown, read more
    /// slowly). 0 keeps everything in the table.
    pub archive_after_days: u32,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            archive_after_days: 182,
        }
    }
}

/// Metadata providers (D13).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MetadataConfig {
    /// The user's own TMDB key: a v3 API key or a v4 read access token. Without
    /// one, series can't be refreshed.
    pub tmdb_api_key: Option<Secret>,
    /// The user's own fanart.tv key, for artist images (D177). Without
    /// one, artists have no images; album covers need none.
    pub fanart_api_key: Option<Secret>,
    /// The user's own AcoustID application key, for identifying music
    /// files by their fingerprints (D177, 19k). Without one, files are
    /// identified by their tags and names only.
    pub acoustid_api_key: Option<Secret>,
    /// A self-hosted MusicBrainz mirror's web service, such as
    /// `http://mirror:5000/ws/2` (D191; Lidarr #5546): asked instead of
    /// musicbrainz.org, without its one-request-a-second pacing. An
    /// http(s) URL.
    pub musicbrainz_url: Option<String>,
}

/// API and UI authentication.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AuthConfig {
    /// Overrides the API key stored in the database (D11), like Sonarr's
    /// `SONARR__AUTH__APIKEY`. `None` uses the stored, generated one.
    pub api_key: Option<Secret>,
    /// Name of the UI account created at first start (D29); upstream's
    /// `InitialUsername`, `sonarr` when unset.
    pub initial_username: Option<String>,
    /// Its password; upstream's `InitialPassword`. `None` generates one and
    /// logs it once. Only read while no account exists.
    pub initial_password: Option<Secret>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerConfig {
    /// Unix socket nginx proxies to. The primary listener (D4).
    pub socket_path: Option<PathBuf>,
    /// File mode applied to the socket after binding.
    pub socket_mode: u32,
    /// TCP HTTP/1.1 fallback listener.
    pub tcp_bind: Option<SocketAddr>,
    /// Sonarr's `UrlBase`: empty, or a path starting with `/` and not ending with one.
    pub url_base: String,
    /// Proxies, besides loopback and the Unix socket, whose `X-Forwarded-*`
    /// headers are believed. Sonarr's `TrustedNetworks`.
    pub trusted_networks: Vec<IpNet>,
    /// Host names (lowercase, no port) a request may name and still be let
    /// in without signing in as a local address; IP addresses and
    /// `localhost` always may. Against DNS rebinding (D180).
    pub allowed_hosts: Vec<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            socket_path: None,
            socket_mode: DEFAULT_SOCKET_MODE,
            tcp_bind: Some(DEFAULT_TCP_BIND),
            url_base: String::new(),
            trusted_networks: Vec::new(),
            allowed_hosts: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatabaseConfig {
    /// `postgres://` URL; holds the password, so never logged. Required to run,
    /// checked at startup rather than here so tests can build configs without one.
    pub url: Option<Secret>,
    pub max_connections: u32,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            url: None,
            max_connections: DEFAULT_DATABASE_MAX_CONNECTIONS,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogConfig {
    /// A `tracing` filter directive such as `info` or `denkeeper_server=debug`.
    pub level: String,
    /// Where the daily log files and `archive.log.zst` go (D33); `log` in
    /// the working directory by default. Empty turns log files off.
    pub directory: Option<PathBuf>,
    /// Upstream's `LogFileRetentionDays`: days a log file stays as is
    /// before it moves into the archive.
    pub file_retention_days: u32,
    /// zstd level for the archive (1 to 22).
    pub archive_level: u32,
    /// The `zstd` program that compresses (D33); found on `PATH` by default.
    pub zstd_command: String,
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            level: DEFAULT_LOG_LEVEL.to_owned(),
            directory: Some(PathBuf::from("log")),
            file_retention_days: 7,
            archive_level: 19,
            zstd_command: "zstd".to_owned(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read config file {path}: {source}")]
    Read {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The file isn't valid TOML or has unknown keys.
    #[error("invalid config file: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid {field} {value:?}: {reason}")]
    Invalid {
        field: &'static str,
        value: String,
        reason: String,
    },
}

/// The file as written; every field optional so defaults fill the gaps.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    server: FileServer,
    #[serde(default)]
    database: FileDatabase,
    #[serde(default)]
    auth: FileAuth,
    #[serde(default)]
    metadata: FileMetadata,
    #[serde(default)]
    log: FileLog,
    #[serde(default)]
    history: FileHistory,
    #[serde(default)]
    backup: FileBackup,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileBackup {
    database_dump: Option<bool>,
    pg_dump_command: Option<String>,
    pg_restore_command: Option<String>,
    psql_command: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileHistory {
    archive_after_days: Option<u32>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileMetadata {
    tmdb_api_key: Option<String>,
    fanart_api_key: Option<String>,
    acoustid_api_key: Option<String>,
    musicbrainz_url: Option<String>,
}

// By hand so the key can't reach a log through `{:?}`.
impl fmt::Debug for FileMetadata {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileMetadata")
            .field(
                "tmdb_api_key",
                &self.tmdb_api_key.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "fanart_api_key",
                &self.fanart_api_key.as_ref().map(|_| "[redacted]"),
            )
            .field(
                "acoustid_api_key",
                &self.acoustid_api_key.as_ref().map(|_| "[redacted]"),
            )
            .field("musicbrainz_url", &self.musicbrainz_url)
            .finish()
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileAuth {
    api_key: Option<String>,
    initial_username: Option<String>,
    initial_password: Option<String>,
}

// By hand so the key can't reach a log through `{:?}`.
impl fmt::Debug for FileAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileAuth")
            .field("api_key", &self.api_key.as_ref().map(|_| "[redacted]"))
            .field("initial_username", &self.initial_username)
            .field(
                "initial_password",
                &self.initial_password.as_ref().map(|_| "[redacted]"),
            )
            .finish()
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDatabase {
    url: Option<String>,
    max_connections: Option<u32>,
}

// By hand so the URL (and its password) can't reach a log through `{:?}`.
impl fmt::Debug for FileDatabase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FileDatabase")
            .field("url", &self.url.as_ref().map(|_| "[redacted]"))
            .field("max_connections", &self.max_connections)
            .finish()
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileServer {
    socket_path: Option<PathBuf>,
    socket_mode: Option<String>,
    tcp_bind: Option<String>,
    url_base: Option<String>,
    trusted_networks: Option<Vec<String>>,
    allowed_hosts: Option<Vec<String>>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileLog {
    level: Option<String>,
    directory: Option<String>,
    file_retention_days: Option<u32>,
    archive_level: Option<u32>,
    zstd_command: Option<String>,
}

/// The name a `DENKEEPER_*` variable had before the rename (D85).
#[must_use]
pub fn old_env_name(name: &str) -> Option<String> {
    name.strip_prefix("DENKEEPER_")
        .map(|rest| format!("SONARR_RS_{rest}"))
}

impl Config {
    /// Loads `path` (if given) and applies the process environment.
    pub fn load(path: Option<&Path>) -> Result<Self, ConfigError> {
        let text = match path {
            Some(path) => {
                Some(
                    std::fs::read_to_string(path).map_err(|source| ConfigError::Read {
                        path: path.to_path_buf(),
                        source,
                    })?,
                )
            }
            None => None,
        };
        Self::from_sources(text.as_deref(), |name| std::env::var(name).ok())
    }

    /// Builds a config from file text and an environment lookup; the seam tests use.
    pub fn from_sources(
        file_text: Option<&str>,
        env: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, ConfigError> {
        let file: FileConfig = match file_text {
            Some(text) => toml::from_str(text)?,
            None => FileConfig::default(),
        };
        let env = |name: &str| {
            env(name)
                .or_else(|| old_env_name(name).and_then(|old| env(&old)))
                .filter(|value| !value.trim().is_empty())
        };
        let defaults = Config::default();

        let socket_path = env("DENKEEPER_SOCKET_PATH")
            .map(PathBuf::from)
            .or(file.server.socket_path);

        let socket_mode = match env("DENKEEPER_SOCKET_MODE").or(file.server.socket_mode) {
            Some(text) => parse_mode(&text)?,
            None => defaults.server.socket_mode,
        };

        let tcp_bind = match env("DENKEEPER_TCP_BIND").or(file.server.tcp_bind) {
            Some(text) => Some(parse_socket_addr(&text)?),
            // Socket first: TCP only comes on by itself when there is no socket.
            None if socket_path.is_none() => defaults.server.tcp_bind,
            None => None,
        };

        let url_base = normalize_url_base(
            &env("DENKEEPER_URL_BASE")
                .or(file.server.url_base)
                .unwrap_or_default(),
        )?;

        let trusted_networks = match env("DENKEEPER_TRUSTED_NETWORKS") {
            Some(list) => parse_networks(list.split(','))?,
            None => parse_networks(file.server.trusted_networks.unwrap_or_default().iter())?,
        };

        let allowed_hosts: Vec<String> = match env("DENKEEPER_ALLOWED_HOSTS") {
            Some(list) => list.split(',').map(str::to_owned).collect(),
            None => file.server.allowed_hosts.unwrap_or_default(),
        }
        .iter()
        .map(|host| host.trim().trim_end_matches('.').to_ascii_lowercase())
        .filter(|host| !host.is_empty())
        .collect();

        let api_key = match env("DENKEEPER_API_KEY").or(file.auth.api_key) {
            Some(key) if key.chars().any(char::is_whitespace) => {
                // The value is secret: name the problem, not the key.
                return Err(invalid(
                    "auth.api_key",
                    "(hidden)",
                    "must not contain whitespace",
                ));
            }
            Some(key) => Some(Secret::new(key)),
            None => None,
        };

        let initial_username = env("DENKEEPER_INITIAL_USERNAME")
            .or(file.auth.initial_username)
            .map(|name| name.trim().to_owned())
            .filter(|name| !name.is_empty());
        let initial_password = env("DENKEEPER_INITIAL_PASSWORD")
            .or(file.auth.initial_password)
            .filter(|password| !password.trim().is_empty())
            .map(Secret::new);

        let tmdb_api_key = env("DENKEEPER_TMDB_API_KEY")
            .or(file.metadata.tmdb_api_key)
            .map(|key| Secret::new(key.trim().to_owned()));
        let fanart_api_key = env("DENKEEPER_FANART_API_KEY")
            .or(file.metadata.fanart_api_key)
            .map(|key| Secret::new(key.trim().to_owned()))
            .filter(|key| !key.expose().is_empty());
        let acoustid_api_key = env("DENKEEPER_ACOUSTID_API_KEY")
            .or(file.metadata.acoustid_api_key)
            .map(|key| Secret::new(key.trim().to_owned()))
            .filter(|key| !key.expose().is_empty());
        let musicbrainz_url = env("DENKEEPER_MUSICBRAINZ_URL")
            .or(file.metadata.musicbrainz_url)
            .map(|url| url.trim().to_owned())
            .filter(|url| !url.is_empty());
        if let Some(value) = &musicbrainz_url
            && !url::Url::parse(value)
                .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.has_host())
        {
            return Err(ConfigError::Invalid {
                field: "musicbrainz_url",
                value: value.clone(),
                reason: "not an http or https URL".to_owned(),
            });
        }

        let url = env("DENKEEPER_DATABASE_URL")
            .or(file.database.url)
            .map(Secret::new);
        let max_connections = match env("DENKEEPER_DATABASE_MAX_CONNECTIONS") {
            Some(text) => text
                .trim()
                .parse::<u32>()
                .map_err(|error| invalid("database.max_connections", &text, error))?,
            None => file
                .database
                .max_connections
                .unwrap_or(defaults.database.max_connections),
        };
        if max_connections == 0 {
            return Err(invalid(
                "database.max_connections",
                "0",
                "must be at least 1",
            ));
        }

        let level = env("DENKEEPER_LOG_LEVEL")
            .or(file.log.level)
            .unwrap_or(defaults.log.level);

        let directory = match env("DENKEEPER_LOG_DIRECTORY").or(file.log.directory) {
            Some(text) if text.trim().is_empty() => None,
            Some(text) => Some(PathBuf::from(text.trim())),
            None => defaults.log.directory.clone(),
        };
        let file_retention_days = match env("DENKEEPER_LOG_FILE_RETENTION_DAYS") {
            Some(text) => text
                .trim()
                .parse::<u32>()
                .map_err(|error| invalid("log.file_retention_days", &text, error))?,
            None => file
                .log
                .file_retention_days
                .unwrap_or(defaults.log.file_retention_days),
        };
        let archive_level = match env("DENKEEPER_LOG_ARCHIVE_LEVEL") {
            Some(text) => text
                .trim()
                .parse::<u32>()
                .map_err(|error| invalid("log.archive_level", &text, error))?,
            None => file.log.archive_level.unwrap_or(defaults.log.archive_level),
        };
        if !(1..=22).contains(&archive_level) {
            return Err(invalid(
                "log.archive_level",
                &archive_level.to_string(),
                "must be 1 to 22",
            ));
        }
        let zstd_command = env("DENKEEPER_LOG_ZSTD_COMMAND")
            .or(file.log.zstd_command)
            .map(|command| command.trim().to_owned())
            .filter(|command| !command.is_empty())
            .unwrap_or(defaults.log.zstd_command);

        let archive_after_days = match env("DENKEEPER_HISTORY_ARCHIVE_AFTER_DAYS") {
            Some(text) => text
                .trim()
                .parse::<u32>()
                .map_err(|error| invalid("history.archive_after_days", &text, error))?,
            None => file
                .history
                .archive_after_days
                .unwrap_or(defaults.history.archive_after_days),
        };

        let database_dump = match env("DENKEEPER_BACKUP_DATABASE_DUMP") {
            Some(text) => text
                .trim()
                .parse::<bool>()
                .map_err(|error| invalid("backup.database_dump", &text, error))?,
            None => file
                .backup
                .database_dump
                .unwrap_or(defaults.backup.database_dump),
        };
        let pg_dump_command = env("DENKEEPER_BACKUP_PG_DUMP_COMMAND")
            .or(file.backup.pg_dump_command)
            .map(|command| command.trim().to_owned())
            .filter(|command| !command.is_empty())
            .unwrap_or(defaults.backup.pg_dump_command);
        let pg_restore_command = env("DENKEEPER_BACKUP_PG_RESTORE_COMMAND")
            .or(file.backup.pg_restore_command)
            .map(|command| command.trim().to_owned())
            .filter(|command| !command.is_empty())
            .unwrap_or(defaults.backup.pg_restore_command);
        let psql_command = env("DENKEEPER_BACKUP_PSQL_COMMAND")
            .or(file.backup.psql_command)
            .map(|command| command.trim().to_owned())
            .filter(|command| !command.is_empty())
            .unwrap_or(defaults.backup.psql_command);

        Ok(Config {
            server: ServerConfig {
                socket_path,
                socket_mode,
                tcp_bind,
                url_base,
                trusted_networks,
                allowed_hosts,
            },
            database: DatabaseConfig {
                url,
                max_connections,
            },
            auth: AuthConfig {
                api_key,
                initial_username,
                initial_password,
            },
            metadata: MetadataConfig {
                tmdb_api_key,
                fanart_api_key,
                acoustid_api_key,
                musicbrainz_url,
            },
            log: LogConfig {
                level,
                directory,
                file_retention_days,
                archive_level,
                zstd_command,
            },
            history: HistoryConfig { archive_after_days },
            backup: BackupConfig {
                database_dump,
                pg_dump_command,
                pg_restore_command,
                psql_command,
            },
        })
    }
}

fn invalid(field: &'static str, value: &str, reason: impl fmt::Display) -> ConfigError {
    ConfigError::Invalid {
        field,
        value: value.to_owned(),
        reason: reason.to_string(),
    }
}

/// Octal permission bits, written like `chmod` takes them: `660` or `0660`.
fn parse_mode(text: &str) -> Result<u32, ConfigError> {
    let trimmed = text.trim();
    let digits = trimmed.strip_prefix("0o").unwrap_or(trimmed);
    let mode =
        u32::from_str_radix(digits, 8).map_err(|error| invalid("socket_mode", text, error))?;
    if mode > 0o777 {
        return Err(invalid(
            "socket_mode",
            text,
            "only permission bits (at most 0777) are allowed",
        ));
    }
    Ok(mode)
}

fn parse_socket_addr(text: &str) -> Result<SocketAddr, ConfigError> {
    text.trim()
        .parse::<SocketAddr>()
        .map_err(|error| invalid("tcp_bind", text, error))
}

/// Mirrors Sonarr's `ConfigFileProvider.UrlBase`: surrounding slashes trimmed,
/// then a single leading `/` added back unless empty.
pub(crate) fn normalize_url_base(text: &str) -> Result<String, ConfigError> {
    let trimmed = text.trim().trim_matches('/');
    if trimmed.is_empty() {
        return Ok(String::new());
    }
    if trimmed
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '?' | '#' | '%' | '\\'))
    {
        return Err(invalid(
            "url_base",
            text,
            "must be a plain path without whitespace, '?', '#', '%' or '\\'",
        ));
    }
    if trimmed
        .split('/')
        .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return Err(invalid(
            "url_base",
            text,
            "must not contain empty, '.' or '..' segments",
        ));
    }
    Ok(format!("/{trimmed}"))
}

/// Accepts CIDR (`10.0.0.0/8`) or a bare address (`192.168.1.5`, a single host).
fn parse_networks<S: AsRef<str>>(
    entries: impl IntoIterator<Item = S>,
) -> Result<Vec<IpNet>, ConfigError> {
    let mut networks = Vec::new();
    for entry in entries {
        let entry = entry.as_ref().trim();
        if entry.is_empty() {
            continue;
        }
        let network = entry
            .parse::<IpNet>()
            .or_else(|_| entry.parse::<IpAddr>().map(IpNet::from))
            .map_err(|_| {
                invalid(
                    "trusted_networks",
                    entry,
                    "expected an address or CIDR network",
                )
            })?;
        networks.push(network);
    }
    Ok(networks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(file: Option<&str>, env: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let env: HashMap<String, String> = env
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        Config::from_sources(file, |name| env.get(name).cloned())
    }

    #[test]
    fn log_files_have_defaults_and_bounds() {
        let config = load(None, &[]).unwrap();
        assert_eq!(config.log.directory, Some(PathBuf::from("log")));
        assert_eq!(
            (config.log.file_retention_days, config.log.archive_level),
            (7, 19)
        );
        assert_eq!(config.log.zstd_command, "zstd");
        let file = "[log]\ndirectory = \"\"\nfile_retention_days = 30\n";
        let config = load(Some(file), &[("DENKEEPER_LOG_ARCHIVE_LEVEL", "22")]).unwrap();
        assert_eq!(config.log.directory, None, "empty turns files off");
        assert_eq!(
            (config.log.file_retention_days, config.log.archive_level),
            (30, 22)
        );
        assert!(
            load(None, &[("DENKEEPER_LOG_ARCHIVE_LEVEL", "23")]).is_err(),
            "zstd's archive levels stop at 22"
        );
    }

    #[test]
    fn history_archive_age_comes_from_file_or_environment() {
        let defaults = Config::from_sources(None, |_| None).unwrap();
        assert_eq!(defaults.history.archive_after_days, 182);
        let file = "[history]\narchive_after_days = 0\n";
        let config = Config::from_sources(Some(file), |_| None).unwrap();
        assert_eq!(config.history.archive_after_days, 0, "0 keeps everything");
        let config = Config::from_sources(Some(file), |name| {
            (name == "DENKEEPER_HISTORY_ARCHIVE_AFTER_DAYS").then(|| "365".to_owned())
        })
        .unwrap();
        assert_eq!(
            config.history.archive_after_days, 365,
            "the environment wins"
        );
    }

    #[test]
    fn no_file_no_env_listens_on_default_tcp_only() {
        let config = load(None, &[]).unwrap();
        assert_eq!(config.server.socket_path, None);
        assert_eq!(config.server.tcp_bind, Some(DEFAULT_TCP_BIND));
        assert_eq!(config.server.socket_mode, DEFAULT_SOCKET_MODE);
        assert_eq!(config.server.url_base, "");
        assert!(
            config.server.trusted_networks.is_empty(),
            "no trusted networks by default, got {:?}",
            config.server.trusted_networks
        );
        assert_eq!(config.log.level, "info");
        assert_eq!(
            config,
            Config::default(),
            "Default must match an empty file and environment"
        );
    }

    #[test]
    fn socket_alone_turns_tcp_off() {
        let config = load(Some("[server]\nsocket_path = \"/run/s/s.sock\"\n"), &[]).unwrap();
        assert_eq!(
            config.server.socket_path,
            Some(PathBuf::from("/run/s/s.sock"))
        );
        assert_eq!(config.server.tcp_bind, None);
    }

    #[test]
    fn socket_and_tcp_can_both_be_set() {
        let file = "[server]\nsocket_path = \"/run/s.sock\"\ntcp_bind = \"0.0.0.0:9000\"\n";
        let config = load(Some(file), &[]).unwrap();
        assert!(
            config.server.socket_path.is_some(),
            "the socket is kept beside the TCP address"
        );
        assert_eq!(
            config.server.tcp_bind,
            Some("0.0.0.0:9000".parse::<SocketAddr>().unwrap())
        );
    }

    #[test]
    fn environment_overrides_file_and_empty_means_unset() {
        let file = "[server]\nsocket_path = \"/file.sock\"\nurl_base = \"/file\"\n[log]\nlevel = \"warn\"\n";
        let config = load(
            Some(file),
            &[
                ("DENKEEPER_SOCKET_PATH", "/env.sock"),
                ("DENKEEPER_URL_BASE", ""),
                ("DENKEEPER_LOG_LEVEL", "debug"),
                ("DENKEEPER_TRUSTED_NETWORKS", "10.0.0.0/8, 192.168.1.5"),
            ],
        )
        .unwrap();
        assert_eq!(config.server.socket_path, Some(PathBuf::from("/env.sock")));
        assert_eq!(config.server.url_base, "/file");
        assert_eq!(config.log.level, "debug");
        assert_eq!(
            config.server.trusted_networks,
            vec![
                "10.0.0.0/8".parse::<IpNet>().unwrap(),
                "192.168.1.5/32".parse::<IpNet>().unwrap()
            ]
        );
    }

    #[test]
    fn names_from_before_the_rename_still_work() {
        let config = load(
            None,
            &[
                ("SONARR_RS_URL_BASE", "/old"),
                ("SONARR_RS_LOG_LEVEL", "debug"),
                ("DENKEEPER_LOG_LEVEL", "warn"),
            ],
        )
        .unwrap();
        assert_eq!(
            config.server.url_base, "/old",
            "old name used when new unset"
        );
        assert_eq!(config.log.level, "warn", "the new name wins");
    }

    #[test]
    fn url_base_is_normalized_like_sonarr() {
        assert_eq!(normalize_url_base("").unwrap(), "");
        assert_eq!(normalize_url_base("/").unwrap(), "");
        assert_eq!(normalize_url_base("sonarr").unwrap(), "/sonarr");
        assert_eq!(normalize_url_base("/sonarr/").unwrap(), "/sonarr");
        assert_eq!(normalize_url_base(" /tv/sonarr ").unwrap(), "/tv/sonarr");
    }

    #[test]
    fn url_base_rejects_unsafe_paths() {
        for bad in ["/a b", "/a?b", "/a#b", "/a//b", "/../x", "/a/./b", "/a%2f"] {
            assert!(normalize_url_base(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn socket_mode_parses_octal_and_rejects_non_permission_bits() {
        assert_eq!(parse_mode("660").unwrap(), 0o660);
        assert_eq!(parse_mode("0600").unwrap(), 0o600);
        assert_eq!(parse_mode("0o666").unwrap(), 0o666);
        assert!(
            parse_mode("4777").is_err(),
            "a socket mode with the setuid bit is refused"
        );
        assert!(
            parse_mode("rw-rw----").is_err(),
            "a socket mode must be octal, not symbolic"
        );
    }

    #[test]
    fn bad_values_are_reported_with_their_field() {
        let error = load(None, &[("DENKEEPER_TCP_BIND", "localhost")]).unwrap_err();
        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    field: "tcp_bind",
                    ..
                }
            ),
            "an address without a port is reported against tcp_bind: {error}"
        );
        let error = load(Some("[server]\ntrusted_networks = [\"nope\"]\n"), &[]).unwrap_err();
        assert!(
            matches!(
                error,
                ConfigError::Invalid {
                    field: "trusted_networks",
                    ..
                }
            ),
            "a network that isn't one is reported against trusted_networks: {error}"
        );
    }

    #[test]
    fn allowed_hosts_are_lowercase_names() {
        let config = load(
            Some("[server]\nallowed_hosts = [\"Denkeeper.LAN.\", \" \"]\n"),
            &[],
        )
        .unwrap();
        assert_eq!(config.server.allowed_hosts, ["denkeeper.lan"]);
        let config = load(None, &[("DENKEEPER_ALLOWED_HOSTS", "a.lan, B.lan")]).unwrap();
        assert_eq!(config.server.allowed_hosts, ["a.lan", "b.lan"]);
    }

    #[test]
    fn database_url_comes_from_file_or_environment_and_is_never_shown() {
        let config = load(None, &[]).unwrap();
        assert_eq!(config.database.url, None);
        assert_eq!(
            config.database.max_connections,
            DEFAULT_DATABASE_MAX_CONNECTIONS
        );

        let file = "[database]\nurl = \"postgres://u:filepass@db/sonarr\"\nmax_connections = 4\n";
        let config = load(Some(file), &[]).unwrap();
        assert_eq!(
            config.database.url.as_ref().unwrap().expose(),
            "postgres://u:filepass@db/sonarr"
        );
        assert_eq!(config.database.max_connections, 4);

        let config = load(
            Some(file),
            &[("DENKEEPER_DATABASE_URL", "postgres://u:envpass@db/x")],
        )
        .unwrap();
        assert_eq!(
            config.database.url.as_ref().unwrap().expose(),
            "postgres://u:envpass@db/x"
        );
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("envpass") && !shown.contains("filepass"),
            "{shown}"
        );
    }

    #[test]
    fn database_max_connections_must_be_positive() {
        assert!(
            load(None, &[("DENKEEPER_DATABASE_MAX_CONNECTIONS", "0")]).is_err(),
            "a pool of no connections is refused"
        );
        assert!(
            load(None, &[("DENKEEPER_DATABASE_MAX_CONNECTIONS", "many")]).is_err(),
            "a pool size that isn't a number is refused"
        );
    }

    #[test]
    fn api_key_override_comes_from_file_or_environment_and_is_never_shown() {
        assert_eq!(load(None, &[]).unwrap().auth.api_key, None);
        let file = "[auth]\napi_key = \"filekey123\"\n";
        let config = load(Some(file), &[]).unwrap();
        assert_eq!(config.auth.api_key.as_ref().unwrap().expose(), "filekey123");
        let config = load(Some(file), &[("DENKEEPER_API_KEY", "envkey456")]).unwrap();
        assert_eq!(config.auth.api_key.as_ref().unwrap().expose(), "envkey456");
        let shown = format!("{config:?}");
        assert!(!shown.contains("envkey456"), "API key leaked into {shown}");
        let error = load(None, &[("DENKEEPER_API_KEY", "has space")]).unwrap_err();
        assert!(
            !error.to_string().contains("has space"),
            "error shows the key: {error}"
        );
    }

    #[test]
    fn tmdb_key_comes_from_file_or_environment_and_is_never_shown() {
        assert_eq!(load(None, &[]).unwrap().metadata.tmdb_api_key, None);
        let file = "[metadata]\ntmdb_api_key = \"filetmdb\"\n";
        let config = load(Some(file), &[]).unwrap();
        assert_eq!(
            config.metadata.tmdb_api_key.as_ref().unwrap().expose(),
            "filetmdb"
        );
        let config = load(Some(file), &[("DENKEEPER_TMDB_API_KEY", "envtmdb")]).unwrap();
        assert_eq!(
            config.metadata.tmdb_api_key.as_ref().unwrap().expose(),
            "envtmdb"
        );
        let shown = format!("{config:?}");
        assert!(!shown.contains("envtmdb"), "TMDB key leaked into {shown}");
    }

    #[test]
    fn fanart_key_comes_from_file_or_environment_and_is_never_shown() {
        assert_eq!(load(None, &[]).unwrap().metadata.fanart_api_key, None);
        let file = "[metadata]\nfanart_api_key = \"filefanart\"\n";
        let config = load(Some(file), &[]).unwrap();
        assert_eq!(
            config.metadata.fanart_api_key.as_ref().unwrap().expose(),
            "filefanart"
        );
        let config = load(Some(file), &[("DENKEEPER_FANART_API_KEY", "envfanart")]).unwrap();
        assert_eq!(
            config.metadata.fanart_api_key.as_ref().unwrap().expose(),
            "envfanart"
        );
        let blank = load(Some("[metadata]\nfanart_api_key = \" \"\n"), &[]).unwrap();
        assert_eq!(blank.metadata.fanart_api_key, None);
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("envfanart"),
            "fanart.tv key leaked into {shown}"
        );
    }

    #[test]
    fn a_musicbrainz_mirror_comes_from_file_or_environment() {
        assert_eq!(load(None, &[]).unwrap().metadata.musicbrainz_url, None);
        let file = "[metadata]\nmusicbrainz_url = \" http://mirror:5000/ws/2 \"\n";
        assert_eq!(
            load(Some(file), &[])
                .unwrap()
                .metadata
                .musicbrainz_url
                .as_deref(),
            Some("http://mirror:5000/ws/2")
        );
        let env = [("DENKEEPER_MUSICBRAINZ_URL", "https://mb.lan/ws/2")];
        assert_eq!(
            load(Some(file), &env)
                .unwrap()
                .metadata
                .musicbrainz_url
                .as_deref(),
            Some("https://mb.lan/ws/2")
        );
        for bad in ["mirror:5000", "ftp://mirror/ws/2", "/ws/2"] {
            let file = format!("[metadata]\nmusicbrainz_url = \"{bad}\"\n");
            assert!(
                matches!(
                    load(Some(&file), &[]),
                    Err(ConfigError::Invalid {
                        field: "musicbrainz_url",
                        ..
                    })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn acoustid_key_comes_from_file_or_environment_and_is_never_shown() {
        assert_eq!(load(None, &[]).unwrap().metadata.acoustid_api_key, None);
        let file = "[metadata]\nacoustid_api_key = \"fileacoustid\"\n";
        let config = load(Some(file), &[]).unwrap();
        assert_eq!(
            config.metadata.acoustid_api_key.as_ref().unwrap().expose(),
            "fileacoustid"
        );
        let config = load(Some(file), &[("DENKEEPER_ACOUSTID_API_KEY", "envacoustid")]).unwrap();
        assert_eq!(
            config.metadata.acoustid_api_key.as_ref().unwrap().expose(),
            "envacoustid"
        );
        let blank = load(Some("[metadata]\nacoustid_api_key = \"\"\n"), &[]).unwrap();
        assert_eq!(blank.metadata.acoustid_api_key, None);
        let shown = format!("{config:?}");
        assert!(
            !shown.contains("envacoustid"),
            "AcoustID key leaked into {shown}"
        );
    }

    #[test]
    fn unknown_keys_are_rejected() {
        assert!(
            matches!(
                load(Some("[server]\nport = 8989\n"), &[]),
                Err(ConfigError::Parse(_))
            ),
            "a key the config doesn't know is a parse error, not ignored"
        );
    }
}
