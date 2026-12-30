//! Sonarr's API v5 OpenAPI document, vendored in `openapi/` (see its README).

/// The OpenAPI 3.0 document the v5 routes are tested against.
pub const OPENAPI_V5: &str = include_str!("../openapi/v5.json");

/// Radarr's API v3 OpenAPI document, the contract of the movie routes
/// under `/api/v3` (D98).
pub const OPENAPI_RADARR_V3: &str = include_str!("../openapi/radarr-v3.json");

/// Lidarr's API v1 OpenAPI document, the contract of the music routes
/// under `/api/v1` (D177).
pub const OPENAPI_LIDARR_V1: &str = include_str!("../openapi/lidarr-v1.json");

/// Sonarr's API v3 OpenAPI document, the contract of the routes under
/// `/sonarr/api/v3` (D230).
pub const OPENAPI_SONARR_V3: &str = include_str!("../openapi/sonarr-v3.json");
