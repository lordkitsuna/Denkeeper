//! NZBGet's JSON-RPC and the models used (upstream's `NzbgetProxy`).

use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::DownloadClientError;
use crate::nzbget::nzbget_settings::NzbgetSettings;

/// A post-processing parameter (`drone` holds Denkeeper's id).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub(crate) struct NzbgetParameter {
    pub name: String,
    pub value: Value,
}

/// Upstream's `NzbgetQueueItem` (`listgroups`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub(crate) struct NzbgetQueueItem {
    #[serde(rename = "NZBID")]
    pub nzb_id: i64,
    #[serde(rename = "NZBName")]
    pub nzb_name: String,
    pub category: String,
    pub file_size_lo: u32,
    pub file_size_hi: u32,
    pub remaining_size_lo: u32,
    pub remaining_size_hi: u32,
    pub paused_size_lo: u32,
    pub paused_size_hi: u32,
    pub active_downloads: i64,
    pub parameters: Vec<NzbgetParameter>,
}

/// Upstream's `NzbgetHistoryItem`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub(crate) struct NzbgetHistoryItem {
    #[serde(rename = "ID")]
    pub id: i64,
    pub name: String,
    pub category: String,
    pub file_size_lo: u32,
    pub file_size_hi: u32,
    pub par_status: String,
    pub unpack_status: String,
    pub move_status: String,
    pub script_status: String,
    pub delete_status: String,
    pub mark_status: String,
    pub dest_dir: String,
    pub final_dir: String,
    pub parameters: Vec<NzbgetParameter>,
}

/// Upstream's `NzbgetGlobalStatus`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "PascalCase")]
pub(crate) struct NzbgetGlobalStatus {
    pub download_rate: i64,
    pub download_paused: bool,
}

#[derive(Deserialize)]
struct NameValue {
    #[serde(rename = "Name")]
    name: String,
    #[serde(rename = "Value")]
    value: String,
}

pub(crate) struct NzbgetRpc {
    http: reqwest::Client,
    base: String,
    username: Option<String>,
    password: Option<String>,
}

impl NzbgetRpc {
    pub(crate) fn new(settings: &NzbgetSettings) -> Result<Self, DownloadClientError> {
        crate::transmission::install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let scheme = if settings.use_ssl { "https" } else { "http" };
        let host = if settings.host.contains(':') && !settings.host.starts_with('[') {
            format!("[{}]", settings.host)
        } else {
            settings.host.clone()
        };
        let path = settings
            .url_base
            .as_deref()
            .unwrap_or_default()
            .trim_matches('/');
        let base = if path.is_empty() {
            format!("{scheme}://{host}:{}", settings.port)
        } else {
            format!("{scheme}://{host}:{}/{path}", settings.port)
        };
        Ok(Self {
            http,
            base,
            username: settings.username.clone(),
            password: settings.password.clone(),
        })
    }

    /// Upstream's `GetBaseUrl`.
    pub(crate) fn base_url(&self) -> &str {
        &self.base
    }

    /// One call; the response's `result`.
    async fn call(&self, method: &str, params: Value) -> Result<Value, DownloadClientError> {
        let body = json!({"jsonrpc": "2.0", "method": method, "params": params, "id": 1});
        let response = self
            .http
            .post(format!("{}/jsonrpc", self.base))
            .basic_auth(
                self.username.as_deref().unwrap_or_default(),
                self.password.as_deref(),
            )
            .json(&body)
            .send()
            .await
            .map_err(|error| {
                DownloadClientError::Unavailable(format!(
                    "Unable to connect to NzbGet. {}",
                    error.without_url()
                ))
            })?;
        let status = response.status();
        if status == StatusCode::UNAUTHORIZED {
            return Err(DownloadClientError::Authentication(
                "Authentication failed for NzbGet, please check your settings".to_owned(),
            ));
        }
        if !status.is_success() {
            return Err(DownloadClientError::Failed(format!(
                "Unable to connect to NzbGet. HTTP {}",
                status.as_u16()
            )));
        }
        let answer: Value = response.json().await.map_err(|error| {
            DownloadClientError::Failed(format!(
                "Unexpected answer from NzbGet: {}",
                error.without_url()
            ))
        })?;
        if let Some(error) = answer.get("error").filter(|error| !error.is_null()) {
            return Err(DownloadClientError::Failed(format!(
                "Error response received from nzbget: Name: {}, Code: {}, Message: {}",
                error["name"].as_str().unwrap_or_default(),
                error["code"],
                error["message"].as_str().unwrap_or_default()
            )));
        }
        Ok(answer.get("result").cloned().unwrap_or(Value::Null))
    }

    async fn parsed<T: serde::de::DeserializeOwned>(
        &self,
        method: &str,
        params: Value,
    ) -> Result<T, DownloadClientError> {
        serde_json::from_value(self.call(method, params).await?)
            .map_err(|error| DownloadClientError::Failed(format!("Unexpected {method}: {error}")))
    }

    pub(crate) async fn version(&self) -> Result<String, DownloadClientError> {
        self.parsed("version", json!([])).await
    }

    pub(crate) async fn status(&self) -> Result<NzbgetGlobalStatus, DownloadClientError> {
        self.parsed("status", json!([])).await
    }

    pub(crate) async fn queue(&self) -> Result<Vec<NzbgetQueueItem>, DownloadClientError> {
        self.parsed("listgroups", json!([])).await
    }

    pub(crate) async fn history(&self) -> Result<Vec<NzbgetHistoryItem>, DownloadClientError> {
        self.parsed("history", json!([])).await
    }

    pub(crate) async fn config(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, DownloadClientError> {
        let items: Vec<NameValue> = self.parsed("config", json!([])).await?;
        Ok(items
            .into_iter()
            .map(|item| (item.name, item.value))
            .collect())
    }

    /// `append` (NZBGet 16+): the NZB's id, which is above 0 on success.
    pub(crate) async fn append(
        &self,
        file_name: &str,
        content_base64: &str,
        category: &str,
        priority: i64,
        add_paused: bool,
        drone_id: &str,
    ) -> Result<i64, DownloadClientError> {
        self.parsed(
            "append",
            json!([
                file_name,
                content_base64,
                category,
                priority,
                false,
                add_paused,
                "",
                0,
                "all",
                ["drone", drone_id]
            ]),
        )
        .await
    }

    pub(crate) async fn edit_queue(
        &self,
        command: &str,
        id: i64,
    ) -> Result<bool, DownloadClientError> {
        self.parsed("editqueue", json!([command, 0, "", id])).await
    }
}
