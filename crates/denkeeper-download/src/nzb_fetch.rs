//! [`fetch_nzb`] and [`validate_nzb`]: a release's NZB from its indexer
//! (upstream's `UsenetClientBase.Download` and `NzbValidationService`).

use std::time::Duration;

use crate::FetchError;

/// Far above a season pack's NZB (tens of MB); an indexer sending more is
/// refused rather than read into memory whole (D263).
const MAX_NZB_BYTES: usize = 256 * 1024 * 1024;

/// Downloads `url` (redirects followed). A 404 or 410 is
/// [`FetchError::Gone`]; the error text never holds the URL, which carries
/// the indexer's key.
pub async fn fetch_nzb(url: &str) -> Result<Vec<u8>, FetchError> {
    let http = denkeeper_http::client_builder()
        .timeout(Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|error| FetchError::Failed(error.to_string()))?;
    let response = http
        .get(url)
        .send()
        .await
        .map_err(|error| FetchError::Failed(error.without_url().to_string()))?;
    let status = response.status();
    if !status.is_success() {
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok());
        return Err(FetchError::from_status("nzb", status.as_u16(), retry_after));
    }
    let mut response = response;
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| FetchError::Failed(error.without_url().to_string()))?
    {
        if bytes.len() + chunk.len() > MAX_NZB_BYTES {
            return Err(FetchError::Failed(
                "Downloading nzb failed: the file is too large".to_owned(),
            ));
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

/// Upstream's `NzbValidationService`: an `nzb` root with at least one
/// `file`; an indexer's `error` document is reported as such.
pub fn validate_nzb(file_name: &str, data: &[u8]) -> Result<(), String> {
    let text = String::from_utf8_lossy(data);
    let document = roxmltree::Document::parse(&text)
        .map_err(|_| format!("Invalid NZB: Unable to parse [{file_name}]"))?;
    let root = document.root_element();
    let name = root.tag_name().name();
    if name == "error"
        && let (Some(code), Some(description)) =
            (root.attribute("code"), root.attribute("description"))
    {
        return Err(format!(
            "Invalid NZB: Contains indexer error: {code} - {description}"
        ));
    }
    if name != "nzb" {
        return Err(format!(
            "Invalid NZB: Unexpected root element. Expected 'nzb' found '{name}' [{file_name}]"
        ));
    }
    if !root
        .children()
        .any(|child| child.is_element() && child.tag_name().name() == "file")
    {
        return Err(format!("Invalid NZB: No files [{file_name}]"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nzbs_validate_as_upstream() {
        let good = br#"<?xml version="1.0"?><nzb xmlns="http://www.newzbin.com/DTD/2003/nzb"><file subject="x"/></nzb>"#;
        assert_eq!(validate_nzb("a.nzb", good), Ok(()));
        assert_eq!(
            validate_nzb("a.nzb", b"<nzb></nzb>"),
            Err("Invalid NZB: No files [a.nzb]".to_owned())
        );
        assert_eq!(
            validate_nzb(
                "a.nzb",
                br#"<error code="100" description="Incorrect user credentials"/>"#
            ),
            Err("Invalid NZB: Contains indexer error: 100 - Incorrect user credentials".to_owned())
        );
        assert_eq!(
            validate_nzb("a.nzb", b"not xml"),
            Err("Invalid NZB: Unable to parse [a.nzb]".to_owned())
        );
    }
}
