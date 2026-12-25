//! [`TmdbClient`]: TMDB API v3 over HTTPS (rustls with ring, D7/D9).

use std::time::{Duration, Instant};

use denkeeper_db::Secret;
use serde::de::DeserializeOwned;
use tokio::sync::Mutex;

use crate::tmdb::models::{
    CollectionDetails, EpisodeGroup, FindResults, MovieDetails, MovieSearchResults, SearchResults,
    SeasonDetails, TvDetails,
};

pub const TMDB_API_BASE: &str = "https://api.themoviedb.org/3";
/// TMDB's image server; a size (`w342`, `original`) and the image's path
/// follow.
pub const TMDB_IMAGE_BASE: &str = "https://image.tmdb.org/t/p";
/// Images are a few hundred kB; anything far bigger isn't one.
const MAX_IMAGE_BYTES: usize = 32 * 1024 * 1024;

/// TMDB's documented limit "sits somewhere in the 40 requests per second
/// range" (developer.themoviedb.org/docs/rate-limiting, 2025); about 36 a
/// second stays just below it, and a 429 is still retried after its wait.
const DEFAULT_SPACING: Duration = Duration::from_millis(28);
/// Retries after the first attempt, for 429s, 5xx and network errors.
const MAX_RETRIES: u32 = 3;
/// Longest `Retry-After` honoured; longer ones are capped.
const MAX_RETRY_AFTER: Duration = Duration::from_secs(30);

/// Why a TMDB request failed. Never contains the API key: request errors are
/// stripped of their URL, which holds a v3 key.
#[derive(Debug, thiserror::Error)]
pub enum TmdbError {
    #[error("TMDB rejected the API key (check [metadata] tmdb_api_key)")]
    Unauthorized,
    #[error("TMDB has no {0}")]
    NotFound(String),
    #[error("TMDB answered {status} for {path}: {message}")]
    Status {
        status: u16,
        path: String,
        message: String,
    },
    #[error("TMDB request for {path} failed: {source}")]
    Request {
        path: String,
        source: reqwest::Error,
    },
    #[error("unexpected TMDB response for {path}: {source}")]
    Decode {
        path: String,
        source: serde_json::Error,
    },
    #[error("could not set up the HTTP client: {0}")]
    Setup(reqwest::Error),
}

/// How the key is sent: v4 read access tokens (JWTs, `eyJ…`) as a bearer token,
/// v3 keys as the `api_key` query parameter. TMDB gives users both.
#[derive(Debug, Clone)]
enum Credential {
    Bearer(Secret),
    ApiKey(Secret),
}

/// A paced, retrying TMDB client. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct TmdbClient {
    http: reqwest::Client,
    base_url: String,
    image_base: String,
    credential: Credential,
    spacing: Duration,
    /// When the next request may start.
    next_slot: Mutex<Instant>,
}

impl TmdbClient {
    /// A client for the real TMDB API.
    pub fn new(key: Secret) -> Result<Self, TmdbError> {
        Self::with_base_url(key, TMDB_API_BASE.to_owned(), DEFAULT_SPACING)
    }

    /// A client for another base URL (tests use a local fake TMDB).
    pub fn with_base_url(
        key: Secret,
        base_url: String,
        spacing: Duration,
    ) -> Result<Self, TmdbError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(TmdbError::Setup)?;
        let credential = if key.expose().starts_with("eyJ") {
            Credential::Bearer(key)
        } else {
            Credential::ApiKey(key)
        };
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            image_base: TMDB_IMAGE_BASE.to_owned(),
            credential,
            spacing,
            next_slot: Mutex::new(Instant::now()),
        })
    }

    /// Another image server (tests use the fake TMDB).
    #[must_use]
    pub fn with_image_base(mut self, image_base: String) -> Self {
        self.image_base = image_base.trim_end_matches('/').to_owned();
        self
    }

    /// One image at a TMDB size (`w185`, `w342`, `w780`, `original`).
    /// `path` is TMDB's (`/abc.jpg`); the key isn't sent, the image server
    /// doesn't need it. One attempt: a cover missed now is fetched at the
    /// next refresh.
    ///
    /// # Errors
    /// The request, a status other than success, or a body over 32 MiB.
    pub async fn image(&self, path: &str, size: &str) -> Result<Vec<u8>, TmdbError> {
        let shown = format!("image {size}{path}");
        if !path.starts_with('/') || path.contains("..") {
            return Err(TmdbError::NotFound(shown));
        }
        let url = format!("{}/{size}{path}", self.image_base);
        self.pace().await;
        let response = self
            .http
            .get(&url)
            .send()
            .await
            .map_err(|error| TmdbError::Request {
                path: shown.clone(),
                source: error.without_url(),
            })?;
        let status = response.status();
        if status.as_u16() == 404 {
            return Err(TmdbError::NotFound(shown));
        }
        if !status.is_success() {
            return Err(TmdbError::Status {
                status: status.as_u16(),
                path: shown,
                message: String::new(),
            });
        }
        let bytes = response.bytes().await.map_err(|error| TmdbError::Request {
            path: shown.clone(),
            source: error.without_url(),
        })?;
        if bytes.len() > MAX_IMAGE_BYTES {
            return Err(TmdbError::Status {
                status: status.as_u16(),
                path: shown,
                message: "image too large".to_owned(),
            });
        }
        Ok(bytes.to_vec())
    }

    /// Series details with external ids, the list of episode groups and
    /// the cast across seasons.
    pub async fn tv_details(&self, tv_id: i64) -> Result<TvDetails, TmdbError> {
        self.get(
            &format!("/tv/{tv_id}"),
            &[(
                "append_to_response",
                "external_ids,episode_groups,aggregate_credits",
            )],
        )
        .await
    }

    pub async fn season(&self, tv_id: i64, season_number: i32) -> Result<SeasonDetails, TmdbError> {
        self.get(&format!("/tv/{tv_id}/season/{season_number}"), &[])
            .await
    }

    pub async fn episode_group(&self, group_id: &str) -> Result<EpisodeGroup, TmdbError> {
        self.get(&format!("/tv/episode_group/{group_id}"), &[])
            .await
    }

    pub async fn search_tv(&self, query: &str, page: u32) -> Result<SearchResults, TmdbError> {
        let page = page.to_string();
        self.get("/search/tv", &[("query", query), ("page", &page)])
            .await
    }

    /// A movie with its alternative titles, release dates per country,
    /// videos and keywords (D99).
    pub async fn movie_details(&self, movie_id: i64) -> Result<MovieDetails, TmdbError> {
        self.get(
            &format!("/movie/{movie_id}"),
            &[(
                "append_to_response",
                "alternative_titles,release_dates,videos,keywords,translations,credits",
            )],
        )
        .await
    }

    /// A collection and its movies (D157).
    pub async fn collection_details(
        &self,
        collection_id: i64,
    ) -> Result<CollectionDetails, TmdbError> {
        self.get(&format!("/collection/{collection_id}"), &[]).await
    }

    /// The first page of TMDB's movies trending this week (D162).
    pub async fn trending_movies(&self) -> Result<MovieSearchResults, TmdbError> {
        self.get("/trending/movie/week", &[]).await
    }

    /// The first page of TMDB's popular movies (D162).
    pub async fn popular_movies(&self) -> Result<MovieSearchResults, TmdbError> {
        self.get("/movie/popular", &[]).await
    }

    /// Any of TMDB's `/3` resources as plain JSON: the TMDb import lists'
    /// requests (D165), which their crate describes.
    ///
    /// # Errors
    /// As every request: TMDB's refusal, the network, the answer.
    pub async fn get_json(
        &self,
        path: &str,
        query: &[(&str, &str)],
    ) -> Result<serde_json::Value, TmdbError> {
        self.get(path, query).await
    }

    /// The first page of movies matching `query`, of `year` when given.
    pub async fn search_movie(
        &self,
        query: &str,
        year: Option<i32>,
    ) -> Result<MovieSearchResults, TmdbError> {
        match year {
            Some(year) => {
                let year = year.to_string();
                self.get("/search/movie", &[("query", query), ("year", &year)])
                    .await
            }
            None => self.get("/search/movie", &[("query", query)]).await,
        }
    }

    /// Series known to TMDB under another provider's id; `source` is TMDB's
    /// `external_source` (`tvdb_id`, `imdb_id`).
    pub async fn find(&self, external_id: &str, source: &str) -> Result<FindResults, TmdbError> {
        let path = format!("/find/{}", id_segment(external_id));
        self.get(&path, &[("external_source", source)]).await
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
    ) -> Result<T, TmdbError> {
        let url = format!("{}{path}", self.base_url);
        let mut attempt = 0;
        loop {
            self.pace().await;
            let mut request = self.http.get(&url).query(query);
            request = match &self.credential {
                Credential::Bearer(token) => request.bearer_auth(token.expose()),
                Credential::ApiKey(key) => request.query(&[("api_key", key.expose())]),
            };
            let retry_in = match request.send().await {
                Err(error) if attempt < MAX_RETRIES => {
                    tracing::warn!(%path, error = %error.without_url(), "TMDB request failed; retrying");
                    backoff(attempt)
                }
                Err(error) => {
                    return Err(TmdbError::Request {
                        path: path.to_owned(),
                        source: error.without_url(),
                    });
                }
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        let bytes = response.bytes().await.map_err(|error| TmdbError::Request {
                            path: path.to_owned(),
                            source: error.without_url(),
                        })?;
                        return serde_json::from_slice::<T>(&bytes).map_err(|source| {
                            TmdbError::Decode {
                                path: path.to_owned(),
                                source,
                            }
                        });
                    }
                    if status.as_u16() == 401 {
                        return Err(TmdbError::Unauthorized);
                    }
                    if status.as_u16() == 404 {
                        return Err(TmdbError::NotFound(path.to_owned()));
                    }
                    let retryable = status.as_u16() == 429 || status.is_server_error();
                    if !retryable || attempt >= MAX_RETRIES {
                        let message = status_message(response).await;
                        return Err(TmdbError::Status {
                            status: status.as_u16(),
                            path: path.to_owned(),
                            message,
                        });
                    }
                    let wait = retry_after(&response).unwrap_or_else(|| backoff(attempt));
                    tracing::warn!(%path, status = status.as_u16(), retry_in = ?wait, "TMDB asked to retry");
                    wait
                }
            };
            tokio::time::sleep(retry_in).await;
            attempt += 1;
        }
    }
}

/// reqwest is built without a crypto provider (its default pulls in aws-lc-rs,
/// a C library); ring is what the rest of the stack uses (D9). rustls deprecated
/// ring's provider because it has no post-quantum key exchange; accepted for now
/// (gotcha G3). Installing fails harmlessly when a provider is already set.
#[allow(
    deprecated,
    reason = "ring has no post-quantum key exchange; accepted, see G3"
)]
pub(crate) fn install_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

/// A user-typed id reduced to letters and digits, so it stays one path segment.
fn id_segment(segment: &str) -> String {
    segment
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .collect()
}

/// 0.5 s, 1 s, 2 s, ...
fn backoff(attempt: u32) -> Duration {
    Duration::from_millis(500 * 2_u64.pow(attempt))
}

/// `Retry-After` in seconds, capped; HTTP dates aren't used by TMDB.
fn retry_after(response: &reqwest::Response) -> Option<Duration> {
    let text = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?;
    let seconds = text.trim().parse::<u64>().ok()?;
    Some(Duration::from_secs(seconds).min(MAX_RETRY_AFTER))
}

/// TMDB's `status_message`, or the start of the body.
async fn status_message(response: reqwest::Response) -> String {
    let text = response.text().await.unwrap_or_default();
    match serde_json::from_str::<serde_json::Value>(&text) {
        Ok(body) => match body
            .get("status_message")
            .and_then(serde_json::Value::as_str)
        {
            Some(message) => message.to_owned(),
            None => text.chars().take(200).collect(),
        },
        Err(_) => text.chars().take(200).collect(),
    }
}
