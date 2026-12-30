//! [`MusicBrainzClient`]: MusicBrainz's web service v2, JSON, over HTTPS.
//! MusicBrainz asks every application for at most one request a second
//! and a User-Agent naming it with a contact; both are kept here for every
//! task sharing the client. A 503 (its answer to going too fast) and
//! network errors are retried a few times.

use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use crate::musicbrainz::mb_models::{
    MbArtist, MbArtistSearch, MbRecordingReleases, MbRelease, MbReleaseBrowse, MbReleaseGroup,
    MbReleaseGroupBrowse, MbReleaseGroupSearch, MbSeries,
};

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

impl MusicBrainzError {
    /// Whether trying again later may succeed: MusicBrainz busy or down
    /// (a 5xx or 429, its retries spent) or the network failing; not a
    /// 4xx, a missing entity or an answer that can't be read.
    #[must_use]
    pub fn is_transient(&self) -> bool {
        match self {
            Self::Status { status, .. } => *status >= 500 || *status == 429,
            Self::Request { .. } => true,
            Self::NotFound(_) | Self::Decode { .. } | Self::Setup(_) => false,
        }
    }
}

/// Whether `url`'s host is musicbrainz.org or one of its subdomains,
/// whose rate limit applies, a fully qualified `musicbrainz.org.` too
/// (D192); an unreadable URL counts as one, to be safe.
fn is_musicbrainz_org(url: &str) -> bool {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_lowercase))
        .is_none_or(|host| {
            let host = host.trim_end_matches('.');
            host == "musicbrainz.org" || host.ends_with(".musicbrainz.org")
        })
}

/// Whose web service a client asks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Service {
    MusicBrainz,
    /// A self-hosted mirror (D191), asked without pacing: it follows no
    /// redirect to another host, which could be musicbrainz.org's rate
    /// limit, and its 404 is a removal only in MusicBrainz's own words
    /// (D192).
    Mirror,
}

/// A mirror's redirects: within its own host and port, at most 10, as
/// reqwest's default; to another host refused.
fn mirror_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let next = attempt.url();
        let same_host = attempt.previous().first().is_some_and(|first| {
            first.host_str() == next.host_str()
                && first.port_or_known_default() == next.port_or_known_default()
        });
        if !same_host {
            attempt.error("a MusicBrainz mirror's redirect to another host isn't followed")
        } else if attempt.previous().len() > 10 {
            attempt.stop()
        } else {
            attempt.follow()
        }
    })
}

/// Whether a 404's body is MusicBrainz's own answer for an unknown id,
/// `{"error": "Not Found", ...}`, not a proxy's or a half-loaded
/// mirror's page.
fn is_musicbrainz_not_found(text: &str) -> bool {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|body| body.get("error")?.as_str().map(str::to_owned))
        .is_some_and(|error| error.eq_ignore_ascii_case("not found"))
}

/// A paced, retrying MusicBrainz client. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct MusicBrainzClient {
    http: reqwest::Client,
    base_url: String,
    spacing: Duration,
    service: Service,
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
    /// Any URL not on musicbrainz.org is asked as a mirror.
    pub fn with_base_url(base_url: String, spacing: Duration) -> Result<Self, MusicBrainzError> {
        let service = if is_musicbrainz_org(&base_url) {
            Service::MusicBrainz
        } else {
            Service::Mirror
        };
        let redirects = match service {
            Service::MusicBrainz => reqwest::redirect::Policy::default(),
            Service::Mirror => mirror_redirects(),
        };
        let http = denkeeper_http::client_builder()
            // Its own User-Agent, with a contact, replaces the shared one.
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(30))
            .redirect(redirects)
            .build()
            .map_err(MusicBrainzError::Setup)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            spacing,
            service,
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

    /// One release by its id, with what a release group's browse gives of
    /// each (media, tracks, track artists, labels), its own credits and
    /// its release group with that group's credits: what a file tagged
    /// with a MusicBrainz Album Id (a release's, as Picard writes it) is
    /// compared with (D198).
    pub async fn release(&self, mbid: &str) -> Result<MbRelease, MusicBrainzError> {
        self.get(
            &format!("/release/{}", id_segment(mbid)),
            &[(
                "inc",
                "media+recordings+artist-credits+labels+release-groups",
            )],
        )
        .await
    }

    /// A recording with the releases it is on: what an AcoustID
    /// fingerprint's recording leads to (D198).
    pub async fn recording_releases(
        &self,
        mbid: &str,
    ) -> Result<MbRecordingReleases, MusicBrainzError> {
        self.get(
            &format!("/recording/{}", id_segment(mbid)),
            &[("inc", "releases")],
        )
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
                // A refused redirect fails the same way again.
                Err(error) if attempt < MAX_RETRIES && !error.is_redirect() => {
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
                        if self.service == Service::MusicBrainz {
                            return Err(MusicBrainzError::NotFound(path.to_owned()));
                        }
                        // A mirror's 404 (a partial dump, maintenance, a
                        // proxy) isn't MusicBrainz removing the item: a
                        // failed request, unless MusicBrainz's server
                        // answered it (D192).
                        let text = response.text().await.unwrap_or_default();
                        if is_musicbrainz_not_found(&text) {
                            return Err(MusicBrainzError::NotFound(path.to_owned()));
                        }
                        return Err(MusicBrainzError::Status {
                            status: 404,
                            path: path.to_owned(),
                            message: error_message(&text),
                        });
                    }
                    if !status.is_server_error() || attempt >= MAX_RETRIES {
                        let text = response.text().await.unwrap_or_default();
                        return Err(MusicBrainzError::Status {
                            status: status.as_u16(),
                            path: path.to_owned(),
                            message: error_message(&text),
                        });
                    }
                    let wait = retry_wait(retry_after(&response), attempt);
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

/// The wait before attempt `attempt + 1` after a 5xx: the backoff, or
/// longer when `Retry-After` asks for it. MusicBrainz's busy answers ask
/// for a second, which alone gave up within seconds of a spell lasting
/// minutes (D242).
fn retry_wait(asked: Option<Duration>, attempt: u32) -> Duration {
    asked.map_or_else(|| backoff(attempt), |asked| asked.max(backoff(attempt)))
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
    fn retry_after_lengthens_the_backoff_but_never_shortens_it() {
        let second = Some(Duration::from_secs(1));
        assert_eq!(retry_wait(second, 0), Duration::from_secs(1), "first wait");
        assert_eq!(
            retry_wait(second, 2),
            Duration::from_secs(4),
            "a busy MusicBrainz's 1 s doesn't cut the third wait short"
        );
        assert_eq!(
            retry_wait(Some(Duration::from_secs(20)), 1),
            Duration::from_secs(20),
            "a longer ask is honoured"
        );
        assert_eq!(retry_wait(None, 1), Duration::from_secs(2), "no ask");
    }

    #[test]
    fn the_user_agent_names_the_application_and_its_address() {
        assert!(
            USER_AGENT.starts_with("Denkeeper/"),
            "the user agent starts with the application's name: {USER_AGENT}"
        );
        assert!(USER_AGENT.contains(" ( https://"), "{USER_AGENT}");
        assert!(
            USER_AGENT.ends_with(" )"),
            "the user agent closes its address: {USER_AGENT}"
        );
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
        assert_eq!(
            spacing(Some("https://musicbrainz.org./ws/2")),
            DEFAULT_SPACING,
            "a fully qualified name is still musicbrainz.org (D192)"
        );
        assert_eq!(
            spacing(Some("https://beta.musicbrainz.org.:443/ws/2")),
            DEFAULT_SPACING
        );
        assert_eq!(
            spacing(Some("http://musicbrainz.org.lan/ws/2")),
            Duration::ZERO
        );
        let mirror = MusicBrainzClient::configured(Some("http://mirror.lan:5000/ws/2/")).unwrap();
        assert_eq!(mirror.base_url, "http://mirror.lan:5000/ws/2");
    }

    /// Only MusicBrainz's own not-found answer is a removal from a
    /// mirror (D192).
    #[test]
    fn a_mirrors_not_found_is_musicbrainzs_own() {
        let own = r#"{"error": "Not Found", "help": "For usage, please see the docs"}"#;
        assert!(
            is_musicbrainz_not_found(own),
            "MusicBrainz's own JSON error is a not found"
        );
        let page = "<html><body>404 Not Found</body></html>";
        assert!(
            !is_musicbrainz_not_found(page),
            "a mirror's HTML 404 page is not MusicBrainz's not found"
        );
        assert!(
            !is_musicbrainz_not_found(""),
            "an empty body is not MusicBrainz's not found"
        );
        assert!(
            !is_musicbrainz_not_found(r#"{"error": "slow down"}"#),
            "another JSON error is not a not found"
        );
        let service = |url: &str| {
            MusicBrainzClient::with_base_url(url.to_owned(), Duration::ZERO)
                .unwrap()
                .service
        };
        assert_eq!(service("http://127.0.0.1:5000/ws/2"), Service::Mirror);
        assert_eq!(service(MUSICBRAINZ_API_BASE), Service::MusicBrainz);
    }

    #[test]
    fn ids_stay_one_segment() {
        assert_eq!(
            id_segment("b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d/../x?y"),
            "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d"
        );
    }
}
