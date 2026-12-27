//! The media management options as the server reads them (D54): the
//! stored JSON over upstream's defaults.

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::client_settings;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::ProperDownloadTypes;

/// The options; a stored value that doesn't read (it can't, as the API
/// checks what it saves) falls back to upstream's defaults, logged.
///
/// # Errors
/// The database's.
pub async fn media_management(
    pool: &PgPool,
) -> Result<MediaManagementSettingsResource, sqlx::Error> {
    let stored = client_settings::media_management_settings(pool).await?;
    Ok(
        denkeeper_api::case_insensitive::from_value(stored).unwrap_or_else(|error| {
            tracing::warn!(%error, "media management settings unreadable; upstream's defaults used");
            MediaManagementSettingsResource::default()
        }),
    )
}

/// Denkeeper's Hardlinks Only (D191): a torrent's files are hardlinked
/// into the library or the import fails, never copied. Stored beside
/// upstream's options as `hardlinksOnly`; off when unset.
///
/// # Errors
/// The database's.
pub async fn hardlinks_only(executor: impl sqlx::PgExecutor<'_>) -> Result<bool, sqlx::Error> {
    let stored = client_settings::media_management_settings(executor).await?;
    Ok(stored
        .get("hardlinksOnly")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false))
}

/// Radarr's own media management options (D171), stored beside the
/// shared ones; Radarr's defaults where unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MovieMediaSettings {
    pub auto_unmonitor_previously_downloaded_movies: bool,
    pub create_empty_movie_folders: bool,
}

/// The movies' own options.
///
/// # Errors
/// The database's.
pub async fn movie_media_management(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<MovieMediaSettings, sqlx::Error> {
    let stored = client_settings::media_management_settings(executor).await?;
    let flag = |key: &str| {
        stored
            .get(key)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false)
    };
    Ok(MovieMediaSettings {
        auto_unmonitor_previously_downloaded_movies: flag(
            "autoUnmonitorPreviouslyDownloadedMovies",
        ),
        create_empty_movie_folders: flag("createEmptyMovieFolders"),
    })
}

/// Lidarr's own media management options, stored beside the shared
/// ones; Lidarr's defaults where unset.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MusicMediaSettings {
    pub create_empty_artist_folders: bool,
    /// Lidarr's `FileDate` is `AlbumReleaseDate`: placed track files
    /// take their album's release date (its default is `None`).
    pub album_release_date: bool,
}

/// The music's own options.
///
/// # Errors
/// The database's.
pub async fn music_media_management(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<MusicMediaSettings, sqlx::Error> {
    let stored = client_settings::media_management_settings(executor).await?;
    Ok(MusicMediaSettings {
        create_empty_artist_folders: stored
            .get("createEmptyArtistFolders")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
        album_release_date: stored
            .get("musicFileDate")
            .and_then(serde_json::Value::as_str)
            == Some("albumReleaseDate"),
    })
}

/// The shared media management settings for placing track files: the
/// file date by Lidarr's own setting, as the shows' "local air date"
/// over the album's release date, or none.
///
/// # Errors
/// The database's.
pub async fn music_placing(pool: &PgPool) -> Result<MediaManagementSettingsResource, sqlx::Error> {
    let mut settings = media_management(pool).await?;
    let music = music_media_management(pool).await?;
    settings.file_date = if music.album_release_date {
        "localAirDate"
    } else {
        "none"
    }
    .to_owned();
    Ok(settings)
}

/// `downloadPropersAndRepacks` as the decisions read it.
#[must_use]
pub fn propers(settings: &MediaManagementSettingsResource) -> ProperDownloadTypes {
    match settings.download_propers_and_repacks.as_str() {
        "doNotUpgrade" => ProperDownloadTypes::DoNotUpgrade,
        "doNotPrefer" => ProperDownloadTypes::DoNotPrefer,
        _ => ProperDownloadTypes::PreferAndUpgrade,
    }
}

/// `minimumFreeSpaceWhenImporting` in bytes; the setting is in MiB.
#[must_use]
pub fn minimum_free_space_bytes(settings: &MediaManagementSettingsResource) -> i64 {
    i64::from(settings.minimum_free_space_when_importing) * 1024 * 1024
}

/// Upstream's `SeasonPackUpgradeType` with its threshold: when a season
/// pack may replace files already there (D94).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SeasonPackUpgrade {
    /// `All`, `Threshold` or `Any`, as upstream's message names it.
    pub mode: &'static str,
    /// The configured threshold, in percent.
    pub threshold: f64,
}

impl SeasonPackUpgrade {
    /// Whether `upgraded` of `total` episodes (missing ones count) is
    /// enough.
    #[must_use]
    pub fn allows(&self, upgraded: usize, total: usize) -> bool {
        if self.mode == "Any" {
            return upgraded > 0;
        }
        let needed = if self.mode == "All" {
            100.0
        } else {
            self.threshold
        };
        #[expect(clippy::cast_precision_loss, reason = "episode counts")]
        let percentage = upgraded as f64 / total as f64 * 100.0;
        percentage >= needed
    }
}

/// `seasonPackUpgrade` and its threshold as the decisions read them.
#[must_use]
pub fn season_pack_upgrade(settings: &MediaManagementSettingsResource) -> SeasonPackUpgrade {
    SeasonPackUpgrade {
        mode: match settings.season_pack_upgrade.as_str() {
            "any" => "Any",
            "threshold" => "Threshold",
            _ => "All",
        },
        threshold: settings.season_pack_upgrade_threshold,
    }
}

/// Upstream's `ParseUserRejectedExtensions`: `.ext` per comma-separated
/// entry, lower case.
#[must_use]
pub fn rejected_extensions(settings: &MediaManagementSettingsResource) -> Vec<String> {
    settings
        .user_rejected_extensions
        .split(',')
        .map(|extension| extension.trim().trim_start_matches('.').to_lowercase())
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!(".{extension}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn season_packs_upgrade_by_mode() {
        let all = SeasonPackUpgrade {
            mode: "All",
            threshold: 50.0,
        };
        assert!(
            !all.allows(2, 3),
            "All needs every episode upgraded, not 2 of 3"
        );
        assert!(all.allows(3, 3), "All passes with every episode upgraded");
        let any = SeasonPackUpgrade {
            mode: "Any",
            threshold: 100.0,
        };
        assert!(any.allows(1, 10), "Any passes with one episode upgraded");
        assert!(
            !any.allows(0, 10),
            "Any needs at least one episode upgraded"
        );
        let threshold = SeasonPackUpgrade {
            mode: "Threshold",
            threshold: 60.0,
        };
        assert!(
            threshold.allows(6, 10),
            "60% upgraded meets a threshold of 60%"
        );
        assert!(
            !threshold.allows(5, 10),
            "50% upgraded is below a threshold of 60%"
        );
    }

    #[test]
    fn rejected_extensions_read_as_upstream() {
        let settings = MediaManagementSettingsResource {
            user_rejected_extensions: " .EXE, lnk,,  ".to_owned(),
            ..MediaManagementSettingsResource::default()
        };
        assert_eq!(rejected_extensions(&settings), [".exe", ".lnk"]);
    }
}
