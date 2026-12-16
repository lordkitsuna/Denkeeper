//! Transmission's JSON RPC: the session-id handshake, requests and the
//! response models used (upstream's `TransmissionProxy`).

use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Mutex;

use crate::DownloadClientError;
use crate::SeedGoal;
use crate::transmission::transmission_settings::TransmissionSettings;

const SESSION_HEADER: &str = "X-Transmission-Session-Id";
const UNABLE_TO_CONNECT: &str = "Unable to connect to Transmission, please check your settings";

/// The torrent fields upstream asks for.
const TORRENT_FIELDS: &[&str] = &[
    "id",
    "hashString",
    "name",
    "downloadDir",
    "totalSize",
    "leftUntilDone",
    "isFinished",
    "eta",
    "status",
    "secondsDownloading",
    "secondsSeeding",
    "addedDate",
    "errorString",
    "uploadedEver",
    "downloadedEver",
    "seedRatioLimit",
    "seedRatioMode",
    "seedIdleLimit",
    "seedIdleMode",
    "fileCount",
    "file-count",
    "labels",
];

/// Upstream's `TransmissionTorrent`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct TransmissionTorrent {
    pub hash_string: String,
    pub name: String,
    pub download_dir: String,
    pub total_size: i64,
    pub left_until_done: i64,
    pub is_finished: bool,
    pub labels: Vec<String>,
    pub eta: i64,
    pub status: i64,
    pub seconds_seeding: i64,
    /// Unix seconds.
    pub added_date: i64,
    pub error_string: Option<String>,
    pub downloaded_ever: i64,
    pub uploaded_ever: i64,
    pub seed_ratio_limit: f64,
    pub seed_ratio_mode: i64,
    pub seed_idle_limit: i64,
    pub seed_idle_mode: i64,
}

/// Upstream's `TransmissionTorrentStatus`.
pub(crate) mod torrent_status {
    pub const STOPPED: i64 = 0;
    pub const CHECK_WAIT: i64 = 1;
    pub const CHECK: i64 = 2;
    pub const QUEUED: i64 = 3;
    pub const SEEDING_WAIT: i64 = 5;
    pub const SEEDING: i64 = 6;
}

/// Upstream's `TransmissionConfig` (`session-get`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct TransmissionConfig {
    pub version: String,
    #[serde(rename = "download-dir")]
    pub download_dir: String,
    #[serde(rename = "seedRatioLimit")]
    pub seed_ratio_limit: f64,
    #[serde(rename = "seedRatioLimited")]
    pub seed_ratio_limited: bool,
    #[serde(rename = "idle-seeding-limit-enabled")]
    pub idle_seeding_limit_enabled: bool,
    /// Where torrents sit while downloading, when it's on.
    #[serde(rename = "incomplete-dir")]
    pub incomplete_dir: Option<String>,
    #[serde(rename = "incomplete-dir-enabled")]
    pub incomplete_dir_enabled: bool,
}

#[derive(Deserialize)]
struct RpcResponse {
    result: String,
    #[serde(default)]
    arguments: Value,
}

/// One client's RPC connection. The session id is cached and renewed on a
/// 409, as upstream.
pub(crate) struct TransmissionRpc {
    http: reqwest::Client,
    url: String,
    username: Option<String>,
    password: Option<String>,
    session_id: Mutex<Option<String>>,
}

impl TransmissionRpc {
    pub(crate) fn new(settings: &TransmissionSettings) -> Result<Self, DownloadClientError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        Ok(Self {
            http,
            url: rpc_url(settings),
            username: settings.username.clone().filter(|name| !name.is_empty()),
            password: settings
                .password
                .clone()
                .filter(|password| !password.is_empty()),
            session_id: Mutex::new(None),
        })
    }

    pub(crate) async fn torrents(&self) -> Result<Vec<TransmissionTorrent>, DownloadClientError> {
        let arguments = self
            .call("torrent-get", Some(json!({ "fields": TORRENT_FIELDS })))
            .await?;
        let torrents = arguments.get("torrents").cloned().unwrap_or(json!([]));
        serde_json::from_value(torrents).map_err(|error| {
            DownloadClientError::Failed(format!("Unexpected torrent list: {error}"))
        })
    }

    pub(crate) async fn torrent(
        &self,
        hash: &str,
    ) -> Result<Option<TransmissionTorrent>, DownloadClientError> {
        let arguments = self
            .call(
                "torrent-get",
                Some(json!({ "fields": TORRENT_FIELDS, "ids": [hash] })),
            )
            .await?;
        let torrents = arguments.get("torrents").cloned().unwrap_or(json!([]));
        let mut torrents: Vec<TransmissionTorrent> =
            serde_json::from_value(torrents).map_err(|error| {
                DownloadClientError::Failed(format!("Unexpected torrent list: {error}"))
            })?;
        Ok(torrents.pop())
    }

    pub(crate) async fn config(&self) -> Result<TransmissionConfig, DownloadClientError> {
        let arguments = self.call("session-get", None).await?;
        serde_json::from_value(arguments)
            .map_err(|error| DownloadClientError::Failed(format!("Unexpected session: {error}")))
    }

    /// Adds a torrent from `source`, which is `{"filename": url}` or
    /// `{"metainfo": base64}`.
    pub(crate) async fn add(
        &self,
        mut source: serde_json::Map<String, Value>,
        directory: Option<&str>,
        settings: &TransmissionSettings,
    ) -> Result<(), DownloadClientError> {
        source.insert("paused".to_owned(), json!(settings.add_paused));
        if let Some(directory) = directory {
            source.insert("download-dir".to_owned(), json!(directory));
        }
        if let Some(category) = settings.category() {
            source.insert("labels".to_owned(), json!([category]));
        }
        self.call("torrent-add", Some(Value::Object(source)))
            .await?;
        Ok(())
    }

    pub(crate) async fn move_to_top(&self, hash: &str) -> Result<(), DownloadClientError> {
        self.call("queue-move-top", Some(json!({ "ids": [hash] })))
            .await?;
        Ok(())
    }

    /// Upstream's `SetTorrentSeedingConfiguration`: nothing to send when
    /// there is no goal.
    pub(crate) async fn set_seeding(
        &self,
        hash: &str,
        goal: SeedGoal,
    ) -> Result<(), DownloadClientError> {
        let mut arguments = serde_json::Map::new();
        if let Some(ratio) = goal.ratio {
            arguments.insert("seedRatioLimit".to_owned(), json!(ratio));
            arguments.insert("seedRatioMode".to_owned(), json!(1));
        }
        if let Some(minutes) = goal.idle_minutes {
            arguments.insert("seedIdleLimit".to_owned(), json!(minutes));
            arguments.insert("seedIdleMode".to_owned(), json!(1));
        }
        if arguments.is_empty() {
            return Ok(());
        }
        arguments.insert("ids".to_owned(), json!([hash]));
        self.call("torrent-set", Some(serde_json::Value::Object(arguments)))
            .await?;
        Ok(())
    }

    pub(crate) async fn remove(
        &self,
        hash: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        self.call(
            "torrent-remove",
            Some(json!({ "ids": [hash], "delete-local-data": delete_data })),
        )
        .await?;
        Ok(())
    }

    pub(crate) async fn set_labels(
        &self,
        hash: &str,
        labels: &[String],
    ) -> Result<(), DownloadClientError> {
        self.call(
            "torrent-set",
            Some(json!({ "ids": [hash], "labels": labels })),
        )
        .await?;
        Ok(())
    }

    /// One RPC call. Returns the response's `arguments`.
    async fn call(
        &self,
        method: &str,
        arguments: Option<Value>,
    ) -> Result<Value, DownloadClientError> {
        let mut body = json!({ "method": method });
        if let Some(arguments) = arguments {
            body["arguments"] = arguments;
        }
        let session_id = self.session_id(false).await?;
        let mut response = self.post(&body, &session_id).await?;
        if response.status() == StatusCode::CONFLICT {
            let session_id = self.session_id(true).await?;
            response = self.post(&body, &session_id).await?;
        } else if response.status() == StatusCode::UNAUTHORIZED {
            return Err(DownloadClientError::Authentication(
                "User authentication failed.".to_owned(),
            ));
        }
        let text = response.text().await.map_err(unavailable)?;
        let parsed: RpcResponse = serde_json::from_str(&text)
            .map_err(|_| DownloadClientError::Failed("Unexpected response".to_owned()))?;
        if parsed.result != "success" {
            return Err(DownloadClientError::Failed(parsed.result));
        }
        Ok(parsed.arguments)
    }

    async fn post(
        &self,
        body: &Value,
        session_id: &str,
    ) -> Result<reqwest::Response, DownloadClientError> {
        self.request()
            .header(SESSION_HEADER, session_id)
            .json(body)
            .send()
            .await
            .map_err(unavailable)
    }

    fn request(&self) -> reqwest::RequestBuilder {
        let request = self
            .http
            .post(&self.url)
            .header(reqwest::header::ACCEPT, "application/json");
        if self.username.is_some() || self.password.is_some() {
            request.basic_auth(
                self.username.as_deref().unwrap_or_default(),
                self.password.as_deref(),
            )
        } else {
            request
        }
    }

    /// The cached session id, or a new one from the 409 Transmission answers
    /// an empty request with (upstream's `AuthenticateClient`).
    async fn session_id(&self, renew: bool) -> Result<String, DownloadClientError> {
        let mut cached = self.session_id.lock().await;
        if let Some(id) = cached.as_ref().filter(|_| !renew) {
            return Ok(id.clone());
        }
        *cached = None;
        let response = self.request().send().await.map_err(unavailable)?;
        let status = response.status();
        let id = match status {
            StatusCode::CONFLICT => response
                .headers()
                .get(SESSION_HEADER)
                .and_then(|value| value.to_str().ok())
                .map(str::to_owned)
                .ok_or_else(|| {
                    DownloadClientError::Failed(
                        "Remote host did not return a Session Id.".to_owned(),
                    )
                })?,
            StatusCode::MOVED_PERMANENTLY => {
                let location = response
                    .headers()
                    .get(reqwest::header::LOCATION)
                    .and_then(|value| value.to_str().ok())
                    .unwrap_or_default();
                return Err(DownloadClientError::Failed(format!(
                    "Remote site redirected to {location}"
                )));
            }
            StatusCode::FORBIDDEN => {
                return Err(DownloadClientError::Failed(
                    "Failed to authenticate with Transmission. It may be necessary to add Denkeeper's IP address to RPC whitelist.".to_owned(),
                ));
            }
            _ => {
                return Err(DownloadClientError::Authentication(
                    "Failed to authenticate with Transmission.".to_owned(),
                ));
            }
        };
        tracing::debug!("Transmission authentication succeeded");
        *cached = Some(id.clone());
        Ok(id)
    }
}

/// Same as denkeeper-metadata's: ring, deprecated for lacking post-quantum key
/// exchange, accepted (gotcha G3).
#[allow(
    deprecated,
    reason = "ring has no post-quantum key exchange; accepted, see G3"
)]
pub(crate) fn install_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

fn unavailable(error: reqwest::Error) -> DownloadClientError {
    tracing::debug!(%error, "Transmission request failed");
    DownloadClientError::Unavailable(UNABLE_TO_CONNECT.to_owned())
}

/// `http(s)://host:port/urlBase/rpc`, as upstream's `BuildBaseUrl` plus `rpc`.
fn rpc_url(settings: &TransmissionSettings) -> String {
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
        format!("{scheme}://{host}:{}/rpc", settings.port)
    } else {
        format!("{scheme}://{host}:{}/{base}/rpc", settings.port)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    #[test]
    fn rpc_url_follows_upstream() {
        let mut settings = TransmissionSettings::from_stored(&Map::new()).expect("defaults");
        assert_eq!(
            rpc_url(&settings),
            "http://localhost:9091/transmission/rpc",
            "default"
        );
        settings.url_base = Some(String::new());
        settings.host = "::1".to_owned();
        settings.use_ssl = true;
        assert_eq!(
            rpc_url(&settings),
            "https://[::1]:9091/rpc",
            "ipv6, no base"
        );
    }
}
