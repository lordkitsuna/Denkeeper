//! [`AcoustIdClient`]: AcoustID's lookup service (D177, 19k), as Lidarr's
//! `FingerprintingService.Lookup` uses it: a batch of fingerprints in one
//! POST, the recording ids of results scoring over a threshold back for
//! each. Lidarr sends its own application key; Denkeeper sends the
//! user's (without one there are no lookups). At most three requests a
//! second (Lidarr's `WithRateLimit(0.334)`); "too many requests" is
//! retried after a second, three times.
// Ported from Lidarr's Parser/FingerprintingService.cs (Copyright (c)
// Team Lidarr, GPLv3).

use std::time::{Duration, Instant};

use serde::Deserialize;
use tokio::sync::Mutex;

pub const ACOUSTID_API_BASE: &str = "https://api.acoustid.org/v2";

/// Lidarr's spacing: one request every 0.334 s.
const DEFAULT_SPACING: Duration = Duration::from_millis(334);
/// Lidarr's retries on "too many requests" and invalid responses.
const MAX_RETRIES: u32 = 3;
/// AcoustID's `TooManyRequests` error code.
const TOO_MANY_REQUESTS: i64 = 14;

/// A file's fingerprint to look up (Lidarr's `AcoustId`).
#[derive(Debug, Clone, PartialEq)]
pub struct FingerprintQuery {
    /// Seconds.
    pub duration: f64,
    /// Chromaprint's compressed, base64 fingerprint.
    pub fingerprint: String,
}

/// Why a lookup failed. Never carries the key.
#[derive(Debug, thiserror::Error)]
pub enum AcoustIdError {
    #[error("AcoustID request failed: {0}")]
    Request(reqwest::Error),
    #[error("AcoustID answered HTTP {0}")]
    Http(u16),
    #[error("AcoustID error {code}: {message}")]
    Service { code: i64, message: String },
    #[error("unexpected AcoustID response: {0}")]
    Decode(serde_json::Error),
    #[error("could not set up the HTTP client: {0}")]
    Setup(reqwest::Error),
}

#[derive(Debug, Deserialize)]
struct LookupResponse {
    status: String,
    #[serde(default)]
    error: Option<LookupError>,
    #[serde(default)]
    fingerprints: Vec<FileResults>,
}

#[derive(Debug, Deserialize)]
struct LookupError {
    #[serde(default)]
    code: i64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Deserialize)]
struct FileResults {
    index: usize,
    #[serde(default)]
    results: Vec<LookupResult>,
}

#[derive(Debug, Deserialize)]
struct LookupResult {
    #[serde(default)]
    score: f64,
    #[serde(default)]
    recordings: Option<Vec<Recording>>,
}

#[derive(Debug, Deserialize)]
struct Recording {
    id: String,
}

/// A paced AcoustID client with the user's key. Cheap to share behind an
/// `Arc`.
pub struct AcoustIdClient {
    http: reqwest::Client,
    base_url: String,
    key: String,
    spacing: Duration,
    next_slot: Mutex<Instant>,
}

impl std::fmt::Debug for AcoustIdClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AcoustIdClient")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

/// `application/x-www-form-urlencoded`'s escaping.
fn form_escape(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                char::from(byte).to_string()
            }
            other => format!("%{other:02X}"),
        })
        .collect()
}

impl AcoustIdClient {
    /// A client for AcoustID itself with the user's `key`.
    ///
    /// # Errors
    /// The HTTP client couldn't be built.
    pub fn new(key: &str) -> Result<Self, AcoustIdError> {
        Self::with_base_url(ACOUSTID_API_BASE.to_owned(), key, DEFAULT_SPACING)
    }

    /// A client for another base URL (tests use a local fake).
    ///
    /// # Errors
    /// The HTTP client couldn't be built.
    pub fn with_base_url(
        base_url: String,
        key: &str,
        spacing: Duration,
    ) -> Result<Self, AcoustIdError> {
        let http = denkeeper_http::client_builder()
            // Its own User-Agent, with a contact, replaces the shared one.
            .user_agent(crate::musicbrainz::mb_client::USER_AGENT)
            .timeout(Duration::from_secs(5))
            .build()
            .map_err(AcoustIdError::Setup)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            key: key.to_owned(),
            spacing,
            next_slot: Mutex::new(Instant::now()),
        })
    }

    /// Lidarr's `GenerateRequest` body: the key, JSON with recording ids,
    /// a batch, each fingerprint with its whole seconds. Not gzipped, as
    /// Lidarr's is: AcoustID takes plain forms too.
    fn body(&self, prints: &[FingerprintQuery]) -> String {
        let mut body = format!(
            "client={}&format=json&meta=recordingids&batch=1",
            form_escape(&self.key)
        );
        for (index, print) in prints.iter().enumerate() {
            body.push_str(&format!(
                "&duration.{index}={:.0}&fingerprint.{index}={}",
                print.duration,
                form_escape(&print.fingerprint)
            ));
        }
        body
    }

    /// Lidarr's `Lookup`: for each of `prints`, in order, the distinct
    /// recording ids of the results scoring over `threshold`: `None`
    /// where AcoustID has no results at all, empty where none scores
    /// enough (which counts against every track in a match).
    ///
    /// # Errors
    /// AcoustID couldn't be reached, refused the request (a wrong key
    /// among others) or answered something else than its JSON.
    pub async fn lookup(
        &self,
        prints: &[FingerprintQuery],
        threshold: f64,
    ) -> Result<Vec<Option<Vec<String>>>, AcoustIdError> {
        let mut found = vec![None; prints.len()];
        if prints.is_empty() {
            return Ok(found);
        }
        let body = self.body(prints);
        let mut attempt = 0;
        let response = loop {
            self.pace().await;
            let sent = self
                .http
                .post(format!("{}/lookup", self.base_url))
                .header(
                    reqwest::header::CONTENT_TYPE,
                    "application/x-www-form-urlencoded",
                )
                .body(body.clone())
                .send()
                .await
                .map_err(|error| AcoustIdError::Request(error.without_url()))?;
            let status = sent.status();
            let bytes = sent
                .bytes()
                .await
                .map_err(|error| AcoustIdError::Request(error.without_url()))?;
            let parsed = serde_json::from_slice::<LookupResponse>(&bytes);
            match parsed {
                Ok(response) if response.status == "ok" && status.is_success() => break response,
                Ok(LookupResponse {
                    error: Some(error), ..
                }) => {
                    if error.code == TOO_MANY_REQUESTS && attempt < MAX_RETRIES {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        attempt += 1;
                        continue;
                    }
                    return Err(AcoustIdError::Service {
                        code: error.code,
                        message: error.message,
                    });
                }
                Ok(_) => return Err(AcoustIdError::Http(status.as_u16())),
                Err(_) if !status.is_success() => return Err(AcoustIdError::Http(status.as_u16())),
                Err(error) if attempt < MAX_RETRIES => {
                    tracing::warn!(%error, "AcoustID gave an invalid response; retrying");
                    attempt += 1;
                }
                Err(error) => return Err(AcoustIdError::Decode(error)),
            }
        };
        for file in response.fingerprints {
            let Some(slot) = found.get_mut(file.index) else {
                continue;
            };
            if file.results.is_empty() {
                continue;
            }
            let slot = slot.insert(Vec::new());
            for result in file
                .results
                .iter()
                .filter(|result| result.score > threshold)
            {
                for recording in result.recordings.iter().flatten() {
                    if !slot.contains(&recording.id) {
                        slot.push(recording.id.clone());
                    }
                }
            }
        }
        Ok(found)
    }

    /// Waits for this request's slot.
    async fn pace(&self) {
        let wait = {
            let mut next_slot = self.next_slot.lock().await;
            let now = Instant::now();
            let start = (*next_slot).max(now);
            *next_slot = start + self.spacing;
            start - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_body_is_lidarrs_with_the_users_key() {
        let client =
            AcoustIdClient::with_base_url("http://127.0.0.1:9".to_owned(), "k&y", Duration::ZERO)
                .unwrap();
        let body = client.body(&[
            FingerprintQuery {
                duration: 241.6,
                fingerprint: "AQAA-x_y".to_owned(),
            },
            FingerprintQuery {
                duration: 12.0,
                fingerprint: "AQAB".to_owned(),
            },
        ]);
        assert_eq!(
            body,
            "client=k%26y&format=json&meta=recordingids&batch=1\
             &duration.0=242&fingerprint.0=AQAA-x_y&duration.1=12&fingerprint.1=AQAB"
        );
        assert!(
            !format!("{client:?}").contains("k&y"),
            "the client's debug output hides the user's key"
        );
    }
}
