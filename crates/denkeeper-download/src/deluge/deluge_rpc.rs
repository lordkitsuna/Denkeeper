//! Deluge's web JSON RPC: logging in, connecting the web UI to its daemon,
//! calls and the response models used (upstream's `DelugeProxy`).
// Ported from Sonarr's DelugeProxy.cs (Copyright (c) Team Sonarr, GPLv3).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Mutex;

use crate::DownloadClientError;
use crate::SeedGoal;
use crate::deluge::deluge_settings::DelugeSettings;
use crate::transmission::install_ring_provider;

const UNABLE_TO_CONNECT: &str = "Unable to connect to Deluge, please check your settings";

/// The torrent fields upstream asks for (`RequiredProperties`).
const TORRENT_FIELDS: &[&str] = &[
    "hash",
    "name",
    "state",
    "progress",
    "eta",
    "message",
    "is_finished",
    "save_path",
    "total_size",
    "total_done",
    "time_added",
    "active_time",
    "ratio",
    "is_auto_managed",
    "stop_at_ratio",
    "remove_at_ratio",
    "stop_ratio",
];

/// Upstream's `DelugeTorrent`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct DelugeTorrent {
    pub hash: Option<String>,
    pub name: Option<String>,
    pub state: String,
    pub eta: f64,
    pub message: Option<String>,
    pub is_finished: bool,
    pub save_path: String,
    pub total_size: i64,
    pub total_done: i64,
    /// Unix seconds.
    pub time_added: f64,
    pub ratio: f64,
    pub is_auto_managed: bool,
    pub stop_at_ratio: bool,
    pub stop_ratio: f64,
}

/// Upstream's `DelugeTorrentStatus`.
pub(crate) mod torrent_state {
    pub const PAUSED: &str = "Paused";
    pub const QUEUED: &str = "Queued";
    pub const CHECKING: &str = "Checking";
    pub const ERROR: &str = "Error";
}

/// Upstream's `DelugeLabel`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct DelugeLabel {
    pub apply_move_completed: bool,
    pub move_completed: bool,
    pub move_completed_path: Option<String>,
}

#[derive(Deserialize)]
struct UpdateUi {
    #[serde(default)]
    torrents: Option<HashMap<String, DelugeTorrent>>,
}

#[derive(Deserialize)]
struct RpcError {
    #[serde(default)]
    message: String,
    #[serde(default)]
    code: i64,
}

#[derive(Deserialize)]
struct RpcResponse {
    #[serde(default)]
    result: Value,
    #[serde(default)]
    error: Option<RpcError>,
}

/// Why a call failed, before upstream's re-login: Deluge's error codes 1
/// and 2 (not logged in, no daemon) mean log in again.
enum CallError {
    Rpc { code: i64, message: String },
    Client(DownloadClientError),
}

/// One client's connection: the login cookie is kept and renewed when
/// Deluge says so (upstream caches it per URL and password).
pub(crate) struct DelugeRpc {
    http: reqwest::Client,
    url: String,
    password: String,
    cookie: Mutex<Option<String>>,
    next_id: AtomicU64,
}

impl DelugeRpc {
    pub(crate) fn new(settings: &DelugeSettings) -> Result<Self, DownloadClientError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            // Upstream's `RequestTimeout`.
            .timeout(Duration::from_secs(15))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        Ok(Self {
            http,
            url: json_url(settings),
            password: settings.password.clone().unwrap_or_default(),
            cookie: Mutex::new(None),
            next_id: AtomicU64::new(1),
        })
    }

    pub(crate) async fn methods(&self) -> Result<Vec<String>, DownloadClientError> {
        self.call("system.listMethods", json!([])).await
    }

    /// Upstream's `GetVersion`.
    pub(crate) async fn version(&self) -> Result<String, DownloadClientError> {
        let method = if self
            .methods()
            .await?
            .iter()
            .any(|method| method == "daemon.get_version")
        {
            "daemon.get_version"
        } else {
            "daemon.info"
        };
        self.call(method, json!([])).await
    }

    pub(crate) async fn config(&self) -> Result<HashMap<String, Value>, DownloadClientError> {
        self.call("core.get_config", json!([])).await
    }

    /// Every torrent, or those with `label`.
    pub(crate) async fn torrents(
        &self,
        label: Option<&str>,
    ) -> Result<Vec<DelugeTorrent>, DownloadClientError> {
        let filter = match label {
            Some(label) => json!({ "label": label }),
            None => json!({}),
        };
        let result: UpdateUi = self
            .call("web.update_ui", json!([TORRENT_FIELDS, filter]))
            .await?;
        Ok(result.torrents.unwrap_or_default().into_values().collect())
    }

    /// Upstream's add options: paused, never removed at ratio, the
    /// download and move-completed directories when set.
    fn add_options(settings: &DelugeSettings) -> Value {
        let mut options = json!({
            "add_paused": settings.add_paused,
            "remove_at_ratio": false,
        });
        if let Some(directory) = settings.download_directory() {
            options["download_location"] = json!(directory);
        }
        if let Some(directory) = settings.completed_directory() {
            options["move_completed_path"] = json!(directory);
            options["move_completed"] = json!(true);
        }
        options
    }

    pub(crate) async fn add_magnet(
        &self,
        magnet: &str,
        settings: &DelugeSettings,
    ) -> Result<Option<String>, DownloadClientError> {
        self.call(
            "core.add_torrent_magnet",
            json!([magnet, Self::add_options(settings)]),
        )
        .await
    }

    pub(crate) async fn add_file(
        &self,
        file_name: &str,
        base64: &str,
        settings: &DelugeSettings,
    ) -> Result<Option<String>, DownloadClientError> {
        self.call(
            "core.add_torrent_file",
            json!([file_name, base64, Self::add_options(settings)]),
        )
        .await
    }

    /// Upstream's `SetTorrentSeedingConfiguration`: a ratio goal only
    /// (Deluge has no seed time).
    pub(crate) async fn set_seeding(
        &self,
        hash: &str,
        goal: SeedGoal,
    ) -> Result<(), DownloadClientError> {
        let Some(ratio) = goal.ratio else {
            return Ok(());
        };
        let _: Value = self
            .call(
                "core.set_torrent_options",
                json!([[hash], { "stop_ratio": ratio, "stop_at_ratio": 1 }]),
            )
            .await?;
        Ok(())
    }

    pub(crate) async fn set_label(
        &self,
        hash: &str,
        label: &str,
    ) -> Result<(), DownloadClientError> {
        let _: Value = self.call("label.set_torrent", json!([hash, label])).await?;
        Ok(())
    }

    pub(crate) async fn labels(&self) -> Result<Vec<String>, DownloadClientError> {
        self.call("label.get_labels", json!([])).await
    }

    pub(crate) async fn add_label(&self, label: &str) -> Result<(), DownloadClientError> {
        let _: Value = self.call("label.add", json!([label])).await?;
        Ok(())
    }

    pub(crate) async fn label_options(
        &self,
        label: &str,
    ) -> Result<DelugeLabel, DownloadClientError> {
        self.call("label.get_options", json!([label])).await
    }

    pub(crate) async fn move_to_top(&self, hash: &str) -> Result<(), DownloadClientError> {
        let _: Value = self.call("core.queue_top", json!([[hash]])).await?;
        Ok(())
    }

    pub(crate) async fn remove(
        &self,
        hash: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        let _: Value = self
            .call("core.remove_torrent", json!([hash, delete_data]))
            .await?;
        Ok(())
    }

    /// Upstream's `ReconnectToDaemon`.
    pub(crate) async fn reconnect(&self) -> Result<(), DownloadClientError> {
        let _: Value = self.call("web.disconnect", json!([])).await?;
        self.connect_daemon().await
    }

    /// One call, logging in first when there's no cookie, and again once
    /// when Deluge answers with code 1 or 2 (upstream's `ProcessRequest`).
    async fn call<T: DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, DownloadClientError> {
        self.authenticate(false).await?;
        let result = match self.execute(method, &params).await {
            Ok(result) => result,
            Err(CallError::Rpc { code: 1 | 2, .. }) => {
                self.authenticate(true).await?;
                match self.execute(method, &params).await {
                    Ok(result) => result,
                    Err(CallError::Rpc { message, .. }) => {
                        return Err(DownloadClientError::Authentication(message));
                    }
                    Err(CallError::Client(error)) => return Err(error),
                }
            }
            Err(CallError::Rpc { message, code }) => {
                return Err(DownloadClientError::Failed(format!("{message} ({code})")));
            }
            Err(CallError::Client(error)) => return Err(error),
        };
        serde_json::from_value(result).map_err(|error| {
            DownloadClientError::Failed(format!("Unexpected response to {method}: {error}"))
        })
    }

    async fn execute(&self, method: &str, params: &Value) -> Result<Value, CallError> {
        let cookie = self.cookie.lock().await.clone();
        let response = self.post(method, params, cookie.as_deref()).await?;
        if response.status() == StatusCode::REQUEST_TIMEOUT {
            tracing::debug!(
                "Deluge timeout during request, daemon connection may have been broken"
            );
            return Err(CallError::Rpc {
                code: 2,
                message: "Deluge timed out".to_owned(),
            });
        }
        if !response.status().is_success() {
            return Err(CallError::Client(DownloadClientError::Failed(
                UNABLE_TO_CONNECT.to_owned(),
            )));
        }
        let parsed: RpcResponse = response.json().await.map_err(|_| {
            CallError::Client(DownloadClientError::Failed(
                "Unexpected response".to_owned(),
            ))
        })?;
        match parsed.error {
            Some(error) => Err(CallError::Rpc {
                code: error.code,
                message: error.message,
            }),
            None => Ok(parsed.result),
        }
    }

    async fn post(
        &self,
        method: &str,
        params: &Value,
        cookie: Option<&str>,
    ) -> Result<reqwest::Response, CallError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let mut request = self
            .http
            .post(&self.url)
            .header(reqwest::header::ACCEPT, "application/json")
            .json(&json!({ "method": method, "params": params, "id": id }));
        if let Some(cookie) = cookie {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
        request.send().await.map_err(|error| {
            tracing::debug!(%error, "Deluge request failed");
            CallError::Client(DownloadClientError::Unavailable(
                UNABLE_TO_CONNECT.to_owned(),
            ))
        })
    }

    /// Upstream's `AuthenticateClient`: `auth.login` with the password,
    /// keeping its cookie, then connecting the web UI to the daemon.
    async fn authenticate(&self, renew: bool) -> Result<(), DownloadClientError> {
        {
            let mut cookie = self.cookie.lock().await;
            if cookie.is_some() && !renew {
                return Ok(());
            }
            *cookie = None;
            let response = self
                .post("auth.login", &json!([self.password]), None)
                .await
                .map_err(|error| match error {
                    CallError::Client(error) => error,
                    CallError::Rpc { message, .. } => DownloadClientError::Failed(message),
                })?;
            let set_cookie: Vec<String> = response
                .headers()
                .get_all(reqwest::header::SET_COOKIE)
                .iter()
                .filter_map(|value| value.to_str().ok())
                .filter_map(|value| value.split(';').next())
                .map(str::to_owned)
                .collect();
            let parsed: Option<RpcResponse> = response.json().await.ok();
            if parsed.and_then(|parsed| parsed.result.as_bool()) != Some(true) {
                tracing::debug!("Deluge authentication failed");
                return Err(DownloadClientError::Authentication(
                    "Failed to authenticate with Deluge.".to_owned(),
                ));
            }
            tracing::debug!("Deluge authentication succeeded");
            *cookie = Some(set_cookie.join("; "));
        }
        self.connect_daemon().await
    }

    /// Upstream's `ConnectDaemon`: nothing when connected, else the host
    /// at 127.0.0.1.
    async fn connect_daemon(&self) -> Result<(), DownloadClientError> {
        let direct = |method: &'static str, params: Value| async move {
            self.execute(method, &params)
                .await
                .map_err(|error| match error {
                    CallError::Client(error) => error,
                    CallError::Rpc { message, code } => {
                        DownloadClientError::Failed(format!("{message} ({code})"))
                    }
                })
        };
        if direct("web.connected", json!([])).await?.as_bool() == Some(true) {
            return Ok(());
        }
        let hosts = direct("web.get_hosts", json!([])).await?;
        let local = hosts.as_array().and_then(|hosts| {
            hosts
                .iter()
                .find(|host| host.get(1).and_then(Value::as_str) == Some("127.0.0.1"))
        });
        if let Some(id) = local.and_then(|host| host.get(0)).cloned() {
            direct("web.connect", json!([id])).await?;
            return Ok(());
        }
        Err(DownloadClientError::Failed(
            "Failed to connect to Deluge daemon.".to_owned(),
        ))
    }
}

/// `http(s)://host:port/urlBase/json`, as upstream's `BuildBaseUrl` plus
/// `json`.
fn json_url(settings: &DelugeSettings) -> String {
    let scheme = if settings.use_ssl { "https" } else { "http" };
    let host = if settings.host.contains(':') && !settings.host.starts_with('[') {
        format!("[{}]", settings.host)
    } else {
        settings.host.clone()
    };
    let base = settings
        .url_base
        .as_deref()
        .unwrap_or_default()
        .trim_matches('/');
    if base.is_empty() {
        format!("{scheme}://{host}:{}/json", settings.port)
    } else {
        format!("{scheme}://{host}:{}/{base}/json", settings.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    #[test]
    fn json_url_follows_upstream() {
        let mut settings = DelugeSettings::from_stored(&Map::new()).expect("defaults");
        assert_eq!(json_url(&settings), "http://localhost:8112/json");
        settings.url_base = Some("/deluge/".to_owned());
        settings.use_ssl = true;
        assert_eq!(json_url(&settings), "https://localhost:8112/deluge/json");
    }
}
