//! [`MusicBrainzClient`]: MusicBrainz's web service v2, JSON, over HTTPS.
//! MusicBrainz asks every application for at most one request a second
//! and a User-Agent naming it with a contact; both are kept here for every
//! task sharing the client. A 503 (its answer to going too fast) and
//! network errors are retried a few times.

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use crate::musicbrainz::mb_models::{
    MbArtist, MbArtistSearch, MbReleaseBrowse, MbReleaseGroup, MbReleaseGroupBrowse,
    MbReleaseGroupSearch, MbSeries,
};
use crate::tmdb::tmdb_client::install_ring_provider;

pub const MUSICBRAINZ_API_BASE: &str = "https://musicbrainz.org/ws/2";

/// MusicBrainz's rule: one request a second per application.
const DEFAULT_SPACING: Duration = Duration::from_secs(1);
/// Retries after the first attempt, for 503s, other 5xx and network
/// errors.
const MAX_RETRIES: u32 = 3;
/// Longest `Retry-After` honoured; longer ones are capped.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);
/// The most a browse returns per page (MusicBrainz's limit).
pub const BROWSE_LIMIT: u32 = 100;

/// The application and its contact, as MusicBrainz asks: the project's
/// address, never the user's.
pub(crate) const USER_AGENT: &str = concat!(
    "Denkeeper/",
    env!("CARGO_PKG_VERSION"),
    " ( ",
    env!("CARGO_PKG_REPOSITORY"),
    " )"
);

/// Why a MusicBrainz request failed.
#[derive(Debug, thiserror::Error)]
pub enum MusicBrainzError {
    #[error("MusicBrainz has no {0}")]
    NotFound(String),
    #[error("MusicBrainz answered {status} for {path}: {message}")]
    Status {
        status: u16,
        path: String,
        message: String,
    },
    #[error("MusicBrainz request for {path} failed: {source}")]
    Request {
        path: String,
        source: reqwest::Error,
    },
    #[error("unexpected MusicBrainz response for {path}: {source}")]
    Decode {
        path: String,
        source: serde_json::Error,
    },
    #[error("could not set up the HTTP client: {0}")]
    Setup(reqwest::Error),
}

/// Whether `url`'s host is musicbrainz.org or one of its subdomains,
/// whose rate limit applies; an unreadable URL counts as one, to be safe.
fn is_musicbrainz_org(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .is_none_or(|host| host == "musicbrainz.org" || host.ends_with(".musicbrainz.org"))
}

/// A paced, retrying MusicBrainz client. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct MusicBrainzClient {
    http: reqwest::Client,
    base_url: String,
    spacing: Duration,
    /// When the next request may start.
    next_slot: Mutex<Instant>,
}

impl MusicBrainzClient {
    /// A client for MusicBrainz itself, one request a second.
    pub fn new() -> Result<Self, MusicBrainzError> {
        Self::with_base_url(MUSICBRAINZ_API_BASE.to_owned(), DEFAULT_SPACING)
    }

    /// A client for the configured web service (D191; Lidarr #5546): a
    /// self-hosted mirror at `base_url` (its `/ws/2`), asked without
    /// pacing since a mirror has no rate limit; MusicBrainz itself, one
    /// request a second, without one or when it names musicbrainz.org.
    pub fn configured(base_url: Option<&str>) -> Result<Self, MusicBrainzError> {
        match base_url.map(str::trim).filter(|url| !url.is_empty()) {
            Some(url) if !is_musicbrainz_org(url) => {
                Self::with_base_url(url.to_owned(), Duration::ZERO)
            }
            Some(url) => Self::with_base_url(url.to_owned(), DEFAULT_SPACING),
            None => Self::new(),
        }
    }

    /// A client for another base URL (tests use a local fake).
    pub fn with_base_url(base_url: String, spacing: Duration) -> Result<Self, MusicBrainzError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(MusicBrainzError::Setup)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            spacing,
            next_slot: Mutex::new(Instant::now()),
        })
    }

    /// An artist with what Lidarr shows of one: aliases, genres, its
    /// rating and links.
    pub async fn artist(&self, mbid: &str) -> Result<MbArtist, MusicBrainzError> {
        self.get(
            &format!("/artist/{}", id_segment(mbid)),
            &[("inc", "aliases+genres+ratings+url-rels")],
        )
        .await
    }

    /// One page of the release groups an artist is credited on, with
    /// their credits.
    pub async fn release_groups(
        &self,
        artist_mbid: &str,
        offset: u32,
    ) -> Result<MbReleaseGroupBrowse, MusicBrainzError> {
        let artist = id_segment(artist_mbid);
        let limit = BROWSE_LIMIT.to_string();
        let offset = offset.to_string();
        self.get(
            "/release-group",
            &[
                ("artist", &artist),
                ("inc", "artist-credits"),
                ("limit", &limit),
                ("offset", &offset),
            ],
        )
        .await
    }

    /// One page of a release group's releases with their media, tracks,
    /// track artists and labels. MusicBrainz cuts a page at 500 tracks,
    /// so the next offset is this one plus the releases returned.
    pub async fn releases(
        &self,
        release_group_mbid: &str,
        offset: u32,
    ) -> Result<MbReleaseBrowse, MusicBrainzError> {
        let group = id_segment(release_group_mbid);
        let limit = BROWSE_LIMIT.to_string();
        let offset = offset.to_string();
        self.get(
            "/release",
            &[
                ("release-group", &group),
                ("inc", "media+recordings+artist-credits+labels"),
                ("limit", &limit),
                ("offset", &offset),
            ],
        )
        .await
    }

    /// Artists matching a search, best first.
    pub async fn search_artists(&self, query: &str) -> Result<MbArtistSearch, MusicBrainzError> {
        self.get("/artist", &[("query", query), ("limit", "25")])
            .await
    }

    /// A release group with its credits.
    pub async fn release_group(&self, mbid: &str) -> Result<MbReleaseGroup, MusicBrainzError> {
        self.get(
            &format!("/release-group/{}", id_segment(mbid)),
            &[("inc", "artist-credits")],
        )
        .await
    }

    /// A series with the release groups in it (MusicBrainz Series lists).
    pub async fn series(&self, mbid: &str) -> Result<MbSeries, MusicBrainzError> {
        self.get(
            &format!("/series/{}", id_segment(mbid)),
            &[("inc", "release-group-rels")],
        )
        .await
    }

    /// Release groups matching a search, best first, with their credits.
    pub async fn search_release_groups(
        &self,
        query: &str,
    ) -> Result<MbReleaseGroupSearch, MusicBrainzError> {
        self.get("/release-group", &[("query", query), ("limit", "25")])
            .await
    }

    /// Waits for this request's slot, so requests start at most once per
    /// `spacing` across all tasks sharing the client.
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

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<T, MusicBrainzError> {
        let url = format!("{}{path}", self.base_url);
        let mut attempt = 0;
        loop {
            self.pace().await;
            let request = self.http.get(&url).query(query).query(&[("fmt", "json")]);
            let retry_in = match request.send().await {
                Err(error) if attempt < MAX_RETRIES => {
                    tracing::warn!(%path, %error, "MusicBrainz request failed; retrying");
                    backoff(attempt)
                }
                Err(source) => {
                    return Err(MusicBrainzError::Request {
                        path: path.to_owned(),
                        source,
                    });
                }
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        let bytes =
                            response
                                .bytes()
                                .await
                                .map_err(|source| MusicBrainzError::Request {
                                    path: path.to_owned(),
                                    source,
                                })?;
                        return serde_json::from_slice::<T>(&bytes).map_err(|source| {
                            MusicBrainzError::Decode {
                                path: path.to_owned(),
                                source,
                            }
                        });
                    }
                    if status.as_u16() == 404 {
                        return Err(MusicBrainzError::NotFound(path.to_owned()));
                    }
                    if !status.is_server_error() || attempt >= MAX_RETRIES {
                        let text = response.text().await.unwrap_or_default();
                        return Err(MusicBrainzError::Status {
                            status: status.as_u16(),
                            path: path.to_owned(),
                            message: error_message(&text),
                        });
                    }
                    let wait = retry_after(&response).unwrap_or_else(|| backoff(attempt));
                    tracing::warn!(%path, status = status.as_u16(), retry_in = ?wait, "MusicBrainz asked to retry");
                    wait
                }
            };
            tokio::time::sleep(retry_in).await;
            attempt += 1;
        }
    }
}

/// An MBID (or a user's text) reduced to hex digits and dashes, so it
/// stays one path segment.
fn id_segment(segment: &str) -> String {
    segment
        .chars()
        .filter(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect()
}

/// 1 s, 2 s, 4 s: slower than TMDB's, as MusicBrainz's limit is.
fn backoff(attempt: u32) -> Duration {
    Duration::from_secs(2_u64.pow(attempt))
}

/// `Retry-After` in seconds, capped.
fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let text = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    let seconds = text.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// MusicBrainz's `error` text, or the start of the body.
fn error_message(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|body| body.get("error")?.as_str().map(str::to_owned))
        .unwrap_or_else(|| text.chars().take(200).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_agent_names_the_application_and_its_address() {
        assert!(USER_AGENT.starts_with("Denkeeper/"));
        assert!(USER_AGENT.contains(" ( https://"), "{USER_AGENT}");
        assert!(USER_AGENT.ends_with(" )"));
    }

    /// A mirror is unpaced; MusicBrainz itself never is (D191).
    #[test]
    fn mirrors_are_unpaced_and_musicbrainz_org_is_not() {
        let spacing = |url: Option<&str>| MusicBrainzClient::configured(url).unwrap().spacing;
        assert_eq!(spacing(None), DEFAULT_SPACING);
        assert_eq!(spacing(Some(" ")), DEFAULT_SPACING);
        assert_eq!(spacing(Some("http://mirror.lan:5000/ws/2")), Duration::ZERO);
        assert_eq!(
            spacing(Some("https://beta.MusicBrainz.org/ws/2")),
            DEFAULT_SPACING
        );
        assert_eq!(
            spacing(Some("https://musicbrainz.org/ws/2/")),
            DEFAULT_SPACING
        );
        assert_eq!(spacing(Some("not a url")), DEFAULT_SPACING);
        let mirror = MusicBrainzClient::configured(Some("http://mirror.lan:5000/ws/2/")).unwrap();
        assert_eq!(mirror.base_url, "http://mirror.lan:5000/ws/2");
    }

    #[test]
    fn ids_stay_one_segment() {
        assert_eq!(
            id_segment("b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d/../x?y"),
            "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d"
        );
    }
}
