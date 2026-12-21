//! Music images (D177): album covers from the Cover Art Archive, artist
//! images from fanart.tv when the user gives a key. Lidarr gets both
//! through its own metadata server; Denkeeper asks them directly.

use std::time::Duration;

use denkeeper_db::Secret;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::musicbrainz::mb_client::USER_AGENT;
use crate::tmdb::tmdb_client::install_ring_provider;

pub const COVER_ART_ARCHIVE_BASE: &str = "https://coverartarchive.org";
pub const FANART_TV_BASE: &str = "https://webservice.fanart.tv/v3";

/// The width asked of the Cover Art Archive, its largest thumbnail
/// below 1200: originals can be tens of megabytes.
const COVER_SIZE: &str = "500";

/// The address an album resource shows for its cover: the release
/// group's front, which the archive picks from its releases.
#[must_use]
pub fn album_cover_url(release_group_mbid: &str) -> String {
    format!(
        "{COVER_ART_ARCHIVE_BASE}/release-group/{}/front",
        id_segment(release_group_mbid)
    )
}

/// Only an id's hex digits and dashes reach a URL path.
fn id_segment(mbid: &str) -> String {
    mbid.chars()
        .filter(|c| c.is_ascii_hexdigit() || *c == '-')
        .collect()
}

#[derive(Debug, thiserror::Error)]
pub enum CoverArtError {
    #[error("image request to {host} failed: {source}")]
    Request {
        host: String,
        #[source]
        source: reqwest::Error,
    },
    #[error("{host} answered {status}")]
    Status {
        host: String,
        status: reqwest::StatusCode,
    },
    #[error("fanart.tv rejected the API key (check [metadata] fanart_api_key)")]
    Unauthorized,
    #[error("fanart.tv's answer could not be read: {0}")]
    Decode(#[source] serde_json::Error),
    #[error("could not set up the image client: {0}")]
    Setup(#[source] reqwest::Error),
}

/// fanart.tv's `/music/{mbid}`: the images used, best liked first.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FanartMusic {
    artistthumb: Vec<FanartImage>,
    artistbackground: Vec<FanartImage>,
    musicbanner: Vec<FanartImage>,
    hdmusiclogo: Vec<FanartImage>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FanartImage {
    url: String,
}

/// Fetches music images; one per Denkeeper, shared.
pub struct CoverArtClient {
    http: reqwest::Client,
    cover_art_archive: String,
    fanart_tv: String,
    fanart_key: Option<Secret>,
}

impl std::fmt::Debug for CoverArtClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CoverArtClient")
            .field("cover_art_archive", &self.cover_art_archive)
            .field("fanart_tv", &self.fanart_tv)
            .field(
                "fanart_key",
                &self.fanart_key.as_ref().map(|_| "[redacted]"),
            )
            .finish_non_exhaustive()
    }
}

fn host(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|url| url.host_str().map(str::to_owned))
        .unwrap_or_default()
}

impl CoverArtClient {
    /// # Errors
    /// The HTTP client can't be built.
    pub fn new(fanart_key: Option<Secret>) -> Result<Self, CoverArtError> {
        Self::with_bases(
            COVER_ART_ARCHIVE_BASE.to_owned(),
            FANART_TV_BASE.to_owned(),
            fanart_key,
        )
    }

    /// A client for other addresses (tests use a local fake).
    ///
    /// # Errors
    /// The HTTP client can't be built.
    pub fn with_bases(
        cover_art_archive: String,
        fanart_tv: String,
        fanart_key: Option<Secret>,
    ) -> Result<Self, CoverArtError> {
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(USER_AGENT)
            .timeout(Duration::from_secs(60))
            .build()
            .map_err(CoverArtError::Setup)?;
        Ok(Self {
            http,
            cover_art_archive: cover_art_archive.trim_end_matches('/').to_owned(),
            fanart_tv: fanart_tv.trim_end_matches('/').to_owned(),
            fanart_key: fanart_key.filter(|key| !key.expose().is_empty()),
        })
    }

    /// Whether artist images can be asked for.
    #[must_use]
    pub fn has_fanart_key(&self) -> bool {
        self.fanart_key.is_some()
    }

    /// The album's front cover at the archive's 500 px size; `None` when
    /// the archive has none.
    ///
    /// # Errors
    /// The request fails or answers another error.
    pub async fn album_cover(
        &self,
        release_group_mbid: &str,
    ) -> Result<Option<Vec<u8>>, CoverArtError> {
        let url = format!(
            "{}/release-group/{}/front-{COVER_SIZE}",
            self.cover_art_archive,
            id_segment(release_group_mbid)
        );
        self.bytes(&url).await
    }

    /// An image by its address (fanart.tv's); `None` when it's gone.
    ///
    /// # Errors
    /// The request fails or answers another error.
    pub async fn image(&self, url: &str) -> Result<Option<Vec<u8>>, CoverArtError> {
        if !url.starts_with("https://") && !url.starts_with("http://") {
            return Ok(None);
        }
        self.bytes(url).await
    }

    async fn bytes(&self, url: &str) -> Result<Option<Vec<u8>>, CoverArtError> {
        let request = |source| CoverArtError::Request {
            host: host(url),
            source,
        };
        let response = self.http.get(url).send().await.map_err(request)?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(CoverArtError::Status {
                host: host(url),
                status,
            });
        }
        Ok(Some(response.bytes().await.map_err(request)?.to_vec()))
    }

    /// The artist's images from fanart.tv as API v1's `MediaCover`s
    /// (`[{coverType, remoteUrl}]`, the best liked of each type): thumb
    /// as poster, background as fanart, banner, HD logo as clearlogo.
    /// Empty without a key or when fanart.tv has none.
    ///
    /// # Errors
    /// The request fails, the key is refused or the answer can't be read.
    pub async fn artist_images(&self, artist_mbid: &str) -> Result<Value, CoverArtError> {
        let Some(key) = &self.fanart_key else {
            return Ok(json!([]));
        };
        let url = format!("{}/music/{}", self.fanart_tv, id_segment(artist_mbid));
        // The key goes in the query; errors name only the host.
        let response = self
            .http
            .get(&url)
            .query(&[("api_key", key.expose())])
            .send()
            .await
            .map_err(|error| CoverArtError::Request {
                host: host(&url),
                source: error.without_url(),
            })?;
        let status = response.status();
        if status == reqwest::StatusCode::NOT_FOUND {
            return Ok(json!([]));
        }
        if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
            return Err(CoverArtError::Unauthorized);
        }
        if !status.is_success() {
            return Err(CoverArtError::Status {
                host: host(&url),
                status,
            });
        }
        let bytes = response
            .bytes()
            .await
            .map_err(|error| CoverArtError::Request {
                host: host(&url),
                source: error.without_url(),
            })?;
        let music: FanartMusic = serde_json::from_slice(&bytes).map_err(CoverArtError::Decode)?;
        Ok(fanart_images(&music))
    }
}

fn fanart_images(music: &FanartMusic) -> Value {
    let pick = |images: &[FanartImage], cover_type: &str| {
        images
            .iter()
            .find(|image| !image.url.is_empty())
            .map(|image| json!({"coverType": cover_type, "remoteUrl": image.url}))
    };
    Value::Array(
        [
            pick(&music.artistthumb, "poster"),
            pick(&music.artistbackground, "fanart"),
            pick(&music.musicbanner, "banner"),
            pick(&music.hdmusiclogo, "clearlogo"),
        ]
        .into_iter()
        .flatten()
        .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fanart_images_map_to_lidarrs_cover_types() {
        let music: FanartMusic = serde_json::from_value(json!({
            "artistthumb": [{"url": "https://x.invalid/thumb.jpg", "likes": "3"}],
            "artistbackground": [{"url": ""}, {"url": "https://x.invalid/bg.jpg"}],
            "hdmusiclogo": [{"url": "https://x.invalid/logo.png"}],
            "albums": {"a1": {"albumcover": [{"url": "https://x.invalid/c.jpg"}]}}
        }))
        .unwrap();
        assert_eq!(
            fanart_images(&music),
            json!([
                {"coverType": "poster", "remoteUrl": "https://x.invalid/thumb.jpg"},
                {"coverType": "fanart", "remoteUrl": "https://x.invalid/bg.jpg"},
                {"coverType": "clearlogo", "remoteUrl": "https://x.invalid/logo.png"}
            ])
        );
    }

    #[test]
    fn album_covers_point_at_the_release_group() {
        assert_eq!(
            album_cover_url("abc-12/../x"),
            "https://coverartarchive.org/release-group/abc-12/front"
        );
    }
}
