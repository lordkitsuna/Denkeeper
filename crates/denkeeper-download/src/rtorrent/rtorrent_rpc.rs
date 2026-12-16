//! rTorrent's XML-RPC calls (upstream's `RTorrentProxy`).
// Ported from Sonarr's RTorrentProxy.cs (Copyright (c) Team Sonarr, GPLv3).

use std::time::Duration;

use crate::DownloadClientError;
use crate::rtorrent::rtorrent_settings::{PRIORITY_NORMAL, RTorrentSettings};
use crate::rtorrent::xml_rpc::{self, Param, Response, XmlValue};
use crate::transmission::install_ring_provider;

const UNABLE_TO_CONNECT: &str = "Unable to connect to rTorrent, please check your settings";

/// The custom field keeping a torrent's seed goal (`ratio|minutes`); see
/// D81. Upstream looks the goal up in its grab history instead.
pub(crate) const SEED_GOAL_KEY: &str = "sonarr_rs_seed";

/// Upstream's `RTorrentTorrent`, plus the seed goal kept with it.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct RTorrentTorrent {
    pub name: String,
    pub hash: String,
    pub path: String,
    pub category: String,
    pub total_size: i64,
    pub remaining_size: i64,
    pub down_rate: i64,
    /// Thousandths, as rTorrent reports it.
    pub ratio: i64,
    pub is_active: bool,
    pub is_finished: bool,
    /// Unix seconds.
    pub finished_time: i64,
    pub seed_goal: String,
}

pub(crate) struct RTorrentRpc {
    http: reqwest::Client,
    url: String,
    username: Option<String>,
    password: Option<String>,
}

/// Upstream's `HttpUtility.UrlDecode` of the label (ruTorrent encodes it).
fn url_decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%'
            && let Some(hex) = bytes.get(index + 1..index + 3)
            && let Ok(byte) = u8::from_str_radix(&String::from_utf8_lossy(hex), 16)
        {
            out.push(byte);
            index += 3;
            continue;
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl RTorrentRpc {
    pub(crate) fn new(settings: &RTorrentSettings) -> Result<Self, DownloadClientError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        Ok(Self {
            http,
            url: rpc_url(settings),
            username: settings
                .username
                .clone()
                .filter(|name| !name.trim().is_empty()),
            password: settings.password.clone(),
        })
    }

    pub(crate) async fn version(&self) -> Result<String, DownloadClientError> {
        let value = self.call("system.client_version", Vec::new()).await?;
        Ok(value.as_str().unwrap_or("0.0.0").to_owned())
    }

    pub(crate) async fn torrents(&self) -> Result<Vec<RTorrentTorrent>, DownloadClientError> {
        let fields = [
            "d.name=",
            "d.hash=",
            "d.base_path=",
            "d.custom1=",
            "d.size_bytes=",
            "d.left_bytes=",
            "d.down.rate=",
            "d.ratio=",
            "d.is_open=",
            "d.is_active=",
            "d.complete=",
            "d.timestamp.finished=",
        ];
        let mut params = vec![Param::String(String::new()), Param::String(String::new())];
        params.extend(
            fields
                .iter()
                .map(|field| Param::String((*field).to_owned())),
        );
        params.push(Param::String(format!("d.custom={SEED_GOAL_KEY}")));
        let value = self.call("d.multicall2", params).await?;
        let XmlValue::Array(rows) = value else {
            return Ok(Vec::new());
        };
        Ok(rows
            .into_iter()
            .filter_map(|row| {
                let XmlValue::Array(data) = row else {
                    return None;
                };
                let text = |index: usize| {
                    data.get(index)
                        .and_then(XmlValue::as_str)
                        .unwrap_or_default()
                        .to_owned()
                };
                let number = |index: usize| data.get(index).and_then(XmlValue::as_i64).unwrap_or(0);
                Some(RTorrentTorrent {
                    name: text(0),
                    hash: text(1),
                    path: text(2),
                    category: url_decode(&text(3)),
                    total_size: number(4),
                    remaining_size: number(5),
                    down_rate: number(6),
                    ratio: number(7),
                    is_active: number(9) != 0,
                    is_finished: number(10) != 0,
                    finished_time: number(11),
                    seed_goal: text(12),
                })
            })
            .collect())
    }

    /// Upstream's `GetCommands`, plus the seed goal.
    fn commands(settings: &RTorrentSettings, priority: i64, seed_goal: Option<&str>) -> Vec<Param> {
        let mut commands = Vec::new();
        if let Some(label) = settings.category() {
            commands.push(Param::String(format!("d.custom1.set={label}")));
        }
        if priority != PRIORITY_NORMAL {
            commands.push(Param::String(format!("d.priority.set={priority}")));
        }
        if let Some(directory) = settings.directory() {
            commands.push(Param::String(format!("d.directory.set={directory}")));
        }
        if let Some(goal) = seed_goal {
            commands.push(Param::String(format!(
                "d.custom.set={SEED_GOAL_KEY},{goal}"
            )));
        }
        commands
    }

    /// `load.start` (`load.normal` when adding stopped) of a magnet or URL.
    pub(crate) async fn add_url(
        &self,
        url: &str,
        settings: &RTorrentSettings,
        priority: i64,
        seed_goal: Option<&str>,
    ) -> Result<(), DownloadClientError> {
        let mut params = vec![Param::String(String::new()), Param::String(url.to_owned())];
        params.extend(Self::commands(settings, priority, seed_goal));
        let method = if settings.add_stopped {
            "load.normal"
        } else {
            "load.start"
        };
        self.expect_zero(method, params, url).await
    }

    /// `load.raw_start` (`load.raw` when adding stopped) of a torrent file.
    pub(crate) async fn add_file(
        &self,
        file_name: &str,
        base64: &str,
        settings: &RTorrentSettings,
        priority: i64,
        seed_goal: Option<&str>,
    ) -> Result<(), DownloadClientError> {
        let mut params = vec![
            Param::String(String::new()),
            Param::Base64(base64.to_owned()),
        ];
        params.extend(Self::commands(settings, priority, seed_goal));
        let method = if settings.add_stopped {
            "load.raw"
        } else {
            "load.raw_start"
        };
        self.expect_zero(method, params, file_name).await
    }

    async fn expect_zero(
        &self,
        method: &str,
        params: Vec<Param>,
        what: &str,
    ) -> Result<(), DownloadClientError> {
        let value = self.call(method, params).await?;
        if value.as_i64() == Some(0) {
            Ok(())
        } else {
            Err(DownloadClientError::Failed(format!(
                "Could not add torrent: {what}."
            )))
        }
    }

    pub(crate) async fn set_label(
        &self,
        hash: &str,
        label: &str,
    ) -> Result<(), DownloadClientError> {
        let value = self
            .call(
                "d.custom1.set",
                vec![
                    Param::String(hash.to_owned()),
                    Param::String(label.to_owned()),
                ],
            )
            .await?;
        if value.as_str() == Some(label) {
            Ok(())
        } else {
            Err(DownloadClientError::Failed(format!(
                "Could not set label to {label} for torrent: {hash}."
            )))
        }
    }

    pub(crate) async fn push_unique_view(
        &self,
        hash: &str,
        view: &str,
    ) -> Result<(), DownloadClientError> {
        let value = self
            .call(
                "d.views.push_back_unique",
                vec![
                    Param::String(hash.to_owned()),
                    Param::String(view.to_owned()),
                ],
            )
            .await?;
        if value.as_i64() == Some(0) {
            Ok(())
        } else {
            Err(DownloadClientError::Failed(format!(
                "Could not push unique view {view} for torrent: {hash}."
            )))
        }
    }

    pub(crate) async fn remove(&self, hash: &str) -> Result<(), DownloadClientError> {
        let value = self
            .call("d.erase", vec![Param::String(hash.to_owned())])
            .await?;
        if value.as_i64() == Some(0) {
            Ok(())
        } else {
            Err(DownloadClientError::Failed(format!(
                "Could not remove torrent: {hash}."
            )))
        }
    }

    /// Upstream's `HasHashTorrent`: a name that isn't `<hash>.meta` (a
    /// magnet still resolving).
    pub(crate) async fn has_torrent(&self, hash: &str) -> bool {
        match self
            .call("d.name", vec![Param::String(hash.to_owned())])
            .await
        {
            Ok(value) => value
                .as_str()
                .is_some_and(|name| !name.trim().is_empty() && name != format!("{hash}.meta")),
            Err(_) => false,
        }
    }

    async fn call(
        &self,
        method: &str,
        params: Vec<Param>,
    ) -> Result<XmlValue, DownloadClientError> {
        let mut request = self
            .http
            .post(&self.url)
            .header(reqwest::header::CONTENT_TYPE, "text/xml")
            .body(xml_rpc::call(method, &params));
        if let Some(username) = &self.username {
            request = request.basic_auth(username, self.password.as_deref());
        }
        let response = request.send().await.map_err(|error| {
            tracing::debug!(%error, "rTorrent request failed");
            DownloadClientError::Unavailable(UNABLE_TO_CONNECT.to_owned())
        })?;
        let status = response.status();
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(DownloadClientError::Authentication(
                "Authentication failed for rTorrent".to_owned(),
            ));
        }
        if !status.is_success() {
            return Err(DownloadClientError::Failed(format!(
                "rTorrent answered {status}"
            )));
        }
        let text = response
            .text()
            .await
            .map_err(|_| DownloadClientError::Unavailable(UNABLE_TO_CONNECT.to_owned()))?;
        match xml_rpc::response(&text) {
            Some(Response::Value(value)) => Ok(value),
            Some(Response::Fault(code, message)) => Err(DownloadClientError::Failed(format!(
                "rTorrent returned error code {code}: {message}"
            ))),
            None => Err(DownloadClientError::Failed(
                "Unexpected response from rTorrent".to_owned(),
            )),
        }
    }
}

/// `http(s)://host:port/urlPath`, as upstream's `XmlRpcRequestBuilder`.
fn rpc_url(settings: &RTorrentSettings) -> String {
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
    format!("{scheme}://{host}:{}/{path}", settings.port)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Map;

    #[test]
    fn urls_and_labels() {
        let settings = RTorrentSettings::from_stored(&Map::new()).expect("defaults");
        assert_eq!(rpc_url(&settings), "http://localhost:8080/RPC2");
        assert_eq!(url_decode("tv%2Dsonarr+x"), "tv-sonarr x");
    }
}
