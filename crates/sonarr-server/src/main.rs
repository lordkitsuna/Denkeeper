//! sonarr-rs entry point.

use std::path::PathBuf;
use std::process::ExitCode;

use anyhow::Context;
use sonarr_server::config::Config;
use sonarr_server::server::Server;
use tracing_subscriber::EnvFilter;

const USAGE: &str = "\
Usage: sonarr-rs [--config <file>]

Options:
  -c, --config <file>  TOML config file (also SONARR_RS_CONFIG)
  -h, --help           Show this help
  -V, --version        Show the version

Environment overrides: SONARR_RS_SOCKET_PATH, SONARR_RS_SOCKET_MODE,
SONARR_RS_TCP_BIND, SONARR_RS_URL_BASE, SONARR_RS_TRUSTED_NETWORKS,
SONARR_RS_LOG_LEVEL (RUST_LOG, if set, wins over the log level).";

fn version_line() -> String {
    format!("sonarr-rs {}", env!("CARGO_PKG_VERSION"))
}

enum Command {
    Run { config: Option<PathBuf> },
    Help,
    Version,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Command, String> {
    let mut config = std::env::var_os("SONARR_RS_CONFIG")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from);
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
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
    Ok(Command::Run { config })
}

fn main() -> ExitCode {
    let config_path = match parse_args(std::env::args().skip(1)) {
        Ok(Command::Run { config }) => config,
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

    match run(config_path) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            // The subscriber may not exist yet (bad config), so print directly too.
            eprintln!("sonarr-rs: {error:#}");
            ExitCode::FAILURE
        }
    }
}

fn run(config_path: Option<PathBuf>) -> anyhow::Result<()> {
    let config = Config::load(config_path.as_deref()).context("loading configuration")?;

    let filter = EnvFilter::try_from_default_env()
        .or_else(|_| EnvFilter::try_new(&config.log.level))
        .context("invalid log level")?;
    tracing_subscriber::fmt().with_env_filter(filter).init();
    tracing::info!("{}", version_line());

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .context("starting the async runtime")?;
    runtime.block_on(async {
        let server = Server::bind(&config.server)
            .await
            .context("binding listeners")?;
        server.serve(shutdown_signal()).await.context("serving")
    })
}

/// Resolves on SIGINT or SIGTERM (systemd's stop signal).
async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut terminate = match signal(SignalKind::terminate()) {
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
            format!("sonarr-rs {}", env!("CARGO_PKG_VERSION"))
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
                Ok(Command::Run { config }) => assert_eq!(config, Some(PathBuf::from("/a.toml"))),
                _ => panic!("{form:?} should parse"),
            }
        }
    }

    #[test]
    fn bad_arguments_are_errors() {
        assert!(args(&["--config"]).is_err());
        assert!(args(&["--port", "1"]).is_err());
        assert!(matches!(args(&["--help"]), Ok(Command::Help)));
        assert!(matches!(args(&["-V"]), Ok(Command::Version)));
    }
}
