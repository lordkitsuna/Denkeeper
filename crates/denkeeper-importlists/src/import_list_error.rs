//! [`ImportListError`]: why a list couldn't be read.

#[derive(Debug, thiserror::Error)]
pub enum ImportListError {
    #[error("{0}")]
    Settings(String),
    /// Without its URL: a list's key (Last.fm's `api_key`, Headphones'
    /// `apikey`) or a secret feed address would otherwise reach the logs
    /// (D181).
    #[error("{0}")]
    Http(reqwest::Error),
    /// The list answered with a status it shouldn't (upstream's
    /// `HttpException`).
    #[error("HTTP {status}")]
    Status { status: u16, redirect: bool },
    #[error("{0}")]
    Parse(String),
    /// The feed isn't one the list reads (upstream's
    /// `UnsupportedFeedException`).
    #[error("{0}")]
    Unsupported(String),
}

impl From<reqwest::Error> for ImportListError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.without_url())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn http_errors_leave_the_url_out() {
        let error = crate::list_http::client(false)
            .unwrap()
            .get("http://lists.invalid/?api_key=secret-key")
            .send()
            .await
            .unwrap_err();
        assert!(error.to_string().contains("secret-key"), "reqwest's own");
        let error = ImportListError::from(error);
        assert!(!error.to_string().contains("secret-key"), "{error}");
    }
}
