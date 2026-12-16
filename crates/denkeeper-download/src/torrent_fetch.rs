//! [`fetch_torrent`]: a release's torrent file from its indexer (upstream's
//! `TorrentClientBase.DownloadFromWebUrl`).

use std::time::Duration;

use crate::DownloadSource;

/// How many redirects a torrent download may follow.
const MAX_REDIRECTS: usize = 5;

/// Downloads `url`, following redirects by hand: one that leads to a magnet
/// link gives the magnet, as upstream. The error text never holds the URL,
/// which carries the indexer's key.
pub async fn fetch_torrent(url: &str) -> Result<DownloadSource, String> {
    crate::transmission::install_ring_provider();
    let http = reqwest::Client::builder()
        .proxy(denkeeper_http::proxy())
        .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())?;
    let mut url = url.to_owned();
    for _ in 0..MAX_REDIRECTS {
        let response = http
            .get(&url)
            .header(reqwest::header::ACCEPT, "application/x-bittorrent")
            .send()
            .await
            .map_err(|error| error.without_url().to_string())?;
        let status = response.status();
        if status.is_redirection() {
            let location = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .ok_or_else(|| {
                    "Remote website tried to redirect without providing a location.".to_owned()
                })?;
            if location.starts_with("magnet:") {
                return Ok(DownloadSource::Magnet(location.to_owned()));
            }
            url = reqwest::Url::parse(&url)
                .and_then(|base| base.join(location))
                .map_err(|error| error.to_string())?
                .to_string();
            continue;
        }
        if !status.is_success() {
            return Err(format!(
                "Downloading torrent failed: HTTP {}",
                status.as_u16()
            ));
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| error.without_url().to_string())?;
        return Ok(DownloadSource::TorrentFile(bytes.to_vec()));
    }
    Err("Downloading torrent failed: too many redirects".to_owned())
}
