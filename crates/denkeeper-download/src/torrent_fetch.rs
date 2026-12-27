//! [`fetch_torrent`]: a release's torrent file from its indexer (upstream's
//! `TorrentClientBase.DownloadFromWebUrl`).

use std::time::Duration;

use crate::DownloadSource;
use crate::FetchError;

/// How many redirects a torrent download may follow.
const MAX_REDIRECTS: usize = 5;

/// The largest torrent file kept (64 MiB): far over any real one, whose
/// piece hashes are 20 bytes a piece, and a bound on what an indexer can
/// make Denkeeper hold in memory.
const MAX_TORRENT_BYTES: usize = 64 * 1024 * 1024;

/// The client torrent downloads share, built once (D181): the proxy is
/// chosen per request, so a settings change still applies.
fn http_client() -> Result<reqwest::Client, String> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    crate::transmission::install_ring_provider();
    let client = reqwest::Client::builder()
        .proxy(denkeeper_http::proxy())
        .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        // No idle connections kept: a static client outlives a runtime
        // (each test has its own), and a pooled connection is tied to the
        // one that opened it. What's shared is the built TLS setup.
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Downloads `url`, following redirects by hand: one that leads to a magnet
/// link gives the magnet, as upstream. A 404 or 410 is
/// [`FetchError::Gone`]; the error text never holds the URL, which carries
/// the indexer's key.
pub async fn fetch_torrent(url: &str) -> Result<DownloadSource, FetchError> {
    let http = http_client().map_err(FetchError::Failed)?;
    let mut url = url.to_owned();
    for _ in 0..MAX_REDIRECTS {
        let response = http
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/x-bittorrent")
            .send()
            .await
            .map_err(|error| FetchError::Failed(error.without_url().to_string()))?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    FetchError::Failed(
                        "Remote website tried to redirect without providing a location.".to_owned(),
                    )
                })?;
            if location.starts_with("magnet:") {
                return Ok(DownloadSource::Magnet(location.to_owned()));
            }
            url = reqwest::Url::parse(&url)
                .and_then(|base| base.join(location))
                .map_err(|error| FetchError::Failed(error.to_string()))?
                .to_string();
            continue;
        }
        if !status.is_success() {
            let retry_after = response
                .headers()
                .get(reqwest::header::RETRY_AFTER)
                .and_then(|value| value.to_str().ok());
            return Err(FetchError::from_status(
                "torrent",
                status.as_u16(),
                retry_after,
            ));
        }
        let mut response = response;
        let mut bytes = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| FetchError::Failed(error.without_url().to_string()))?
        {
            if bytes.len() + chunk.len() > MAX_TORRENT_BYTES {
                return Err(FetchError::Failed(
                    "Downloading torrent failed: the file is too large".to_owned(),
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        return Ok(DownloadSource::TorrentFile(bytes));
    }
    Err(FetchError::Failed(
        "Downloading torrent failed: too many redirects".to_owned(),
    ))
}
