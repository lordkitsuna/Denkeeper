//! The HTTP client connections post with.

use std::time::Duration;

use crate::ConnectionError;

/// A client with upstream's 100 s request timeout and Denkeeper's user
/// agent, built once and shared (D181): the proxy is chosen per request,
/// so a settings change still applies.
pub(crate) fn client() -> Result<reqwest::Client, ConnectionError> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    if let Some(client) = CLIENT.get() {
        return Ok(client.clone());
    }
    install_ring_provider();
    let client = reqwest::Client::builder()
        .proxy(denkeeper_http::proxy())
        .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(100))
        // No idle connections kept: a static client outlives a runtime
        // (each test has its own), and a pooled connection is tied to the
        // one that opened it. What's shared is the built TLS setup.
        .pool_max_idle_per_host(0)
        .build()
        .map_err(|error| ConnectionError::Settings(error.to_string()))?;
    Ok(CLIENT.get_or_init(|| client).clone())
}

/// Same as denkeeper-download's: ring, deprecated for lacking post-quantum key
/// exchange, accepted (gotcha G3).
#[allow(
    deprecated,
    reason = "ring has no post-quantum key exchange; accepted, see G3"
)]
fn install_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// Upstream's `IsValidUrl`: absolute, well formed, no surrounding spaces.
pub(crate) fn is_valid_url(url: &str) -> bool {
    !url.trim().is_empty()
        && url.trim() == url
        && reqwest::Url::parse(url)
            .is_ok_and(|parsed| parsed.has_host() || parsed.scheme() == "file")
}

/// Turns a non-success answer into an error naming the status.
pub(crate) async fn check(response: reqwest::Response) -> Result<(), ConnectionError> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = response.text().await.unwrap_or_default();
    let body: String = body.chars().take(200).collect();
    Err(ConnectionError::Rejected(format!(
        "HTTP {}{}",
        status.as_u16(),
        if body.is_empty() {
            String::new()
        } else {
            format!(": {body}")
        }
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_must_be_absolute_and_untrimmed() {
        assert!(is_valid_url("https://discord.com/api/webhooks/1/abc"));
        assert!(is_valid_url("http://10.0.0.2:8080/hook"));
        assert!(!is_valid_url(""));
        assert!(!is_valid_url(" https://example.com"));
        assert!(!is_valid_url("example.com/hook"));
        assert!(!is_valid_url("/relative"));
    }
}
