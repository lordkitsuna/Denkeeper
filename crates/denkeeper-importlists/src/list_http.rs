//! The HTTP client lists are read with.

use std::time::Duration;

use crate::ImportListError;

/// A client with upstream's 100 s timeout and Denkeeper's user agent.
pub(crate) fn client(follow_redirects: bool) -> Result<reqwest::Client, ImportListError> {
    install_ring_provider();
    let policy = if follow_redirects {
        reqwest::redirect::Policy::limited(5)
    } else {
        reqwest::redirect::Policy::none()
    };
    reqwest::Client::builder()
        .proxy(denkeeper_http::proxy())
        .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(100))
        .redirect(policy)
        .build()
        .map_err(|error| ImportListError::Settings(error.to_string()))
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

/// The body of a successful answer; another status is an error.
pub(crate) async fn body(response: reqwest::Response) -> Result<String, ImportListError> {
    let status = response.status();
    if status.as_u16() >= 300 {
        return Err(ImportListError::Status {
            status: status.as_u16(),
            redirect: status.is_redirection(),
        });
    }
    Ok(response.text().await?)
}

/// Upstream's `ValidRootUrl`: not empty, a URL starting with `http`.
pub(crate) fn root_url_failures(
    property: &str,
    label: &str,
    value: &serde_json::Value,
) -> Vec<denkeeper_provider::SettingsFailure> {
    let url = value.as_str().unwrap_or_default();
    let mut failures = Vec::new();
    if url.trim().is_empty() {
        failures.push(denkeeper_provider::SettingsFailure::new(
            property,
            format!("'{label}' must not be empty."),
            value.clone(),
            "NotEmptyValidator",
        ));
    }
    let valid = url.to_ascii_lowercase().starts_with("http") && reqwest::Url::parse(url).is_ok();
    if !valid {
        failures.push(denkeeper_provider::SettingsFailure::new(
            property,
            "must be valid URL that starts with http(s)://".to_owned(),
            value.clone(),
            "PredicateValidator",
        ));
    }
    failures
}
