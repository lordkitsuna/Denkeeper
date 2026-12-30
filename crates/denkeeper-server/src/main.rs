//! Denkeeper entry point.

use std::future::Future;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::Context;
use denkeeper_db::commands::{Registry, Worker, WorkerOptions};
use denkeeper_db::log_events::NewLogEvent;
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{Database, DatabaseError, DatabaseOptions, Secret};
use denkeeper_metadata::cover_art::CoverArtClient;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::xem::XemClient;
use denkeeper_server::api::ApiState;
use denkeeper_server::app_state::AppState;
use denkeeper_server::config::Config;
use denkeeper_server::dry_run::Enforcement;
use denkeeper_server::dry_run_supervisor;
use denkeeper_server::dry_run_supervisor::Supervised;
use denkeeper_server::folders::Folders;
use denkeeper_server::lifecycle::Lifecycle;
use denkeeper_server::logs::log_files::LogFiles;
use denkeeper_server::server::Server;
use denkeeper_server::ui::ui_state::UiState;
use denkeeper_server::write_sandbox::WritableFolders;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

const USAGE: &str = "\
Usage: denkeeper [--config <file>] [--print-api-key | --reset-password]
       denkeeper [--config <file>] --import-sonarr <sonarr.db> [--dry-run] [--sqlite <program>]
       denkeeper [--config <file>] --import-radarr <radarr.db> [--dry-run] [--sqlite <program>]
       denkeeper [--config <file>] --import-lidarr <lidarr.db> [--dry-run] [--sqlite <program>]

Options:
  -c, --config <file>  TOML config file (also DENKEEPER_CONFIG)
      --print-api-key  Print the API key (creating it if needed) and exit
      --reset-password Give the web UI account a new password, print it and exit
      --import-sonarr <sonarr.db>
                       Import series, settings, indexers and download clients
                       from a Sonarr database (read only), print what happened
                       and exit; needs the sqlite3 program and a TMDB key
      --import-radarr <radarr.db>
                       Import movies and settings from a Radarr database
                       (read only), print what happened and exit; needs
                       the sqlite3 program and a TMDB key
      --import-lidarr <lidarr.db>
                       Import artists and settings from a Lidarr database
                       (read only), print what happened and exit; needs
                       the sqlite3 program
      --dry-run        With an import: only print what would happen
      --sqlite <program>
                       The sqlite3 program to read with (default: sqlite3)
  -h, --help           Show this help
  -V, --version        Show the version

Environment overrides: DENKEEPER_SOCKET_PATH, DENKEEPER_SOCKET_MODE,
DENKEEPER_TCP_BIND, DENKEEPER_URL_BASE, DENKEEPER_TRUSTED_NETWORKS,
DENKEEPER_DATABASE_URL, DENKEEPER_DATABASE_MAX_CONNECTIONS, DENKEEPER_API_KEY,
DENKEEPER_TMDB_API_KEY,
DENKEEPER_LOG_LEVEL (RUST_LOG, if set, wins over the log level).";

fn version_line() -> String {
    format!("Denkeeper {}", env!("CARGO_PKG_VERSION"))
}

enum Command {
    Run { config: Option<PathBuf>, mode: Mode },
    Help,
    Version,
}

/// What `Run` does once the database is open.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mode {
    Serve,
    /// How scripts and users without the UI find the key.
    PrintApiKey,
    /// The way back in when the UI password is lost (upstream offers a reset
    /// token flow; a shell on the host is simpler here).
    ResetPassword,
    /// Import a Sonarr database (D35).
    ImportSonarr {
        database: PathBuf,
        dry_run: bool,
        sqlite: String,
    },
    /// Import a Radarr database (D176).
    ImportRadarr {
        database: PathBuf,
        dry_run: bool,
        sqlite: String,
    },
    /// Import a Lidarr database (D177).
    ImportLidarr {
        database: PathBuf,
        dry_run: bool,
        sqlite: String,
    },
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut config = std::env::var_os("DENKEEPER_CONFIG")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("SONARR_RS_CONFIG").filter(|value| !value.is_empty()))
        .map(PathBuf::from);
    let mut mode = Mode::Serve;
    let mut import: Option<PathBuf> = None;
    let mut import_radarr: Option<PathBuf> = None;
    let mut import_lidarr: Option<PathBuf> = None;
    let mut dry_run = false;
    let mut sqlite = "sqlite3".to_owned();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--print-api-key" => mode = Mode::PrintApiKey,
            "--reset-password" => mode = Mode::ResetPassword,
            "--import-sonarr" => {
                let path = args
                    .next()
                    .ok_or("--import-sonarr needs the sonarr.db path")?;
                import = Some(PathBuf::from(path));
            }
            "--import-radarr" => {
                let path = args
                    .next()
                    .ok_or("--import-radarr needs the radarr.db path")?;
                import_radarr = Some(PathBuf::from(path));
            }
            "--import-lidarr" => {
                let path = args
                    .next()
                    .ok_or("--import-lidarr needs the lidarr.db path")?;
                import_lidarr = Some(PathBuf::from(path));
            }
            "--dry-run" => dry_run = true,
            "--sqlite" => sqlite = args.next().ok_or("--sqlite needs a program")?,
            "-V" | "--version" => return Ok(Command::Version),
            "-c" | "--config" => {
                let path = args.next().ok_or("--config needs a file path")?;
                config = Some(PathBuf::from(path));
            }
            other => match other.strip_prefix("--config=") {
                Some(path) => config = Some(PathBuf::from(path)),
                None => return Err(format!("unknown argument: {other}")),
            },
        }
    }
    if [&import, &import_radarr, &import_lidarr]
        .iter()
        .filter(|import| import.is_some())
        .count()
        > 1
    {
        return Err("each import is a separate run".to_owned());
    }
    if let Some(database) = import_lidarr {
        if mode != Mode::Serve {
            return Err("--import-lidarr can't be combined with that".to_owned());
        }
        mode = Mode::ImportLidarr {
            database,
            dry_run,
            sqlite,
        };
        return Ok(Command::Run { config, mode });
    }
    match (import, import_radarr) {
        (Some(_), Some(_)) => return Err("each import is a separate run".to_owned()),
        (Some(database), None) => {
            if mode != Mode::Serve {
                return Err("--import-sonarr can't be combined with that".to_owned());
            }
            mode = Mode::ImportSonarr {
                database,
                dry_run,
                sqlite,
            };
        }
        (None, Some(database)) => {
            if mode != Mode::Serve {
                return Err("--import-radarr can't be combined with that".to_owned());
            }
            mode = Mode::ImportRadarr {
                database,
                dry_run,
                sqlite,
            };
        }
        (None, None) if dry_run => {
            return Err(
                "--dry-run goes with --import-sonarr, --import-radarr or --import-lidarr"
                    .to_owned(),
            );
        }
        (None, None) => {}
    }
    Ok(Command::Run { config, mode })
}

fn main() -> ExitCode {
    denkeeper_server::api::system_routes::mark_started();
    let (config_path, mode) = match parse_args(std::env::args().skip(1)) {
        Ok(Command::Run { config, mode }) => (config, mode),
        Ok(Command::Help) => {
            println!("{}\n\n{USAGE}", version_line());
            return ExitCode::SUCCESS;
        }
        Ok(Command::Version) => {
            println!("{}", version_line());
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };

    match run(config_path, mode) {
        Ok(Ending::Stopped) => ExitCode::SUCCESS,
        // A sandboxed child can't leave its sandbox: its supervisor
        // restarts (D178).
        Ok(Ending::Restart) if dry_run_supervisor::sandboxed().is_some() => {
            ExitCode::from(dry_run_supervisor::RESTART_EXIT_CODE)
        }
        Ok(Ending::Restart) => {
            let error = restart();
            eprintln!("Denkeeper: restarting failed: {error}");
            ExitCode::FAILURE
        }
        Ok(Ending::Supervise(writable)) => match dry_run_supervisor::supervise(&writable) {
            Ok(Supervised::Stopped) => ExitCode::SUCCESS,
            Ok(Supervised::Restart) => {
                let error = restart();
                eprintln!("Denkeeper: restarting failed: {error}");
                ExitCode::FAILURE
            }
            Ok(Supervised::Failed(code)) => ExitCode::from(code),
            Err(error) => {
                eprintln!("Denkeeper: starting the dry run failed: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            // The subscriber may not exist yet (bad config), so print directly too.
            eprintln!("Denkeeper: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(config_path: Option<PathBuf>, mode: Mode) -> anyhow::Result<Ending> {
    let config = Config::load(config_path.as_deref()).context("loading configuration")?;
    denkeeper_server::config_file::record(config_path.as_deref(), &config);
    // The covers and the restore staging folder, beside the config file.
    let folders = Folders::beside_config(config_path.as_deref());
    denkeeper_server::backup::record(&config.backup, config.database.url.clone());
    denkeeper_server::backup_restore::record(&config.backup, config.database.url.clone());
    let database_options = DatabaseOptions {
        url: config.database.url.clone().context(
            "no database configured: set [database] url in the config file or DENKEEPER_DATABASE_URL",
        )?,
        max_connections: config.database.max_connections,
    };
    // Kept to the end: dropping the guard flushes the log file.
    let Logging {
        files: log_files,
        database_events,
        file_guard: _file_guard,
    } = start_logging(&config, &mode)?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    runtime.block_on(async {
        let stop = StopSwitch::new();
        let Some(database) = open_database(&database_options, &folders, &stop).await? else {
            return Ok(Ending::Stopped);
        };
        let keys = api_keys(database.pool(), &config).await?;
        if let Some(ending) = run_account_mode(&mode, database.pool(), &keys.full).await? {
            return Ok(ending);
        }
        if mode == Mode::Serve
            && let Some(ending) =
                choose_dry_run(database.pool(), &config, log_files.as_ref()).await?
        {
            return Ok(ending);
        }
        let tmdb = tmdb_client(&config)?;
        if let Some(ending) =
            run_import_mode(&mode, database.pool(), tmdb.as_deref(), &config).await?
        {
            return Ok(ending);
        }
        let serving = Serving {
            database,
            keys,
            tmdb,
            log_files,
            database_events,
            folders,
        };
        serve(&config, serving, &stop).await
    })
}

/// What [`start_logging`] set up.
struct Logging {
    /// The log folder, when serving with one (D33).
    files: Option<LogFiles>,
    /// Events for the database log (D124), waiting until the database is
    /// open and the server runs.
    database_events: mpsc::Receiver<NewLogEvent>,
    /// Flushes the log file when dropped.
    file_guard: Option<WorkerGuard>,
}

/// Starts logging. Logs go to stderr so stdout carries only requested
/// output (`--print-api-key`), safe to capture in scripts. While serving
/// they also go to a daily file in the log folder (D33), and to the
/// database log once it is open (D124).
fn start_logging(config: &Config, mode: &Mode) -> anyhow::Result<Logging> {
    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(&config.log.level))
        .context("invalid log level")?;
    let (files, file_layer, file_guard) = match log_folder(config, mode) {
        Some((files, appender)) => {
            let (writer, guard) = tracing_appender::non_blocking(appender);
            let layer = tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(writer);
            (Some(files), Some(layer), Some(guard))
        }
        None => (None, None, None),
    };
    let (database_log, database_events) = denkeeper_server::logs::database_log::channel();
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer().with_writer(std::io::stderr))
        .with(file_layer)
        .with(database_log)
        .init();
    tracing::info!("{}", version_line());
    if let Some(files) = &files {
        tracing::info!(directory = %files.directory.display(), "log files");
    }
    Ok(Logging {
        files,
        database_events,
        file_guard,
    })
}

/// One stop switch for everything: a signal flips it, and so does any
/// part failing, so the rest never runs half-alive.
struct StopSwitch {
    sender: Arc<watch::Sender<bool>>,
    receiver: watch::Receiver<bool>,
}

impl StopSwitch {
    /// The switch, flipped by SIGINT or SIGTERM. Needs the runtime.
    fn new() -> Self {
        let (sender, receiver) = watch::channel(false);
        let sender = Arc::new(sender);
        let on_signal = sender.clone();
        tokio::spawn(async move {
            shutdown_signal().await;
            let _ = on_signal.send(true);
        });
        Self { sender, receiver }
    }

    fn stop(&self) {
        let _ = self.sender.send(true);
    }

    /// Resolves once the switch is flipped.
    fn stopped(&self) -> impl Future<Output = ()> + Send + use<> {
        let mut receiver = self.receiver.clone();
        async move {
            let _ = receiver.wait_for(|stop| *stop).await;
        }
    }
}

/// Connects (waiting for the database until stopped), applies a restore
/// staged in `folders` before the migrations (D60), runs them, then puts
/// the stored proxy settings in use (D97). `None` when stopped while
/// waiting.
async fn open_database(
    options: &DatabaseOptions,
    folders: &Folders,
    stop: &StopSwitch,
) -> anyhow::Result<Option<Database>> {
    let staging = folders.restore_staging().to_path_buf();
    let database = match Database::connect_then(options, stop.stopped(), move |pool| {
        denkeeper_server::backup_restore::apply_staged(pool, staging)
    })
    .await
    {
        Ok(database) => database,
        Err(DatabaseError::Cancelled) => return Ok(None),
        Err(error) => return Err(error).context("opening the database"),
    };
    denkeeper_server::outbound_proxy::apply_stored(database.pool())
        .await
        .context("reading the proxy settings")?;
    Ok(Some(database))
}

/// The API keys in use.
struct ApiKeys {
    /// The configuration's key, else the one stored in the database.
    full: Secret,
    /// The limited key, when one is made (D199).
    limited: Option<Secret>,
}

/// Reads the stored keys, which also creates the settings row the UI's
/// settings live in, and says in the log where the key in use comes from.
async fn api_keys(pool: &PgPool, config: &Config) -> anyhow::Result<ApiKeys> {
    let stored_key = denkeeper_db::host_settings::api_key(pool)
        .await
        .context("reading the API key")?;
    let limited = denkeeper_db::host_settings::limited_api_key(pool)
        .await
        .context("reading the limited API key")?;
    let full = match config.auth.api_key.clone() {
        Some(key) => {
            tracing::info!("API key: set in the configuration");
            key
        }
        None => {
            tracing::info!("API key: stored in the database; show it with --print-api-key");
            stored_key
        }
    };
    Ok(ApiKeys { full, limited })
}

/// `--print-api-key` and `--reset-password`: print and end. `None` for
/// the other modes.
async fn run_account_mode(
    mode: &Mode,
    pool: &PgPool,
    api_key: &Secret,
) -> anyhow::Result<Option<Ending>> {
    match mode {
        Mode::PrintApiKey => {
            println!("{}", api_key.expose());
            Ok(Some(Ending::Stopped))
        }
        Mode::ResetPassword => {
            match denkeeper_server::credentials::reset_password(pool)
                .await
                .context("resetting the password")?
            {
                Some((username, password)) => {
                    println!("{username}\n{}", password.expose());
                }
                None => anyhow::bail!("there is no web UI account yet"),
            }
            Ok(Some(Ending::Stopped))
        }
        Mode::Serve
        | Mode::ImportSonarr { .. }
        | Mode::ImportRadarr { .. }
        | Mode::ImportLidarr { .. } => Ok(None),
    }
}

/// Dry run mode (D178): served from a sandboxed child. Outside the
/// sandbox with it chosen, the child is started; inside it with it
/// turned off, the process starts again outside. Inside with it chosen,
/// the sandbox's enforcement is put in use and `None` goes on serving.
async fn choose_dry_run(
    pool: &PgPool,
    config: &Config,
    log_files: Option<&LogFiles>,
) -> anyhow::Result<Option<Ending>> {
    let chosen = denkeeper_db::host_settings::dry_run(pool)
        .await
        .context("reading the dry run setting")?;
    match (chosen, dry_run_supervisor::sandboxed()) {
        (true, None) => {
            tracing::info!("dry run: serving from a sandboxed process");
            return Ok(Some(Ending::Supervise(writable_folders(config, log_files))));
        }
        (false, Some(_)) => {
            tracing::info!("dry run turned off: starting again outside the sandbox");
            return Ok(Some(Ending::Restart));
        }
        (true, Some(enforcement)) => {
            match &enforcement {
                Enforcement::Unavailable(_) => {
                    tracing::warn!("dry run: {}", enforcement.describe());
                }
                Enforcement::Full | Enforcement::Partial => {
                    tracing::info!("dry run: {}", enforcement.describe());
                }
            }
            denkeeper_server::dry_run::start(enforcement);
        }
        (false, None) => {}
    }
    Ok(None)
}

/// The TMDB client on the configured key; without one, nothing is
/// refreshed from TMDB.
fn tmdb_client(config: &Config) -> anyhow::Result<Option<Arc<TmdbClient>>> {
    match &config.metadata.tmdb_api_key {
        Some(key) => {
            tracing::info!("TMDB: key configured");
            Ok(Some(Arc::new(
                TmdbClient::new(key.clone()).context("setting up the TMDB client")?,
            )))
        }
        None => {
            tracing::warn!(
                "TMDB: no key configured ([metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY); series can't be refreshed"
            );
            Ok(None)
        }
    }
}

/// The import modes (D35, D176, D177): the import runs, its report is
/// printed, and the run ends. `None` for the other modes.
async fn run_import_mode(
    mode: &Mode,
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    config: &Config,
) -> anyhow::Result<Option<Ending>> {
    let (app, report, log) = match mode {
        Mode::ImportSonarr {
            database,
            dry_run,
            sqlite,
        } => {
            let report = denkeeper_server::sonarr_import::import_run::run_import(
                pool, tmdb, database, sqlite, *dry_run,
            )
            .await
            .context("importing from Sonarr")?;
            ("Sonarr", report.text(), report.log)
        }
        Mode::ImportRadarr {
            database,
            dry_run,
            sqlite,
        } => {
            let report = denkeeper_server::radarr_import::radarr_run::run_radarr_import(
                pool, tmdb, database, sqlite, *dry_run,
            )
            .await
            .context("importing from Radarr")?;
            ("Radarr", report.text(), report.log)
        }
        Mode::ImportLidarr {
            database,
            dry_run,
            sqlite,
        } => {
            // MusicBrainz needs no key (D177).
            let musicbrainz =
                match MusicBrainzClient::configured(config.metadata.musicbrainz_url.as_deref()) {
                    Ok(client) => Some(client),
                    Err(error) => {
                        tracing::warn!(%error, "MusicBrainz: client not set up; no music metadata");
                        None
                    }
                };
            let report = denkeeper_server::lidarr_import::lidarr_run::run_lidarr_import(
                pool,
                musicbrainz.as_ref(),
                database,
                sqlite,
                *dry_run,
            )
            .await
            .context("importing from Lidarr")?;
            ("Lidarr", report.text(), report.log)
        }
        Mode::Serve | Mode::PrintApiKey | Mode::ResetPassword => return Ok(None),
    };
    println!("{report}");
    // Scripts see a partial import as a failure.
    let failures = log.as_ref().map_or(0, |log| log.failures);
    if failures > 0 {
        anyhow::bail!("{failures} item(s) of the {app} import failed");
    }
    Ok(Some(Ending::Stopped))
}

/// What serving starts from, once the one-shot modes are ruled out.
struct Serving {
    database: Database,
    keys: ApiKeys,
    tmdb: Option<Arc<TmdbClient>>,
    log_files: Option<LogFiles>,
    database_events: mpsc::Receiver<NewLogEvent>,
    /// The covers and the restore staging folder.
    folders: Folders,
}

/// Serves until stopped: the web UI account, the database log, the
/// clients, the commands, the background services and the listeners.
async fn serve(config: &Config, serving: Serving, stop: &StopSwitch) -> anyhow::Result<Ending> {
    let Serving {
        database,
        keys,
        tmdb,
        log_files,
        database_events,
        folders,
    } = serving;
    let pool = database.pool();
    initial_user(pool, config).await?;
    // ffprobe is optional: found on PATH or not, and logged (D241).
    denkeeper_server::media_info::probe::init().await;
    tokio::spawn(denkeeper_server::logs::database_log::write_events(
        pool.clone(),
        database_events,
    ));
    let clients = build_clients(config, tmdb);
    let registry = Arc::new(build_registry(
        pool,
        config,
        &clients,
        &folders,
        log_files.clone(),
        keys.full.expose().len(),
    ));
    resume_background_work(pool).await;
    let lifecycle = Lifecycle::new(stop.sender.clone());
    let state = AppState {
        health: Arc::new(database.clone()),
        ui: UiState::new(pool.clone()),
        api: ApiState {
            api_key: Arc::new(keys.full),
            limited_key: denkeeper_server::api::limited_key::LimitedKey::new(keys.limited),
            pool: pool.clone(),
            registry: registry.clone(),
            url_base: config.server.url_base.as_str().into(),
            tmdb: clients.tmdb,
            musicbrainz: clients.musicbrainz,
            releases: Arc::default(),
            log_files,
            lifecycle: lifecycle.clone(),
            folders,
        },
    };
    let services = Services::spawn(pool, &state, registry, stop);

    let served = async {
        let server = Server::bind(&config.server, state)
            .await
            .context("binding listeners")?;
        server.serve(stop.stopped()).await.context("serving")
    }
    .await;
    stop.stop();
    services.finish(served).await?;
    Ok(if lifecycle.restarting() {
        Ending::Restart
    } else {
        Ending::Stopped
    })
}

/// The metadata clients; each is `None` when it can't be set up, said in
/// the log.
struct Clients {
    tmdb: Option<Arc<TmdbClient>>,
    /// TheXEM for scene numbering (D77); without it, series simply have
    /// none.
    xem: Option<Arc<XemClient>>,
    /// MusicBrainz needs no key (D177); without it music is left
    /// unrefreshed, as TMDB's absence leaves the rest. A self-hosted
    /// mirror when configured (D191).
    musicbrainz: Option<Arc<MusicBrainzClient>>,
    /// Artist and album images; without it none are kept.
    covers: Option<Arc<CoverArtClient>>,
}

/// Sets up the clients beside TMDB's, and AcoustID with the user's key
/// (D177, 19k): without one files are identified by their tags and names
/// only.
fn build_clients(config: &Config, tmdb: Option<Arc<TmdbClient>>) -> Clients {
    let xem = match XemClient::new() {
        Ok(xem) => Some(Arc::new(xem)),
        Err(error) => {
            tracing::warn!(%error, "XEM: client not set up; no scene numbering");
            None
        }
    };
    let musicbrainz =
        match MusicBrainzClient::configured(config.metadata.musicbrainz_url.as_deref()) {
            Ok(client) => Some(Arc::new(client)),
            Err(error) => {
                tracing::warn!(%error, "MusicBrainz: client not set up; no music metadata");
                None
            }
        };
    if let Some(key) = config.metadata.acoustid_api_key.as_ref() {
        match denkeeper_metadata::acoustid::AcoustIdClient::new(key.expose()) {
            Ok(client) => {
                denkeeper_server::music_import::fingerprint::set_acoustid_client(Arc::new(client));
            }
            Err(error) => {
                tracing::warn!(%error, "AcoustID: client not set up; no fingerprinting");
            }
        }
    }
    let covers = match CoverArtClient::new(config.metadata.fanart_api_key.clone()) {
        Ok(client) => Some(Arc::new(client)),
        Err(error) => {
            tracing::warn!(%error, "music images: client not set up; none kept");
            None
        }
    };
    Clients {
        tmdb,
        xem,
        musicbrainz,
        covers,
    }
}

/// Every command the server runs: the built-in registry, then the ones
/// that need the log folder, the settings or the music clients.
fn build_registry(
    pool: &PgPool,
    config: &Config,
    clients: &Clients,
    folders: &Folders,
    log_files: Option<LogFiles>,
    api_key_length: usize,
) -> Registry {
    let mut registry = denkeeper_server::commands::registry(
        pool.clone(),
        clients.tmdb.clone(),
        clients.xem.clone(),
        folders.clone(),
    );
    denkeeper_server::commands::register_log_archive(&mut registry, log_files);
    denkeeper_server::commands::register_history_archive(
        &mut registry,
        pool.clone(),
        config.history.archive_after_days,
    );
    denkeeper_server::commands::register_health_check(&mut registry, pool.clone(), api_key_length);
    denkeeper_server::music_artists::register(
        &mut registry,
        pool.clone(),
        clients.musicbrainz.clone(),
        clients.covers.clone(),
        folders.clone(),
    );
    // The Lidarr import (D177).
    denkeeper_server::lidarr_import::lidarr_run::register(
        &mut registry,
        pool.clone(),
        clients.musicbrainz.clone(),
    );
    // The imports' libraries, added in the background (D194).
    denkeeper_server::import_job::library_job::register(
        &mut registry,
        pool.clone(),
        denkeeper_server::import_job::library_job::LibraryClients {
            tmdb: clients.tmdb.clone(),
            musicbrainz: clients.musicbrainz.clone(),
        },
    );
    // Music > Library Import (D198): album folders identified and the
    // confirmed albums added in the background.
    denkeeper_server::music_library_import::identify_job::register(
        &mut registry,
        pool.clone(),
        clients.musicbrainz.clone(),
    );
    denkeeper_server::music_library_import::add_job::register_with_covers(
        &mut registry,
        pool.clone(),
        clients.musicbrainz.clone(),
        clients.covers.clone(),
        folders.clone(),
    );
    // The music lists need MusicBrainz too (D177).
    denkeeper_server::commands::register_import_list_sync(
        &mut registry,
        pool.clone(),
        clients.tmdb.clone(),
        clients.musicbrainz.clone(),
        folders.clone(),
    );
    registry
}

/// Queues again the background work a stop interrupted: the imports'
/// libraries (D194) and the music library import's identifying and
/// adding (D198). A failure is only logged.
async fn resume_background_work(pool: &PgPool) {
    match denkeeper_server::import_job::library_job::resume(pool).await {
        Ok(0) => {}
        Ok(runs) => tracing::info!(runs, "imports: adding their libraries again"),
        Err(error) => tracing::warn!(%error, "imports: their libraries weren't resumed"),
    }
    match denkeeper_server::music_library_import::identify_job::resume(pool).await {
        Ok(0) => {}
        Ok(roots) => tracing::info!(roots, "music library import: identifying again"),
        Err(error) => tracing::warn!(%error, "music library import: identifying wasn't resumed"),
    }
    match denkeeper_server::music_library_import::add_job::resume(pool).await {
        Ok(false) => {}
        Ok(true) => tracing::info!("music library import: adding the confirmed artists again"),
        Err(error) => tracing::warn!(%error, "music library import: adding wasn't resumed"),
    }
}

/// The background services, each running until the stop switch flips.
struct Services {
    live_events: JoinHandle<()>,
    scheduler: JoinHandle<()>,
    notifications: JoinHandle<()>,
    /// The command worker; its end flips the switch, so a worker that
    /// fails stops the server.
    worker: JoinHandle<Result<(), denkeeper_db::sqlx::Error>>,
}

impl Services {
    /// Starts the UI's live updates, the scheduler, notification delivery
    /// and the command worker.
    fn spawn(pool: &PgPool, state: &AppState, registry: Arc<Registry>, stop: &StopSwitch) -> Self {
        let live_events = {
            let live = state.ui.live.clone();
            let pool = pool.clone();
            let stopped = stop.stopped();
            tokio::spawn(async move { live.listen(pool, stopped).await })
        };
        let scheduler = {
            let pool = pool.clone();
            let registry = registry.clone();
            let stopped = stop.stopped();
            tokio::spawn(
                async move { denkeeper_server::scheduler::run(pool, &registry, stopped).await },
            )
        };
        let notifications = {
            let pool = pool.clone();
            let stopped = stop.stopped();
            tokio::spawn(async move {
                denkeeper_server::notifications::delivery::run(pool, stopped).await
            })
        };
        let worker = Worker::new(pool.clone(), registry, WorkerOptions::default());
        let worker = {
            let stop_sender = stop.sender.clone();
            let stopped = stop.stopped();
            tokio::spawn(async move {
                let result = worker.run(stopped).await;
                let _ = stop_sender.send(true);
                result
            })
        };
        Self {
            live_events,
            scheduler,
            notifications,
            worker,
        }
    }

    /// Waits for every service after the switch flipped; `served` is how
    /// serving ended. The worker's failure is an error, after serving's;
    /// the others' crashes are only logged.
    async fn finish(self, served: anyhow::Result<()>) -> anyhow::Result<()> {
        let worked = self
            .worker
            .await
            .context("command worker crashed")?
            .context("command worker");
        if let Err(error) = self.live_events.await {
            tracing::warn!(%error, "live updates crashed");
        }
        if let Err(error) = self.scheduler.await {
            tracing::warn!(%error, "scheduler crashed");
        }
        if let Err(error) = self.notifications.await {
            tracing::warn!(%error, "notification delivery crashed");
        }
        served.and(worked)
    }
}

/// How [`run`] ended.
enum Ending {
    Stopped,
    /// `/system/restart` asked for it (D59).
    Restart,
    /// Dry run mode is chosen: serve from a sandboxed child that may
    /// write only here (D178).
    Supervise(WritableFolders),
}

/// Where a dry run's server may still write (D178): its log folder and
/// its Unix socket.
fn writable_folders(config: &Config, log_files: Option<&LogFiles>) -> WritableFolders {
    WritableFolders {
        log_folder: log_files.map(|files| files.directory.clone()),
        socket_path: config.server.socket_path.clone(),
    }
}

/// Starts this program again in this process, with the same arguments and
/// environment, as upstream starts a new one. Returns only on failure.
fn restart() -> std::io::Error {
    use std::os::unix::process::CommandExt;
    std::process::Command::new(dry_run_supervisor::own_program())
        .args(std::env::args_os().skip(1))
        .exec()
}

/// Resolves on SIGINT or SIGTERM (systemd's stop signal).
async fn shutdown_signal() {
    use tokio::signal::unix::{self, SignalKind};
    let mut terminate = match unix::signal(SignalKind::terminate()) {
        Ok(stream) => stream,
        Err(error) => {
            tracing::warn!(%error, "cannot listen for SIGTERM; only Ctrl-C will stop the server");
            let _ = tokio::signal::ctrl_c().await;
            return;
        }
    };
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = terminate.recv() => {}
    }
}

/// The log folder and today's file writer, when serving with a folder
/// configured. A folder that can't be made turns file logs off, said on
/// stderr (logging isn't up yet).
fn log_folder(
    config: &Config,
    mode: &Mode,
) -> Option<(LogFiles, tracing_appender::rolling::RollingFileAppender)> {
    use denkeeper_server::logs::log_files::{FILE_PREFIX, FILE_SUFFIX};

    if *mode != Mode::Serve {
        return None;
    }
    let directory = config.log.directory.clone()?;
    let appender = tracing_appender::rolling::Builder::new()
        .rotation(tracing_appender::rolling::Rotation::DAILY)
        .filename_prefix(FILE_PREFIX)
        .filename_suffix(FILE_SUFFIX)
        .build(&directory);
    match appender {
        Ok(appender) => Some((
            LogFiles::new(
                directory,
                config.log.file_retention_days,
                config.log.archive_level,
                config.log.zstd_command.clone(),
            ),
            appender,
        )),
        Err(error) => {
            eprintln!(
                "log files are off: cannot use {}: {error}",
                directory.display()
            );
            None
        }
    }
}

/// Creates the UI account at first start (upstream's `InitialUserService`).
/// A generated password is logged once, as upstream does: it is how the user
/// gets in.
async fn initial_user(pool: &denkeeper_db::sqlx::PgPool, config: &Config) -> anyhow::Result<()> {
    use denkeeper_server::credentials::InitialUser;

    let created = denkeeper_server::credentials::ensure_initial_user(
        pool,
        config.auth.initial_username.as_deref(),
        config.auth.initial_password.as_ref(),
    )
    .await
    .context("creating the web UI account")?;
    match created {
        InitialUser::Existing => {}
        InitialUser::Configured { username } => {
            tracing::info!(%username, "web UI: created the account with the configured password");
        }
        InitialUser::Generated { username, password } => {
            // On standard error only (the journal), never through tracing:
            // its log files and the database log reach the API, the log
            // pages and every backup.
            eprintln!(
                "Denkeeper: web UI account '{username}' created with the password: {}",
                password.expose()
            );
            tracing::warn!(
                "web UI: created the account '{username}' with a generated password, printed on standard error (the service's journal)"
            );
            tracing::warn!(
                "web UI: change it in Settings > General once signed in; `denkeeper --reset-password` makes a new one"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Result<Command, String> {
        parse_args(list.iter().map(|s| s.to_string()))
    }

    #[test]
    fn version_line_names_the_binary_and_version() {
        assert_eq!(
            version_line(),
            format!("Denkeeper {}", env!("CARGO_PKG_VERSION"))
        );
    }

    #[test]
    fn config_flag_forms_are_accepted() {
        for form in [
            &["--config", "/a.toml"][..],
            &["-c", "/a.toml"],
            &["--config=/a.toml"],
        ] {
            match args(form) {
                Ok(Command::Run { config, mode }) => {
                    assert_eq!(config, Some(PathBuf::from("/a.toml")));
                    assert_eq!(mode, Mode::Serve);
                }
                _ => panic!("{form:?} should parse"),
            }
        }
    }

    #[test]
    fn bad_arguments_are_errors() {
        assert!(
            args(&["--config"]).is_err(),
            "--config needs a path after it"
        );
        assert!(
            args(&["--port", "1"]).is_err(),
            "--port is no argument this program takes"
        );
        assert!(
            matches!(args(&["--help"]), Ok(Command::Help)),
            "--help asks for the help text"
        );
        assert!(
            matches!(args(&["-V"]), Ok(Command::Version)),
            "-V asks for the version"
        );
        assert!(
            matches!(
                args(&["--print-api-key"]),
                Ok(Command::Run {
                    mode: Mode::PrintApiKey,
                    ..
                })
            ),
            "--print-api-key is a run that prints the key"
        );
        assert!(
            matches!(
                args(&["--reset-password"]),
                Ok(Command::Run {
                    mode: Mode::ResetPassword,
                    ..
                })
            ),
            "--reset-password is a run that resets the password"
        );
        assert!(
            args(&["--import-sonarr"]).is_err(),
            "--import-sonarr needs a database path"
        );
        assert!(args(&["--dry-run"]).is_err(), "a dry run of nothing");
        assert!(
            args(&["--import-sonarr", "/a.db", "--print-api-key"]).is_err(),
            "an import and printing the key are two runs, not one"
        );
    }

    #[test]
    fn import_takes_its_options_in_any_order() {
        match args(&["--dry-run", "--import-sonarr", "/var/lib/sonarr/sonarr.db"]) {
            Ok(Command::Run {
                mode:
                    Mode::ImportSonarr {
                        database,
                        dry_run,
                        sqlite,
                    },
                ..
            }) => {
                assert_eq!(database, PathBuf::from("/var/lib/sonarr/sonarr.db"));
                assert!(
                    dry_run,
                    "--dry-run before or after the path makes the import a dry run"
                );
                assert_eq!(sqlite, "sqlite3");
            }
            _ => panic!("should parse"),
        }
        assert!(
            matches!(
                args(&["--import-sonarr", "/a.db", "--sqlite", "/opt/sqlite3"]),
                Ok(Command::Run { mode: Mode::ImportSonarr { dry_run: false, ref sqlite, .. }, .. })
                    if sqlite == "/opt/sqlite3"
            ),
            "--sqlite names the sqlite3 program the import runs"
        );
    }

    #[test]
    fn radarr_import_is_its_own_run() {
        assert!(
            matches!(
                args(&["--import-radarr", "/var/lib/radarr/radarr.db", "--dry-run"]),
                Ok(Command::Run { mode: Mode::ImportRadarr { dry_run: true, ref database, .. }, .. })
                    if database.as_path() == std::path::Path::new("/var/lib/radarr/radarr.db")
            ),
            "--import-radarr takes its database and --dry-run"
        );
        assert!(
            args(&["--import-radarr"]).is_err(),
            "--import-radarr needs a database path"
        );
        assert!(
            args(&["--import-radarr", "/a.db", "--import-sonarr", "/b.db"]).is_err(),
            "a run imports from one program, not two"
        );
        assert!(
            args(&["--import-radarr", "/a.db", "--reset-password"]).is_err(),
            "an import and a password reset are two runs, not one"
        );
    }

    #[test]
    fn lidarr_import_is_its_own_run() {
        assert!(
            matches!(
                args(&["--import-lidarr", "/var/lib/lidarr/lidarr.db", "--dry-run"]),
                Ok(Command::Run { mode: Mode::ImportLidarr { dry_run: true, ref database, .. }, .. })
                    if database.as_path() == std::path::Path::new("/var/lib/lidarr/lidarr.db")
            ),
            "--import-lidarr takes its database and --dry-run"
        );
        assert!(
            args(&["--import-lidarr"]).is_err(),
            "--import-lidarr needs a database path"
        );
        assert!(
            args(&["--import-lidarr", "/a.db", "--import-radarr", "/b.db"]).is_err(),
            "a run imports from one program, not two"
        );
        assert!(
            args(&["--import-lidarr", "/a.db", "--print-api-key"]).is_err(),
            "an import and printing the key are two runs, not one"
        );
    }
}
