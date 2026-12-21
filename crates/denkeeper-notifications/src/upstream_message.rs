//! Upstream's plain notification text (`NotificationBase` titles and
//! `NotificationService.GetMessage`), for connections that send a title
//! and a line rather than an embed (Telegram, Emby / Jellyfin; D83).
// Ported from Sonarr's NotificationService.cs and NotificationBase.cs
// (Copyright (c) Team Sonarr, GPLv3), and Radarr's (Copyright (c) Team
// Radarr, GPLv3) for the movies' lines (D166).

use crate::events::Event;
use crate::notice::{Notice, NoticeMovie, NoticeSeries};

/// Upstream's titles (`EPISODE_GRABBED_TITLE` and so on); `None` for
/// events without one.
#[must_use]
pub fn title(event: Event) -> Option<&'static str> {
    Some(match event {
        Event::Grab => "Episode Grabbed",
        Event::Download | Event::Upgrade => "Episode Downloaded",
        Event::ImportComplete => "Import Complete",
        Event::EpisodeFileDelete | Event::EpisodeFileDeleteForUpgrade => "Episode Deleted",
        Event::SeriesAdd => "Series Added",
        Event::SeriesDelete => "Series Deleted",
        Event::HealthIssue => "Health Check Failure",
        Event::HealthRestored => "Health Check Restored",
        Event::ApplicationUpdate => "Application Updated",
        Event::ManualInteractionRequired => "Manual Interaction",
        // Radarr's; its movie messages come with the movie downloads.
        Event::MovieAdded => "Movie Added",
        Event::MovieDelete => "Movie Deleted",
        Event::MovieFileDelete | Event::MovieFileDeleteForUpgrade => "Movie File Deleted",
        // Lidarr's come with the music's notices (D177).
        Event::Rename
        | Event::ReleaseImport
        | Event::ArtistAdd
        | Event::ArtistDelete
        | Event::AlbumDelete
        | Event::DownloadFailure
        | Event::ImportFailure
        | Event::TrackRetag => return None,
    })
}

/// Radarr's titles (`MOVIE_GRABBED_TITLE` and so on) for a movie's
/// notice; `None` for events without one.
#[must_use]
pub fn movie_title(notice: &Notice) -> Option<&'static str> {
    Some(match notice.event {
        Event::Grab => "Movie Grabbed",
        Event::Download | Event::Upgrade if notice.is_upgrade() => "Movie Upgraded",
        Event::Download | Event::Upgrade => "Movie Downloaded",
        Event::MovieAdded => "Movie Added",
        Event::MovieDelete => "Movie Deleted",
        Event::MovieFileDelete | Event::MovieFileDeleteForUpgrade => "Movie File Deleted",
        Event::ManualInteractionRequired => "Manual Interaction",
        _ => return None,
    })
}

/// Radarr's `GetMessage`: `Title (Year) [Quality] IMDb link`, ` Proper`
/// after a revised quality.
fn movie_quality_message(movie: &NoticeMovie, quality: Option<(&str, i32)>) -> String {
    let (quality, version) = quality.unwrap_or(("Unknown", 1));
    let proper = if version > 1 { " Proper" } else { "" };
    format!(
        "{} ({}) [{quality}{proper}] https://www.imdb.com/title/{}/",
        movie.title,
        movie.year,
        movie.imdb_id.as_deref().unwrap_or_default()
    )
}

/// Radarr's message line for a movie's notice (its `NotificationService`
/// and, for a movie added, Telegram's own line); `None` for events
/// without one.
#[must_use]
pub fn movie_message(notice: &Notice) -> Option<String> {
    let movie = notice.movie.as_ref()?;
    let release_quality = notice
        .release
        .as_ref()
        .map(|release| (release.quality.as_str(), release.quality_version));
    let file_quality = notice
        .file
        .as_ref()
        .map(|file| (file.quality.as_str(), file.quality_version));
    Some(match notice.event {
        Event::Grab | Event::ManualInteractionRequired => {
            movie_quality_message(movie, release_quality)
        }
        Event::Download
        | Event::Upgrade
        | Event::MovieFileDelete
        | Event::MovieFileDeleteForUpgrade => {
            movie_quality_message(movie, file_quality.or(release_quality))
        }
        Event::MovieAdded => format!("{} added to library", movie.title),
        Event::MovieDelete => format!(
            "{} - {}",
            movie.title,
            if notice.deleted_files {
                "Movie removed and all files were deleted"
            } else {
                "Movie removed, files were not deleted"
            }
        ),
        _ => return None,
    })
}

/// Upstream's `GetQualityString`: `v2` for anime, `Proper` otherwise.
fn quality_string(series: &NoticeSeries, quality: &str, version: i32) -> String {
    if version > 1 {
        if series.series_type == "anime" {
            format!("{quality} v{version}")
        } else {
            format!("{quality} Proper")
        }
    } else {
        quality.to_owned()
    }
}

/// Upstream's `SeasonNumbersFormatter`.
fn seasons_text(mut seasons: Vec<i32>) -> String {
    seasons.sort_unstable();
    seasons.dedup();
    match seasons.as_slice() {
        [one] => format!("Season {one}"),
        [first, .., last] if last - first + 1 == i32::try_from(seasons.len()).unwrap_or(0) => {
            format!("Seasons {first}-{last}")
        }
        _ => format!(
            "Seasons {}",
            seasons
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        ),
    }
}

/// Upstream's `GetMessage`: `Title - 1x02x03 - Name + Name [quality]`, the
/// air date for daily series, the seasons when they span several.
fn episodes_message(notice: &Notice, series: &NoticeSeries, quality: &str, version: i32) -> String {
    let quality = quality_string(series, quality, version);
    let episodes = &notice.episodes;
    let Some(first) = episodes.first() else {
        return format!("{} - [{quality}]", series.title);
    };
    if series.series_type == "daily" {
        return format!(
            "{} - {} - {} [{quality}]",
            series.title,
            first.air_date.as_deref().unwrap_or_default(),
            first.title.as_deref().unwrap_or_default()
        );
    }
    let seasons: Vec<i32> = episodes
        .iter()
        .map(|episode| episode.season_number)
        .collect();
    if seasons.iter().any(|season| *season != first.season_number) {
        return format!("{} - {} [{quality}]", series.title, seasons_text(seasons));
    }
    let numbers: String = episodes
        .iter()
        .map(|episode| format!("x{:02}", episode.episode_number))
        .collect();
    let titles = episodes
        .iter()
        .map(|episode| episode.title.as_deref().unwrap_or_default())
        .collect::<Vec<_>>()
        .join(" + ");
    format!(
        "{} - {}{numbers} - {titles} [{quality}]",
        series.title, first.season_number
    )
}

/// Upstream's message line for the notice; `None` when there's nothing
/// to say (an event upstream has no message for).
#[must_use]
pub fn message(notice: &Notice) -> Option<String> {
    let series = notice.series.as_ref();
    let release_quality = notice
        .release
        .as_ref()
        .map(|release| (release.quality.as_str(), release.quality_version));
    let file_quality = notice
        .file
        .as_ref()
        .map(|file| (file.quality.as_str(), file.quality_version));
    let with = |quality: Option<(&str, i32)>| {
        let series = series?;
        let (quality, version) = quality.unwrap_or(("Unknown", 1));
        Some(episodes_message(notice, series, quality, version))
    };
    match notice.event {
        Event::Grab => with(release_quality),
        Event::Download
        | Event::Upgrade
        | Event::EpisodeFileDelete
        | Event::EpisodeFileDeleteForUpgrade => with(file_quality.or(release_quality)),
        Event::ImportComplete => with(release_quality.or(file_quality).or_else(|| {
            notice
                .files
                .first()
                .map(|file| (file.quality.as_str(), file.quality_version))
        })),
        Event::SeriesAdd => series.map(|series| series.title.clone()),
        Event::SeriesDelete => series.map(|series| {
            format!(
                "{} - {}",
                series.title,
                if notice.deleted_files {
                    "Series removed and all files were deleted"
                } else {
                    "Series removed, files were not deleted"
                }
            )
        }),
        Event::HealthIssue => notice.health.as_ref().map(|health| health.message.clone()),
        Event::HealthRestored => notice
            .health
            .as_ref()
            .map(|health| format!("The following issue is now resolved: {}", health.message)),
        Event::ManualInteractionRequired => with(release_quality)
            .filter(|_| !notice.episodes.is_empty())
            .or_else(|| notice.download_title.clone())
            .filter(|text| !text.trim().is_empty()),
        // No movie notices yet (D131).
        Event::Rename
        | Event::ApplicationUpdate
        | Event::MovieAdded
        | Event::MovieDelete
        | Event::MovieFileDelete
        | Event::MovieFileDeleteForUpgrade
        // Nor music notices yet (D177).
        | Event::ReleaseImport
        | Event::ArtistAdd
        | Event::ArtistDelete
        | Event::AlbumDelete
        | Event::DownloadFailure
        | Event::ImportFailure
        | Event::TrackRetag => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeEpisode, NoticeRelease};

    fn grab(series_type: &str, episodes: &[(i32, i32, &str)], version: i32) -> Notice {
        let mut notice = Notice::new(Event::Grab);
        notice.series = Some(NoticeSeries {
            title: "Show".to_owned(),
            series_type: series_type.to_owned(),
            ..NoticeSeries::default()
        });
        notice.episodes = episodes
            .iter()
            .map(|(season, number, title)| NoticeEpisode {
                season_number: *season,
                episode_number: *number,
                title: Some((*title).to_owned()),
                air_date: Some("2026-12-15".to_owned()),
                ..NoticeEpisode::default()
            })
            .collect();
        notice.release = Some(NoticeRelease {
            quality: "WEBDL-1080p".to_owned(),
            quality_version: version,
            ..NoticeRelease::default()
        });
        notice
    }

    #[test]
    fn messages_follow_upstream() {
        assert_eq!(
            message(&grab("standard", &[(1, 2, "Two"), (1, 3, "Three")], 2)).unwrap(),
            "Show - 1x02x03 - Two + Three [WEBDL-1080p Proper]"
        );
        assert_eq!(
            message(&grab("anime", &[(1, 2, "Two")], 2)).unwrap(),
            "Show - 1x02 - Two [WEBDL-1080p v2]"
        );
        assert_eq!(
            message(&grab("daily", &[(2026, 1, "News")], 1)).unwrap(),
            "Show - 2026-12-15 - News [WEBDL-1080p]"
        );
        assert_eq!(
            message(&grab(
                "standard",
                &[(1, 1, "a"), (2, 1, "b"), (3, 1, "c")],
                1
            ))
            .unwrap(),
            "Show - Seasons 1-3 [WEBDL-1080p]"
        );
        assert_eq!(seasons_text(vec![1, 3]), "Seasons 1, 3");
        let mut deleted = grab("standard", &[], 1);
        deleted.event = Event::SeriesDelete;
        assert_eq!(
            message(&deleted).unwrap(),
            "Show - Series removed, files were not deleted"
        );
        assert_eq!(title(Event::Upgrade), Some("Episode Downloaded"));
        assert_eq!(title(Event::Rename), None);
    }
}
