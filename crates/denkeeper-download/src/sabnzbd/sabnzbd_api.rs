//! SABnzbd's JSON API: requests, errors and the response models used
//! (upstream's `SabnzbdProxy`).

use std::time::Duration;

use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::DownloadClientError;
use crate::sabnzbd::sabnzbd_settings::SabnzbdSettings;

/// Upstream's `SabnzbdQueue`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdQueue {
    /// Before SABnzbd 2.0; `fullstatus` has it since.
    pub my_home: Option<String>,
    pub paused: bool,
    pub slots: Vec<SabnzbdQueueItem>,
}

/// Upstream's `SabnzbdQueueItem`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdQueueItem {
    pub status: String,
    pub timeleft: String,
    #[serde(deserialize_with = "number")]
    pub mb: f64,
    #[serde(deserialize_with = "number")]
    pub mbleft: f64,
    pub filename: String,
    /// Upstream's `SabnzbdPriority` name (`Force`, `Normal`, ...).
    pub priority: String,
    pub cat: String,
    pub nzo_id: String,
}

/// Upstream's `SabnzbdHistory`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdHistory {
    pub slots: Vec<SabnzbdHistoryItem>,
}

/// Upstream's `SabnzbdHistoryItem`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdHistoryItem {
    pub fail_message: Option<String>,
    pub bytes: i64,
    pub category: String,
    pub storage: Option<String>,
    pub status: String,
    pub nzo_id: String,
    pub name: String,
}

/// Upstream's `SabnzbdConfig`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdConfig {
    pub misc: SabnzbdMisc,
    pub categories: Vec<SabnzbdCategory>,
    pub sorters: Vec<SabnzbdSorter>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdMisc {
    pub complete_dir: String,
    /// The incomplete folder.
    pub download_dir: String,
    #[serde(deserialize_with = "strings")]
    pub tv_categories: Vec<String>,
    #[serde(deserialize_with = "flag")]
    pub enable_tv_sorting: bool,
    #[serde(deserialize_with = "strings")]
    pub movie_categories: Vec<String>,
    #[serde(deserialize_with = "flag")]
    pub enable_movie_sorting: bool,
    #[serde(deserialize_with = "strings")]
    pub date_categories: Vec<String>,
    #[serde(deserialize_with = "flag")]
    pub enable_date_sorting: bool,
    #[serde(deserialize_with = "flag")]
    pub pre_check: bool,
    pub history_retention: Option<String>,
    pub history_retention_option: Option<String>,
    #[serde(deserialize_with = "number")]
    pub history_retention_number: f64,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdCategory {
    pub name: String,
    pub dir: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct SabnzbdSorter {
    #[serde(deserialize_with = "strings")]
    pub sort_cats: Vec<String>,
    #[serde(deserialize_with = "flag")]
    pub is_active: bool,
}

/// SABnzbd writes numbers as strings, and single-item lists as a string.
fn number<'de, D: Deserializer<'de>>(deserializer: D) -> Result<f64, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    })
}

fn flag<'de, D: Deserializer<'de>>(deserializer: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Bool(flag) => flag,
        Value::Number(number) => number.as_i64().is_some_and(|n| n != 0),
        Value::String(text) => matches!(text.trim(), "1" | "true" | "True"),
        _ => false,
    })
}

fn strings<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<String>, D::Error> {
    Ok(match Value::deserialize(deserializer)? {
        Value::Array(items) => items
            .into_iter()
            .filter_map(|item| item.as_str().map(str::to_owned))
            .collect(),
        Value::String(text) => vec![text],
        _ => Vec::new(),
    })
}

pub(crate) struct SabnzbdApi {
    http: reqwest::Client,
    base: String,
    auth: Vec<(&'static str, String)>,
}

impl SabnzbdApi {
    pub(crate) fn new(settings: &SabnzbdSettings) -> Result<Self, DownloadClientError> {
        let http = denkeeper_http::client_builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        let auth = match settings.api_key() {
            Some(key) => vec![("apikey", key.to_owned())],
            None => vec![
                ("ma_username", settings.username.clone().unwrap_or_default()),
                ("ma_password", settings.password.clone().unwrap_or_default()),
            ],
        };
        Ok(Self {
            http,
            base: base_url(settings),
            auth,
        })
    }

    /// Upstream's `GetBaseUrl` with a relative path (for info links).
    pub(crate) fn url(&self, relative: &str) -> String {
        format!("{}/{relative}", self.base)
    }

    fn query(&self, mode: &str, params: &[(&str, String)]) -> Vec<(String, String)> {
        let mut query = vec![("mode".to_owned(), mode.to_owned())];
        query.extend(
            params
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone())),
        );
        query.extend(
            self.auth
                .iter()
                .map(|(key, value)| ((*key).to_owned(), value.clone())),
        );
        query.push(("output".to_owned(), "json".to_owned()));
        query
    }

    /// One request; the answer's text once upstream's `CheckForError`
    /// passes.
    async fn call(
        &self,
        mode: &str,
        params: &[(&str, String)],
        upload: Option<(&str, &[u8])>,
    ) -> Result<String, DownloadClientError> {
        let url = format!(
            "{}/api?{}",
            self.base,
            encode_query(&self.query(mode, params))
        );
        let request = match upload {
            None => self.http.get(url),
            Some((file_name, data)) => {
                let (content_type, body) = multipart(file_name, data);
                self.http
                    .post(url)
                    .header(reqwest::header::CONTENT_TYPE, content_type)
                    .body(body)
            }
        };
        let response = request
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|error| {
                DownloadClientError::Unavailable(format!(
                    "Unable to connect to SABnzbd, {}",
                    error.without_url()
                ))
            })?;
        let status = response.status();
        let text = response.text().await.map_err(|error| {
            DownloadClientError::Unavailable(format!(
                "Unable to connect to SABnzbd, {}",
                error.without_url()
            ))
        })?;
        if !status.is_success() {
            return Err(DownloadClientError::Failed(format!(
                "Unable to connect to SABnzbd, HTTP {}",
                status.as_u16()
            )));
        }
        check_for_error(&text)?;
        Ok(text)
    }

    async fn json<T: serde::de::DeserializeOwned>(
        &self,
        mode: &str,
        params: &[(&str, String)],
        key: &str,
    ) -> Result<T, DownloadClientError> {
        let text = self.call(mode, params, None).await?;
        let value: Value = serde_json::from_str(&text)
            .map_err(|error| DownloadClientError::Failed(format!("Unexpected {mode}: {error}")))?;
        serde_json::from_value(value.get(key).cloned().unwrap_or(Value::Null))
            .map_err(|error| DownloadClientError::Failed(format!("Unexpected {mode}: {error}")))
    }

    /// `addfile`: the new download's ids.
    pub(crate) async fn add_file(
        &self,
        data: &[u8],
        file_name: &str,
        category: Option<&str>,
        priority: i64,
    ) -> Result<Vec<String>, DownloadClientError> {
        let params = [
            ("cat", category.unwrap_or_default().to_owned()),
            ("priority", priority.to_string()),
        ];
        let text = self
            .call("addfile", &params, Some((file_name, data)))
            .await?;
        Ok(serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| value.get("nzo_ids").cloned())
            .and_then(|ids| serde_json::from_value(ids).ok())
            .unwrap_or_default())
    }

    pub(crate) async fn version(&self) -> Result<Option<String>, DownloadClientError> {
        let text = self.call("version", &[], None).await?;
        Ok(serde_json::from_str::<Value>(&text)
            .ok()
            .and_then(|value| value.get("version")?.as_str().map(str::to_owned)))
    }

    pub(crate) async fn config(&self) -> Result<SabnzbdConfig, DownloadClientError> {
        self.json("get_config", &[], "config").await
    }

    /// `fullstatus`'s resolved complete folder (SABnzbd 2.0+).
    pub(crate) async fn complete_dir(&self) -> Result<String, DownloadClientError> {
        let status: Value = self
            .json(
                "fullstatus",
                &[("skip_dashboard", "1".to_owned())],
                "status",
            )
            .await?;
        Ok(status["completedir"]
            .as_str()
            .unwrap_or_default()
            .to_owned())
    }

    pub(crate) async fn queue(
        &self,
        limit: i64,
        category: Option<&str>,
    ) -> Result<SabnzbdQueue, DownloadClientError> {
        let mut params = vec![("start", "0".to_owned()), ("limit", limit.to_string())];
        if let Some(category) = category {
            params.push(("category", category.to_owned()));
        }
        self.json("queue", &params, "queue").await
    }

    pub(crate) async fn history(
        &self,
        limit: i64,
        category: Option<&str>,
    ) -> Result<SabnzbdHistory, DownloadClientError> {
        let mut params = vec![("start", "0".to_owned()), ("limit", limit.to_string())];
        if let Some(category) = category {
            params.push(("category", category.to_owned()));
        }
        self.json("history", &params, "history").await
    }

    pub(crate) async fn remove_from_queue(
        &self,
        id: &str,
        delete_data: bool,
    ) -> Result<(), DownloadClientError> {
        let params = [
            ("name", "delete".to_owned()),
            ("del_files", u8::from(delete_data).to_string()),
            ("value", id.to_owned()),
        ];
        self.call("queue", &params, None).await?;
        Ok(())
    }

    pub(crate) async fn remove_from_history(
        &self,
        id: &str,
        delete_data: bool,
        permanently: bool,
    ) -> Result<(), DownloadClientError> {
        let params = [
            ("name", "delete".to_owned()),
            ("del_files", u8::from(delete_data).to_string()),
            ("value", id.to_owned()),
            ("archive", u8::from(!permanently).to_string()),
        ];
        self.call("history", &params, None).await?;
        Ok(())
    }
}

/// Upstream's `CheckForError`: `{"status": false, "error": ...}` or a plain
/// `error: ...` answer.
fn check_for_error(text: &str) -> Result<(), DownloadClientError> {
    let failed = |error: &str| {
        let message = format!("Error response received from SABnzbd: {error}");
        if error.to_ascii_lowercase().contains("api key") {
            DownloadClientError::Authentication(message)
        } else {
            DownloadClientError::Failed(message)
        }
    };
    match serde_json::from_str::<Value>(text) {
        Ok(Value::Object(object)) => {
            let status_false = match object.get("status") {
                Some(Value::Bool(status)) => !status,
                Some(Value::String(status)) => status.eq_ignore_ascii_case("false"),
                _ => false,
            };
            if status_false {
                return Err(failed(
                    object
                        .get("error")
                        .and_then(Value::as_str)
                        .unwrap_or_default(),
                ));
            }
            Ok(())
        }
        Ok(_) => Ok(()),
        Err(_) => {
            let trimmed = text.trim();
            if trimmed
                .get(..5)
                .is_some_and(|start| start.eq_ignore_ascii_case("error"))
            {
                return Err(failed(&trimmed.replace("error: ", "")));
            }
            Ok(())
        }
    }
}

fn base_url(settings: &SabnzbdSettings) -> String {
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
        format!("{scheme}://{host}:{}", settings.port)
    } else {
        format!("{scheme}://{host}:{}/{base}", settings.port)
    }
}

fn encode_query(query: &[(String, String)]) -> String {
    query
        .iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(char::from(byte));
            }
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// The NZB as the `name` upload, as upstream's `AddFormUpload`.
fn multipart(file_name: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "----denkeeper-boundary-5b1e04";
    let file_name = file_name.replace('"', "");
    let mut body = Vec::with_capacity(data.len() + 256);
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"name\"; filename=\"{file_name}\"\r\nContent-Type: application/x-nzb\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_read_as_upstream() {
        assert!(
            check_for_error(r#"{"status": true}"#).is_ok(),
            "a true status is no error"
        );
        assert!(
            matches!(
                check_for_error(r#"{"status": false, "error": "API Key Incorrect"}"#),
                Err(DownloadClientError::Authentication(_))
            ),
            "a wrong API key is an authentication error"
        );
        assert!(
            matches!(
                check_for_error("error: Missing argument"),
                Err(DownloadClientError::Failed(message)) if message.ends_with("Missing argument")
            ),
            "a plain error line fails with its message"
        );
        assert!(check_for_error("ok").is_ok(), "a plain ok line is no error");
        assert!(check_for_error("éééé, not JSON").is_ok(), "no panic");
    }

    #[test]
    fn single_strings_are_lists() {
        let misc: SabnzbdMisc = serde_json::from_value(serde_json::json!({
            "date_categories": "tv", "enable_tv_sorting": 1, "history_retention_number": "7"
        }))
        .unwrap();
        assert_eq!(misc.date_categories, ["tv"]);
        assert!(misc.enable_tv_sorting, "a number reads as a flag");
        assert!(
            (misc.history_retention_number - 7.0).abs() < f64::EPSILON,
            "a string reads as a number: {}",
            misc.history_retention_number
        );
    }
}
