//! [`XemClient`]: upstream's `XemProxy`, with its cache of the series XEM
//! maps (upstream's `mappedTvdbid`, three hours).
// Ported from Sonarr's XemProxy.cs and XemService.cs
// (Copyright (c) Team Sonarr, GPLv3).

use std::collections::HashSet;
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::sync::Mutex;

use crate::tmdb::tmdb_client::install_ring_provider;

/// Upstream's `ROOT_URL`.
pub const XEM_BASE: &str = "https://thexem.info/map";

/// How long the list of mapped series is kept (upstream: 3 hours).
const MAPPED_FOR: Duration = Duration::from_secs(3 * 60 * 60);

/// Failure messages that mean "nothing for this series" (upstream's
/// `IgnoredErrors`).
const IGNORED_ERRORS: [&str; 2] = ["no single connection", "no show with the tvdb_id"];

#[derive(Debug, thiserror::Error)]
pub enum XemError {
    #[error("XEM request for {path} failed: {source}")]
    Request {
        path: String,
        source: reqwest::Error,
    },
    #[error("XEM answered {status} for {path}")]
    Status { status: u16, path: String },
    #[error("unexpected XEM response for {path}: {source}")]
    Decode {
        path: String,
        source: serde_json::Error,
    },
    #[error("error response received from XEM: {0}")]
    Failure(String),
    #[error("could not set up the HTTP client: {0}")]
    Setup(reqwest::Error),
}

/// Upstream's `XemValues`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct XemNumbers {
    pub season: i32,
    pub episode: i32,
    pub absolute: i32,
}

/// Upstream's `XemSceneTvdbMapping`: an episode's TVDB numbers and the
/// scene's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XemMapping {
    pub scene: XemNumbers,
    pub tvdb: XemNumbers,
}

#[derive(Deserialize)]
struct XemResult<T> {
    #[serde(default)]
    result: String,
    data: Option<T>,
    #[serde(default)]
    message: String,
}

#[derive(Deserialize)]
struct RawMapping {
    scene: Option<XemNumbers>,
    tvdb: Option<XemNumbers>,
}

/// A client for TheXEM. Cheap to share behind an `Arc`.
#[derive(Debug)]
pub struct XemClient {
    http: reqwest::Client,
    base_url: String,
    /// TVDB ids XEM maps, and when they were fetched.
    mapped: Mutex<Option<(Instant, HashSet<i32>)>>,
}

impl XemClient {
    /// A client for the real XEM.
    ///
    /// # Errors
    /// The HTTP client can't be set up.
    pub fn new() -> Result<Self, XemError> {
        Self::with_base_url(XEM_BASE.to_owned())
    }

    /// A client for another base URL (tests use a local fake).
    ///
    /// # Errors
    /// The HTTP client can't be set up.
    pub fn with_base_url(base_url: String) -> Result<Self, XemError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .user_agent(concat!("sonarr-rs/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(XemError::Setup)?;
        Ok(Self {
            http,
            base_url: base_url.trim_end_matches('/').to_owned(),
            mapped: Mutex::new(None),
        })
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, String)],
    ) -> Result<XemResult<T>, XemError> {
        let mut query = query.to_vec();
        query.push(("origin", "tvdb".to_owned()));
        let response = self
            .http
            .get(format!("{}{path}", self.base_url))
            .query(&query)
            .send()
            .await
            .map_err(|source| XemError::Request {
                path: path.to_owned(),
                source: source.without_url(),
            })?;
        let status = response.status();
        if !status.is_success() {
            return Err(XemError::Status {
                status: status.as_u16(),
                path: path.to_owned(),
            });
        }
        let bytes = response.bytes().await.map_err(|source| XemError::Request {
            path: path.to_owned(),
            source: source.without_url(),
        })?;
        let result: XemResult<T> =
            serde_json::from_slice(&bytes).map_err(|source| XemError::Decode {
                path: path.to_owned(),
                source,
            })?;
        if result.result.eq_ignore_ascii_case("failure")
            && !IGNORED_ERRORS
                .iter()
                .any(|ignored| result.message.contains(ignored))
        {
            return Err(XemError::Failure(result.message));
        }
        Ok(result)
    }

    /// Upstream's `GetXemSeriesIds`: the TVDB ids XEM has a map for.
    ///
    /// # Errors
    /// XEM can't be reached or answers with a failure.
    pub async fn series_ids(&self) -> Result<HashSet<i32>, XemError> {
        let result: XemResult<Vec<Value>> = self.get("/havemap", &[]).await?;
        Ok(result
            .data
            .unwrap_or_default()
            .iter()
            .filter_map(|id| match id {
                Value::String(text) => text.parse().ok(),
                Value::Number(number) => number.as_i64().and_then(|id| i32::try_from(id).ok()),
                _ => None,
            })
            .filter(|id| *id > 0)
            .collect())
    }

    /// The mapped ids, from the cache when it is under three hours old.
    /// A failed fetch keeps the old list (upstream extends its life) and
    /// is logged; with none, nothing is mapped.
    pub async fn mapped_series(&self) -> HashSet<i32> {
        let mut mapped = self.mapped.lock().await;
        if let Some((fetched, ids)) = mapped.as_ref()
            && fetched.elapsed() < MAPPED_FOR
        {
            return ids.clone();
        }
        match self.series_ids().await {
            Ok(ids) if !ids.is_empty() => {
                *mapped = Some((Instant::now(), ids.clone()));
                ids
            }
            outcome => {
                if let Err(error) = outcome {
                    tracing::warn!(%error, "failed to update the XEM series list");
                } else {
                    tracing::warn!("failed to update the XEM series list: it was empty");
                }
                let kept = mapped
                    .as_ref()
                    .map(|(_, ids)| ids.clone())
                    .unwrap_or_default();
                *mapped = Some((Instant::now(), kept.clone()));
                kept
            }
        }
    }

    /// Upstream's `GetSceneTvdbMappings`: a series' mappings, those with a
    /// scene side.
    ///
    /// # Errors
    /// XEM can't be reached or answers with a failure.
    pub async fn mappings(&self, tvdb_id: i32) -> Result<Vec<XemMapping>, XemError> {
        let result: XemResult<Vec<RawMapping>> =
            self.get("/all", &[("id", tvdb_id.to_string())]).await?;
        Ok(result
            .data
            .unwrap_or_default()
            .into_iter()
            .filter_map(|raw| {
                Some(XemMapping {
                    scene: raw.scene?,
                    tvdb: raw.tvdb?,
                })
            })
            .collect())
    }
}
