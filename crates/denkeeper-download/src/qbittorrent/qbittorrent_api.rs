//! qBittorrent's Web API v2: requests, the login cookie or API key, and
//! the response models used (upstream's `QBittorrentProxyV2`).

use std::collections::HashMap;
use std::time::Duration;

use reqwest::StatusCode;
use serde::Deserialize;
use tokio::sync::Mutex;

use crate::DownloadClientError;
use crate::qbittorrent::qbittorrent_settings::QBittorrentSettings;

const CHECK_SETTINGS: &str = "Failed to connect to qBittorrent, check your settings.";
const PLEASE_CHECK: &str = "Failed to connect to qBittorrent, please check your settings.";
const AUTH_FAILED: &str = "Failed to authenticate with qBittorrent.";

/// A `major.minor.patch` version, compared as numbers.
pub(crate) type ApiVersion = (u32, u32, u32);

/// `"2.11.2"` → `(2, 11, 2)`; missing parts are 0.
pub(crate) fn parse_api_version(text: &str) -> ApiVersion {
    let mut parts = text
        .trim()
        .split('.')
        .map(|part| part.trim().parse().unwrap_or(0));
    (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

/// Upstream's `QBittorrentTorrent` (`/torrents/info`).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub(crate) struct QBittorrentTorrent {
    pub hash: String,
    pub name: String,
    pub size: i64,
    pub progress: f64,
    /// Seconds; qBittorrent may send huge values, so a float.
    pub eta: f64,
    pub state: String,
    pub label: Option<String>,
    pub category: Option<String>,
    pub save_path: String,
    pub root_path: Option<String>,
    pub content_path: String,
    pub ratio: f64,
    /// -2 the global limit, -1 none.
    pub ratio_limit: f64,
    pub seeding_time: Option<i64>,
    pub seeding_time_limit: i64,
    pub inactive_seeding_time_limit: i64,
    /// Unix seconds.
    pub last_activity: i64,
    /// Unix seconds.
    pub added_on: i64,
}

impl Default for QBittorrentTorrent {
    fn default() -> Self {
        Self {
            hash: String::new(),
            name: String::new(),
            size: 0,
            progress: 0.0,
            eta: 0.0,
            state: String::new(),
            label: None,
            category: None,
            save_path: String::new(),
            root_path: None,
            content_path: String::new(),
            ratio: 0.0,
            ratio_limit: -2.0,
            seeding_time: None,
            seeding_time_limit: -2,
            inactive_seeding_time_limit: -2,
            last_activity: 0,
            added_on: 0,
        }
    }
}

/// Upstream's `QBittorrentTorrentProperties`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct QBittorrentProperties {
    pub save_path: String,
    pub seeding_time: i64,
}

/// Upstream's `QBittorrentPreferences` (`/app/preferences`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub(crate) struct QBittorrentPreferences {
    pub save_path: String,
    pub max_ratio_enabled: bool,
    pub max_ratio: f64,
    pub max_seeding_time_enabled: bool,
    /// Minutes.
    pub max_seeding_time: i64,
    pub max_inactive_seeding_time_enabled: bool,
    pub max_inactive_seeding_time: i64,
    /// 0 pause, 1 remove, 2 super seeding, 3 delete files.
    pub max_ratio_act: i64,
    pub queueing_enabled: bool,
    pub dht: bool,
    pub temp_path: Option<String>,
    pub temp_path_enabled: bool,
}

/// Upstream's `QBittorrentLabel` (`/torrents/categories`).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct QBittorrentCategory {
    pub save_path: Option<String>,
}

/// A request's body.
pub(crate) enum Body<'a> {
    None,
    Form(Vec<(&'a str, String)>),
    /// The form, then `torrents` as a file upload.
    Upload {
        form: Vec<(&'a str, String)>,
        file_name: &'a str,
        data: &'a [u8],
    },
}

/// One client's API connection. The login cookie is kept and renewed on a
/// 403, as upstream.
pub(crate) struct QBittorrentApi {
    http: reqwest::Client,
    base: String,
    api_key: Option<String>,
    username: Option<String>,
    password: Option<String>,
    cookie: Mutex<Option<String>>,
}

/// A request that failed, keeping the status when there was an answer (the
/// callers that tolerate a 404 or 409 need it).
#[derive(Debug)]
pub(crate) struct ApiFailure {
    pub status: Option<StatusCode>,
    pub error: DownloadClientError,
}

impl From<ApiFailure> for DownloadClientError {
    fn from(failure: ApiFailure) -> Self {
        failure.error
    }
}

fn failed(status: Option<StatusCode>, error: DownloadClientError) -> ApiFailure {
    ApiFailure { status, error }
}

impl QBittorrentApi {
    pub(crate) fn new(settings: &QBittorrentSettings) -> Result<Self, DownloadClientError> {
        crate::transmission::install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|error| DownloadClientError::Settings(error.to_string()))?;
        Ok(Self {
            http,
            base: base_url(settings),
            api_key: settings.api_key().map(str::to_owned),
            username: settings.username().map(str::to_owned),
            password: settings.password().map(str::to_owned),
            cookie: Mutex::new(None),
        })
    }

    fn build(
        &self,
        resource: &str,
        query: &[(&str, &str)],
        body: &Body<'_>,
    ) -> reqwest::RequestBuilder {
        let mut url = format!("{}{resource}", self.base);
        if !query.is_empty() {
            url.push('?');
            url.push_str(&form_encode(
                &query
                    .iter()
                    .map(|(key, value)| (*key, (*value).to_owned()))
                    .collect::<Vec<_>>(),
            ));
        }
        let mut request = match body {
            Body::None => self.http.get(url),
            _ => self.http.post(url),
        };
        request = match body {
            Body::None => request,
            Body::Form(form) => request
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(form_encode(form)),
            Body::Upload {
                form,
                file_name,
                data,
            } => {
                let (content_type, bytes) = multipart(form, file_name, data);
                request
                    .header(reqwest::header::CONTENT_TYPE, content_type)
                    .body(bytes)
            }
        };
        if let Some(key) = &self.api_key {
            request = request.bearer_auth(key);
        } else if self.username.is_some() || self.password.is_some() {
            request = request.basic_auth(
                self.username.as_deref().unwrap_or_default(),
                self.password.as_deref(),
            );
        }
        request
    }

    /// Upstream's `ProcessRequest`: the answer's text.
    pub(crate) async fn process(
        &self,
        resource: &str,
        query: &[(&str, &str)],
        body: Body<'_>,
    ) -> Result<String, ApiFailure> {
        if self.api_key.is_some() {
            let response = self
                .build(resource, query, &body)
                .send()
                .await
                .map_err(|error| failed(None, unavailable(&error, PLEASE_CHECK)))?;
            let status = response.status();
            if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
                return Err(failed(
                    Some(status),
                    DownloadClientError::Authentication(AUTH_FAILED.to_owned()),
                ));
            }
            return answer(response).await;
        }
        self.authenticate(false).await?;
        let mut response = self.send_with_cookie(resource, query, &body).await?;
        if response.status() == StatusCode::FORBIDDEN {
            tracing::debug!("qBittorrent wants a login");
            self.authenticate(true).await?;
            response = self.send_with_cookie(resource, query, &body).await?;
        }
        answer(response).await
    }

    async fn send_with_cookie(
        &self,
        resource: &str,
        query: &[(&str, &str)],
        body: &Body<'_>,
    ) -> Result<reqwest::Response, ApiFailure> {
        let mut request = self.build(resource, query, body);
        if let Some(cookie) = self.cookie.lock().await.clone() {
            request = request.header(reqwest::header::COOKIE, cookie);
        }
        request
            .send()
            .await
            .map_err(|error| failed(None, unavailable(&error, PLEASE_CHECK)))
    }

    /// Upstream's `AuthenticateClient`: logs in when there are credentials
    /// and no cookie yet (or `renew`).
    async fn authenticate(&self, renew: bool) -> Result<(), ApiFailure> {
        let (Some(username), Some(password)) = (&self.username, &self.password) else {
            if renew {
                return Err(failed(
                    Some(StatusCode::FORBIDDEN),
                    DownloadClientError::Authentication(AUTH_FAILED.to_owned()),
                ));
            }
            return Ok(());
        };
        let mut cookie = self.cookie.lock().await;
        if cookie.is_some() && !renew {
            return Ok(());
        }
        *cookie = None;
        let form = Body::Form(vec![
            ("username", username.clone()),
            ("password", password.clone()),
        ]);
        let response = self
            .build("/api/v2/auth/login", &[], &form)
            .send()
            .await
            .map_err(|error| failed(None, unavailable(&error, PLEASE_CHECK)))?;
        let status = response.status();
        if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
            return Err(failed(
                Some(status),
                DownloadClientError::Authentication(AUTH_FAILED.to_owned()),
            ));
        }
        if !status.is_success() {
            return Err(failed(
                Some(status),
                DownloadClientError::Failed(PLEASE_CHECK.to_owned()),
            ));
        }
        let set_cookie: Vec<String> = response
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|value| value.to_str().ok())
            .filter_map(|value| value.split(';').next())
            .map(str::to_owned)
            .collect();
        let text = response.text().await.unwrap_or_default();
        if !text.trim().is_empty() && text.trim() != "Ok." {
            // "Fails." on a bad login.
            return Err(failed(
                Some(status),
                DownloadClientError::Authentication(AUTH_FAILED.to_owned()),
            ));
        }
        tracing::debug!("qBittorrent authentication succeeded");
        *cookie = Some(set_cookie.join("; "));
        Ok(())
    }

    /// Upstream's `IsApiSupported`-free version check: the API version, by
    /// a request that also proves the connection.
    pub(crate) async fn api_version(&self) -> Result<ApiVersion, DownloadClientError> {
        let text = self
            .process("/api/v2/app/webapiVersion", &[], Body::None)
            .await?;
        Ok(parse_api_version(&text))
    }

    pub(crate) async fn preferences(&self) -> Result<QBittorrentPreferences, DownloadClientError> {
        let text = self
            .process("/api/v2/app/preferences", &[], Body::None)
            .await?;
        parse(&text, "preferences")
    }

    /// Torrents of `category` (every torrent without one).
    pub(crate) async fn torrents(
        &self,
        category: Option<&str>,
    ) -> Result<Vec<QBittorrentTorrent>, DownloadClientError> {
        let query: Vec<(&str, &str)> = category
            .map(|category| vec![("category", category)])
            .unwrap_or_default();
        let text = self
            .process("/api/v2/torrents/info", &query, Body::None)
            .await?;
        parse(&text, "torrent list")
    }

    /// Upstream's `IsTorrentLoaded`: the properties answer at all.
    pub(crate) async fn torrent_loaded(&self, hash: &str) -> bool {
        self.process("/api/v2/torrents/properties", &[("hash", hash)], Body::None)
            .await
            .is_ok()
    }

    pub(crate) async fn properties(
        &self,
        hash: &str,
    ) -> Result<QBittorrentProperties, DownloadClientError> {
        let text = self
            .process("/api/v2/torrents/properties", &[("hash", hash)], Body::None)
            .await?;
        parse(&text, "torrent properties")
    }

    pub(crate) async fn categories(
        &self,
    ) -> Result<HashMap<String, QBittorrentCategory>, DownloadClientError> {
        let text = self
            .process("/api/v2/torrents/categories", &[], Body::None)
            .await?;
        parse(&text, "categories")
    }

    pub(crate) async fn create_category(&self, category: &str) -> Result<(), DownloadClientError> {
        self.process(
            "/api/v2/torrents/createCategory",
            &[],
            Body::Form(vec![("category", category.to_owned())]),
        )
        .await?;
        Ok(())
    }

    /// `/torrents/add`; `Err` keeps a 409 (qBittorrent refused the release).
    pub(crate) async fn add(&self, body: Body<'_>) -> Result<(), ApiFailure> {
        let text = self.process("/api/v2/torrents/add", &[], body).await?;
        // Older versions answer nothing, so only "Fails." is a failure.
        if text.trim() == "Fails." {
            return Err(failed(
                None,
                DownloadClientError::Failed("Download client failed to add torrent".to_owned()),
            ));
        }
        Ok(())
    }

    /// A POST with `hashes` and more form fields.
    pub(crate) async fn post_hashes(
        &self,
        resource: &str,
        hash: &str,
        mut form: Vec<(&str, String)>,
    ) -> Result<(), ApiFailure> {
        form.insert(0, ("hashes", hash.to_owned()));
        self.process(resource, &[], Body::Form(form)).await?;
        Ok(())
    }
}

async fn answer(response: reqwest::Response) -> Result<String, ApiFailure> {
    let status = response.status();
    if !status.is_success() {
        return Err(failed(
            Some(status),
            DownloadClientError::Failed(format!("{CHECK_SETTINGS} ({status})")),
        ));
    }
    response
        .text()
        .await
        .map_err(|error| failed(Some(status), unavailable(&error, PLEASE_CHECK)))
}

fn parse<T: serde::de::DeserializeOwned>(text: &str, what: &str) -> Result<T, DownloadClientError> {
    serde_json::from_str(text)
        .map_err(|error| DownloadClientError::Failed(format!("Unexpected {what}: {error}")))
}

fn unavailable(error: &reqwest::Error, message: &str) -> DownloadClientError {
    tracing::debug!(%error, "qBittorrent request failed");
    DownloadClientError::Unavailable(message.to_owned())
}

/// `http(s)://host:port[/urlBase]`, as upstream's `HttpRequestBuilder`.
fn base_url(settings: &QBittorrentSettings) -> String {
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

/// `application/x-www-form-urlencoded`.
fn form_encode(form: &[(&str, String)]) -> String {
    form.iter()
        .map(|(key, value)| format!("{}={}", encode(key), encode(value)))
        .collect::<Vec<_>>()
        .join("&")
}

fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'*' => {
                out.push(char::from(byte));
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

/// A `multipart/form-data` body: the form fields, then the file as
/// `torrents`.
fn multipart(form: &[(&str, String)], file_name: &str, data: &[u8]) -> (String, Vec<u8>) {
    let boundary = "----denkeeper-boundary-7d3a9c";
    let mut body = Vec::with_capacity(data.len() + 512);
    for (key, value) in form {
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"{key}\"\r\n\r\n{value}\r\n"
            )
            .as_bytes(),
        );
    }
    let file_name = file_name.replace('"', "");
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"{file_name}\"\r\nContent-Type: application/x-bittorrent\r\n\r\n"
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
    fn versions_compare_as_numbers() {
        assert_eq!(parse_api_version("2.11.2"), (2, 11, 2));
        assert_eq!(parse_api_version("2.9"), (2, 9, 0));
        assert!(parse_api_version("2.11.0") > parse_api_version("2.9.2"));
    }

    #[test]
    fn forms_encode_as_browsers_do() {
        assert_eq!(
            form_encode(&[("urls", "magnet:?xt=urn:btih:ab&tr=x y".to_owned())]),
            "urls=magnet%3A%3Fxt%3Durn%3Abtih%3Aab%26tr%3Dx+y"
        );
    }
}
