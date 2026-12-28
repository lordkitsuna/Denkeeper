//! The media management options as the server reads them (D54): the
//! stored JSON over upstream's defaults.

use denkeeper_api::MediaManagementSettingsResource;
use denkeeper_db::client_settings;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_profiles::ProperDownloadTypes;
use serde_json::Value;

/// The recycle bin [`media_management`] gives when the stored one can't
/// be read. No path holds a NUL, so it names no folder, and the recycle
/// bin's functions refuse to delete anything with it: falling back to the
/// default (no bin) would delete files permanently that were meant to be
/// recycled.
pub const UNREADABLE_BIN: &str = "\0(media management settings unreadable)";

/// The options; a stored value that doesn't read (it can't, as the API
/// checks what it saves) is upstream's default, logged, except the
/// recycle bin, which is then [`UNREADABLE_BIN`].
///
/// # Errors
/// The database's.
pub async fn media_management(
    pool: &PgPool,
) -> Result<MediaManagementSettingsResource, sqlx::Error> {
    let stored = client_settings::media_management_settings(pool).await?;
    Ok(read_stored(stored))
}

/// The stored options over upstream's defaults, field by field when the
/// whole doesn't read: each field that reads keeps its stored value, the
/// others take the default, and a recycle bin that doesn't read (or
/// settings that aren't an object) is [`UNREADABLE_BIN`].
fn read_stored(stored: Value) -> MediaManagementSettingsResource {
    let read = |value: Value| {
        denkeeper_api::case_insensitive::from_value::<MediaManagementSettingsResource>(value)
    };
    let defaults = MediaManagementSettingsResource::default();
    let bin_unknown = |defaults: MediaManagementSettingsResource| {
        tracing::warn!(
            "media management settings unreadable; upstream's defaults used, and nothing is \
             deleted until they are saved again"
        );
        MediaManagementSettingsResource {
            recycle_bin: UNREADABLE_BIN.to_owned(),
            ..defaults
        }
    };
    // Not an object: an array could still read as the struct, all defaults.
    let Value::Object(fields) = stored else {
        return bin_unknown(defaults);
    };
    let error = match read(Value::Object(fields.clone())) {
        Ok(settings) => return settings,
        Err(error) => error,
    };
    let Ok(Value::Object(mut merged)) = serde_json::to_value(&defaults) else {
        return bin_unknown(defaults);
    };
    let mut unreadable = Vec::new();
    for (key, value) in fields {
        let name = merged
            .keys()
            .find(|name| name.eq_ignore_ascii_case(&key))
            .cloned()
            .unwrap_or_else(|| key.clone());
        let mut candidate = merged.clone();
        candidate.insert(name, value);
        if read(Value::Object(candidate.clone())).is_ok() {
            merged = candidate;
        } else {
            unreadable.push(key);
        }
    }
    let bin_unreadable = unreadable
        .iter()
        .any(|key| key.eq_ignore_ascii_case("recycleBin"));
    tracing::warn!(
        %error,
        fields = ?unreadable,
        bin_unreadable,
        "media management settings partly unreadable; those fields use upstream's defaults"
    );
    match read(Value::Object(merged)) {
        Ok(settings) if !bin_unreadable => settings,
        Ok(settings) => MediaManagementSettingsResource {
            recycle_bin: UNREADABLE_BIN.to_owned(),
            ..settings
        },
        Err(_) => bin_unknown(defaults),
    }
}

/// Whether `bin` is [`UNREADABLE_BIN`]: the stored recycle bin couldn't be
/// read, so nothing may be deleted on its account.
#[must_use]
pub fn is_unreadable_bin(bin: &str) -> bool {
    bin == UNREADABLE_BIN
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

/// Denkeeper's Use Reflinks (D216): a file that would be hardlinked or
/// copied into the library is reflinked when its filesystem can
/// ([`crate::import::reflink`]). Stored beside upstream's options as
/// `useReflinks`, in none of the APIs' resources; off when unset.
///
/// # Errors
/// The database's.
pub async fn use_reflinks(executor: impl sqlx::PgExecutor<'_>) -> Result<bool, sqlx::Error> {
    let stored = client_settings::media_management_settings(executor).await?;
    Ok(stored
        .get("useReflinks")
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
    fn unreadable_settings_never_lose_the_recycle_bin() {
        use serde_json::json;
        let readable = read_stored(json!({"recycleBin": "/bin", "recycleBinCleanupDays": 3}));
        assert_eq!(
            (
                readable.recycle_bin.as_str(),
                readable.recycle_bin_cleanup_days
            ),
            ("/bin", 3)
        );

        let partly = read_stored(json!({
            "RECYCLEBIN": "/bin",
            "recycleBinCleanupDays": "weekly",
            "deleteEmptyFolders": true
        }));
        assert_eq!(
            partly.recycle_bin, "/bin",
            "a field that reads keeps its value when another doesn't"
        );
        assert_eq!(
            partly.recycle_bin_cleanup_days,
            MediaManagementSettingsResource::default().recycle_bin_cleanup_days,
            "the field that doesn't read takes the default"
        );
        assert!(partly.delete_empty_folders, "the other fields read");

        for stored in [json!({"recycleBin": 5}), json!("garbage"), json!([1, 2])] {
            let settings = read_stored(stored.clone());
            assert!(
                is_unreadable_bin(&settings.recycle_bin),
                "{stored}: an unreadable bin is never the default (no bin): {:?}",
                settings.recycle_bin
            );
        }
        assert!(
            !crate::disk::is_valid_path(UNREADABLE_BIN),
            "the placeholder is no path"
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
