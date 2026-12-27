//! What the import list exclusion routes share: Sonarr's
//! (`/api/v5/importlistexclusion`; D46), Radarr's (`/api/v3/exclusions`;
//! D159) and Lidarr's (`/api/v1/importlistexclusion`; D177).

use denkeeper_db::constraint;

use crate::api::api_error::ApiError;

/// Upstream's message for an id that is excluded already.
pub(crate) const ALREADY_ADDED: &str = "This exclusion has already been added.";

/// The exclusion tables' unique ids: the shows' TVDB and TMDB ids, the
/// movies' TMDB id and the music's MusicBrainz id.
const EXCLUDED_IDS: [&str; 4] = [
    constraint::SERIES_EXCLUSION_TVDB,
    constraint::SERIES_EXCLUSION_TMDB,
    constraint::MOVIE_EXCLUSION_TMDB,
    constraint::MUSIC_EXCLUSION_FOREIGN_ID,
];

/// A save that lost a race with another for the same id is upstream's
/// 400 with [`ALREADY_ADDED`]; any other error is the database's.
pub(crate) fn save_error(error: denkeeper_db::sqlx::Error) -> ApiError {
    if EXCLUDED_IDS
        .iter()
        .any(|name| constraint::violates(&error, name))
    {
        ApiError::BadRequest(ALREADY_ADDED.to_owned())
    } else {
        error.into()
    }
}
