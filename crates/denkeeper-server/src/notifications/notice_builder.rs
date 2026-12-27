//! Filling a [`Notice`] from the library, and queuing it with upstream's
//! rules for which connections hear about it.

use denkeeper_db::connections::{
    self, AlbumForNotice, ArtistForNotice, EpisodeForNotice, MovieForNotice, NewNotification,
    SeriesForNotice,
};
use denkeeper_db::history::HistoryEntry;
use denkeeper_db::library::StoredFile;
use denkeeper_db::movies::MovieFileRow;
use denkeeper_db::music::TrackFileRow;
use denkeeper_db::sqlx::{self, PgConnection};
use denkeeper_notifications::{
    Event, Notice, NoticeAlbum, NoticeArtist, NoticeEpisode, NoticeFile, NoticeMovie,
    NoticeRelease, NoticeSeries, NoticeTrack,
};
use denkeeper_parser::movie_language::{MovieIsoLanguage, MovieLanguage};
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::title_parser::parse_title;
use serde_json::Value;
use std::path::Path;

fn number(id: Option<&str>) -> i64 {
    id.and_then(|id| id.parse().ok()).unwrap_or(0)
}

fn series(row: SeriesForNotice) -> NoticeSeries {
    NoticeSeries {
        id: row.id,
        title: row.title,
        title_slug: row.title_slug,
        path: row.path,
        year: row.year.unwrap_or(0),
        tvdb_id: number(row.tvdb_id.as_deref()),
        tmdb_id: number(row.tmdb_id.as_deref()),
        tv_maze_id: number(row.tvmaze_id.as_deref()),
        imdb_id: row.imdb_id,
        series_type: row.series_type,
        genres: row.genres,
        rating: row.ratings["value"].as_f64().unwrap_or(0.0),
        images: row.images.as_array().cloned().unwrap_or_default(),
        tags: row.tags,
        // TMDB's ISO code (`ja`) as upstream's `Language`.
        original_language: row.original_language.as_deref().map(|code| {
            let language = crate::search::languages::original_language(Some(code));
            serde_json::json!({"id": language.id, "name": language.name})
        }),
        original_country: row.original_country,
    }
}

fn episode(row: EpisodeForNotice) -> NoticeEpisode {
    NoticeEpisode {
        id: row.id,
        series_id: row.series_id,
        season_number: row.season_number,
        episode_number: row.episode_number,
        title: row.title,
        overview: row.overview,
        air_date: row.air_date.map(|date| date.format("%Y-%m-%d").to_string()),
        air_date_utc: row.air_date_utc,
        tvdb_id: number(row.tvdb_id.as_deref()),
        finale_type: row.finale_type,
    }
}

/// A quality's name from an API v5 `QualityModel`, by id when the name
/// isn't stored.
fn quality_name(model: &Value) -> String {
    let quality = &model["quality"];
    quality["name"]
        .as_str()
        .map(str::to_owned)
        .or_else(|| {
            quality["id"]
                .as_i64()
                .and_then(|id| i32::try_from(id).ok())
                .and_then(denkeeper_parser::quality::Quality::by_id)
                .map(|found| found.name.to_owned())
        })
        .unwrap_or_default()
}

fn quality_version(model: &Value) -> i32 {
    model["revision"]["version"]
        .as_i64()
        .and_then(|version| i32::try_from(version).ok())
        .unwrap_or(1)
}

/// A library file as a notification describes it.
pub fn stored_notice_file(series_path: &Path, file: &StoredFile) -> NoticeFile {
    NoticeFile {
        id: file.id,
        relative_path: file.relative_path.clone(),
        path: series_path
            .join(&file.relative_path)
            .to_string_lossy()
            .into_owned(),
        quality: quality_name(&file.quality),
        quality_version: quality_version(&file.quality),
        release_group: file.release_group.clone(),
        size: file.size,
        ..NoticeFile::default()
    }
}

/// The release behind a download: upstream's `GrabbedReleaseInfo` from the
/// grab's history when there is one, else what the client shows, with the
/// quality and group read from the title.
pub fn download_release(
    title: &str,
    indexer: Option<&str>,
    size: i64,
    grabs: &[HistoryEntry],
) -> NoticeRelease {
    let mut release = grabs.first().map_or_else(
        || NoticeRelease {
            title: title.to_owned(),
            indexer: indexer.map(str::to_owned),
            size,
            ..NoticeRelease::default()
        },
        |grab| {
            let text = |key: &str| grab.data[key].as_str().map(str::to_owned);
            NoticeRelease {
                title: grab.source_title.clone(),
                indexer: text("indexer"),
                size: text("size")
                    .and_then(|size| size.parse().ok())
                    .unwrap_or(size),
                quality: quality_name(&grab.quality),
                quality_version: quality_version(&grab.quality),
                release_group: text("releaseGroup"),
                ..NoticeRelease::default()
            }
        },
    );
    if let Some(parsed) = parse_title(title) {
        if release.quality.is_empty() {
            release.quality = parsed.quality.quality.name.to_owned();
            release.quality_version = parsed.quality.revision.version;
        }
        if release.release_group.is_none() {
            release.release_group = parsed.release_group;
        }
    }
    release
}

/// The longest folder every path is under (upstream's
/// `GetLongestCommonPath`).
pub fn common_folder(paths: &[String]) -> Option<String> {
    let mut parts: Vec<&str> = paths.first()?.split('/').collect();
    parts.pop();
    for path in &paths[1..] {
        let other: Vec<&str> = path.split('/').collect();
        let same = parts.iter().zip(&other).take_while(|(a, b)| a == b).count();
        parts.truncate(same);
    }
    let joined = parts.join("/");
    (!joined.is_empty()).then_some(joined)
}

fn movie(row: MovieForNotice) -> NoticeMovie {
    // Radarr's `PhysicalReleaseDate()`, else `DateTime.MaxValue`.
    let release_date =
        denkeeper_metadata::physical_release_date(row.physical_release, row.in_cinemas)
            .map_or_else(
                || "9999-12-31".to_owned(),
                |date| date.format("%Y-%m-%d").to_string(),
            );
    let language = row
        .original_language
        .as_deref()
        .and_then(MovieIsoLanguage::find)
        .map_or(MovieLanguage::UNKNOWN, |iso| iso.language);
    NoticeMovie {
        id: row.id,
        title: row.title,
        title_slug: row.title_slug,
        year: row.year,
        path: row.path,
        release_date,
        tmdb_id: row.tmdb_id,
        imdb_id: row.imdb_id,
        overview: row.overview,
        genres: row.genres,
        tmdb_rating: row.ratings["tmdb"]["value"].as_f64(),
        youtube_trailer_id: row.youtube_trailer_id,
        website: row.website,
        images: row.images.as_array().cloned().unwrap_or_default(),
        tags: row.tags,
        original_language: Some(serde_json::json!({"id": language.id, "name": language.name})),
    }
}

/// Radarr's `IndexerFlags` names set in `bits`.
fn flag_names(bits: i32) -> Vec<String> {
    if bits == 0 {
        return Vec::new();
    }
    crate::movie_search::movie_specs::flag_names(bits)
        .split(", ")
        .map(str::to_owned)
        .collect()
}

/// A movie file as a notification describes it (Radarr's
/// `WebhookMovieFile`).
pub fn movie_notice_file(movie_path: &str, file: &MovieFileRow) -> NoticeFile {
    NoticeFile {
        id: file.id,
        relative_path: file.relative_path.clone(),
        path: Path::new(movie_path)
            .join(&file.relative_path)
            .to_string_lossy()
            .into_owned(),
        quality: MovieQuality::find_by_id(file.quality_id)
            .unwrap_or(MovieQuality::UNKNOWN)
            .name
            .to_owned(),
        quality_version: i32::from(file.revision_version),
        release_group: file.release_group.clone(),
        scene_name: file.scene_name.clone(),
        size: file.size,
        date_added: Some(file.date_added),
        languages: file
            .languages
            .iter()
            .filter_map(|id| MovieLanguage::by_id(*id))
            .map(|language| serde_json::json!({"id": language.id, "name": language.name}))
            .collect(),
        indexer_flags: flag_names(file.indexer_flags),
        ..NoticeFile::default()
    }
}

/// A notice of `event` about a movie, as it is now (D166).
pub async fn movie_notice(
    connection: &mut PgConnection,
    event: Event,
    movie_id: i32,
) -> Result<Notice, sqlx::Error> {
    let mut notice = Notice::new(event);
    notice.movie = connections::movie_for_notice(connection, movie_id)
        .await?
        .map(movie);
    Ok(notice)
}

fn artist(row: ArtistForNotice) -> NoticeArtist {
    NoticeArtist {
        id: row.id,
        name: row.name,
        disambiguation: Some(row.disambiguation).filter(|text| !text.is_empty()),
        path: row.path,
        foreign_artist_id: row.foreign_artist_id,
        artist_type: row.artist_type,
        overview: None,
        genres: row.genres,
        images: row.images.as_array().cloned().unwrap_or_default(),
        tags: row.tags,
    }
}

/// MusicBrainz gives albums no overview, genres or rating.
fn album(row: AlbumForNotice) -> NoticeAlbum {
    NoticeAlbum {
        id: row.id,
        foreign_album_id: row.foreign_album_id,
        title: row.title,
        disambiguation: Some(row.disambiguation).filter(|text| !text.is_empty()),
        overview: None,
        album_type: row.album_type,
        secondary_types: row.secondary_types,
        release_date: row
            .release_date
            .and_then(|date| date.and_hms_opt(0, 0, 0))
            .map(|date| date.and_utc()),
        genres: Vec::new(),
        images: row.images.as_array().cloned().unwrap_or_default(),
        rating: None,
    }
}

/// A track file as a music notice shows it (Lidarr's `WebhookTrackFile`).
#[must_use]
pub fn track_notice_file(file: &TrackFileRow) -> NoticeFile {
    NoticeFile {
        id: file.id,
        path: file.path.clone(),
        quality: MusicQuality::find_by_id(file.quality_id)
            .map(|quality| quality.name.to_owned())
            .unwrap_or_default(),
        quality_version: i32::from(file.revision_version),
        release_group: file.release_group.clone(),
        scene_name: file.scene_name.clone(),
        size: file.size,
        date_added: Some(file.date_added),
        ..NoticeFile::default()
    }
}

/// A notice of `event` about an artist and some of its albums (D177).
pub async fn artist_notice(
    connection: &mut PgConnection,
    event: Event,
    artist_id: i32,
    album_ids: &[i32],
) -> Result<Notice, sqlx::Error> {
    let mut notice = Notice::new(event);
    notice.artist = connections::artist_for_notice(connection, artist_id)
        .await?
        .map(artist);
    notice.albums = connections::albums_for_notice(connection, album_ids)
        .await?
        .into_iter()
        .map(album)
        .collect();
    Ok(notice)
}

/// `files` as an import's track files, with the tracks they hold.
pub async fn add_track_files(
    connection: &mut PgConnection,
    notice: &mut Notice,
    files: &[TrackFileRow],
) -> Result<(), sqlx::Error> {
    let ids: Vec<i32> = files.iter().map(|file| file.id).collect();
    notice.tracks = connections::tracks_for_notice(connection, &ids)
        .await?
        .into_iter()
        .map(|track| NoticeTrack {
            id: track.id,
            title: track.title,
            track_number: track.track_number,
        })
        .collect();
    notice.files = files.iter().map(track_notice_file).collect();
    Ok(())
}

/// A notice of `event` about a series and some of its episodes, as they
/// are now.
pub async fn series_notice(
    connection: &mut PgConnection,
    event: Event,
    series_id: i32,
    episode_ids: &[i32],
) -> Result<Notice, sqlx::Error> {
    let mut notice = Notice::new(event);
    notice.series = connections::series_for_notice(connection, series_id)
        .await?
        .map(series);
    notice.episodes = connections::episodes_for_notice(connection, episode_ids)
        .await?
        .into_iter()
        .map(episode)
        .collect();
    Ok(notice)
}

/// Queues `notice` for the connections that want it (upstream's
/// `NotificationService` rules: an upgrade needs on-import and on-upgrade,
/// tags must match the series, health ignores tags and sends warnings only
/// where asked).
pub async fn queue(connection: &mut PgConnection, notice: &Notice) -> Result<(), sqlx::Error> {
    enqueue(connection, notice, notice_library(notice)).await
}

/// The library whose connections hear `notice` (D166): a movie's notice
/// the movies', an artist's or one of Lidarr's own events the music's
/// (its artist may be gone by now), health and updates every library's
/// once per linked pair (`None`), the rest the shows'.
fn notice_library(notice: &Notice) -> Option<&'static str> {
    let health = matches!(notice.event, Event::HealthIssue | Event::HealthRestored);
    if notice.movie.is_some() {
        Some("movies")
    } else if notice.artist.is_some() || notice.event.is_lidarrs_own() {
        Some("music")
    } else if health || notice.event == Event::ApplicationUpdate {
        None
    } else {
        Some("series")
    }
}

/// [`queue`] for the music's connections, whether or not the artist is
/// known.
pub async fn queue_for_music(
    connection: &mut PgConnection,
    notice: &Notice,
) -> Result<(), sqlx::Error> {
    enqueue(connection, notice, Some("music")).await
}

/// [`queue`] for the movies' connections, whether or not the movie is
/// known (a movie download's manual interaction).
pub async fn queue_for_movies(
    connection: &mut PgConnection,
    notice: &Notice,
) -> Result<(), sqlx::Error> {
    enqueue(connection, notice, Some("movies")).await
}

async fn enqueue(
    connection: &mut PgConnection,
    notice: &Notice,
    library: Option<&str>,
) -> Result<(), sqlx::Error> {
    let required: &[&str] = match notice.event {
        Event::Download if notice.is_upgrade() => &["Download", "Upgrade"],
        Event::EpisodeFileDeleteForUpgrade => &["EpisodeFileDelete", "EpisodeFileDeleteForUpgrade"],
        Event::MovieFileDeleteForUpgrade => &["MovieFileDelete", "MovieFileDeleteForUpgrade"],
        // Lidarr's `OnReleaseImport` sends an upgrade only with `OnUpgrade`.
        Event::ReleaseImport if notice.is_upgrade() => &["ReleaseImport", "Upgrade"],
        other => std::slice::from_ref(match other {
            Event::Grab => &"Grab",
            Event::Download => &"Download",
            Event::Upgrade => &"Upgrade",
            Event::ImportComplete => &"ImportComplete",
            Event::Rename => &"Rename",
            Event::SeriesAdd => &"SeriesAdd",
            Event::SeriesDelete => &"SeriesDelete",
            Event::EpisodeFileDelete => &"EpisodeFileDelete",
            Event::EpisodeFileDeleteForUpgrade => &"EpisodeFileDeleteForUpgrade",
            Event::HealthIssue => &"HealthIssue",
            Event::HealthRestored => &"HealthRestored",
            Event::ApplicationUpdate => &"ApplicationUpdate",
            Event::ManualInteractionRequired => &"ManualInteractionRequired",
            Event::MovieAdded => &"MovieAdded",
            Event::MovieDelete => &"MovieDelete",
            Event::MovieFileDelete => &"MovieFileDelete",
            Event::MovieFileDeleteForUpgrade => &"MovieFileDeleteForUpgrade",
            Event::ReleaseImport => &"ReleaseImport",
            Event::ArtistAdd => &"ArtistAdd",
            Event::ArtistDelete => &"ArtistDelete",
            Event::AlbumDelete => &"AlbumDelete",
            Event::DownloadFailure => &"DownloadFailure",
            Event::ImportFailure => &"ImportFailure",
            Event::TrackRetag => &"TrackRetag",
        }),
    };
    let health = matches!(notice.event, Event::HealthIssue | Event::HealthRestored);
    let value: Value = serde_json::to_value(notice).unwrap_or(Value::Null);
    connections::enqueue_notification(
        connection,
        &NewNotification {
            event: notice.event.name(),
            required,
            series_id: notice.series.as_ref().map(|series| series.id),
            movie_id: notice.movie.as_ref().map(|movie| movie.id),
            artist_id: notice.artist.as_ref().map(|artist| artist.id),
            library,
            ignore_tags: health,
            warning: health
                && notice
                    .health
                    .as_ref()
                    .is_some_and(|health| health.kind == "warning"),
            notice: &value,
        },
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_music_notice_without_its_artist_goes_to_the_music() {
        for event in [
            Event::DownloadFailure,
            Event::ImportFailure,
            Event::AlbumDelete,
        ] {
            assert_eq!(
                notice_library(&Notice::new(event)),
                Some("music"),
                "{event:?} is Lidarr's own"
            );
        }
        assert_eq!(
            notice_library(&Notice::new(Event::Grab)),
            Some("series"),
            "a shared event without its item"
        );
        assert_eq!(
            notice_library(&Notice::new(Event::HealthIssue)),
            None,
            "health goes to every library"
        );
    }

    #[test]
    fn common_folders() {
        let paths = |list: &[&str]| list.iter().map(|p| (*p).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            common_folder(&paths(&[
                "/tv/Fargo/Season 01/a.mkv",
                "/tv/Fargo/Season 02/b.mkv"
            ]))
            .as_deref(),
            Some("/tv/Fargo")
        );
        assert_eq!(
            common_folder(&paths(&["/tv/Fargo/Season 01/a.mkv"])).as_deref(),
            Some("/tv/Fargo/Season 01")
        );
        assert_eq!(common_folder(&[]), None);
    }

    #[test]
    fn a_release_without_a_grab_reads_the_title() {
        let release = download_release(
            "Fargo.S01E01.1080p.WEB-DL.x264-GRP",
            Some("Jackett"),
            7,
            &[],
        );
        assert_eq!(release.quality, "WEBDL-1080p");
        assert_eq!(release.release_group.as_deref(), Some("GRP"));
        assert_eq!(release.size, 7);
    }

    #[test]
    fn series_rows_become_notice_series() {
        let row = SeriesForNotice {
            id: 1,
            title: "Fargo".to_owned(),
            title_slug: "fargo".to_owned(),
            path: "/tv/Fargo".to_owned(),
            year: Some(2014),
            series_type: "standard".to_owned(),
            genres: vec!["Crime".to_owned()],
            images: serde_json::json!([{"coverType": "poster", "remoteUrl": "https://p"}]),
            ratings: serde_json::json!({"value": 8.3, "votes": 10}),
            original_language: Some("en".to_owned()),
            original_country: None,
            tvdb_id: Some("269613".to_owned()),
            tmdb_id: Some("60622".to_owned()),
            imdb_id: Some("tt2802850".to_owned()),
            tvmaze_id: None,
            tags: vec!["crime".to_owned()],
        };
        let series = series(row);
        assert_eq!(
            (series.tvdb_id, series.tmdb_id, series.tv_maze_id),
            (269_613, 60_622, 0)
        );
        assert!(
            (series.rating - 8.3).abs() < f64::EPSILON,
            "the rating is carried over: {}",
            series.rating
        );
        assert_eq!(
            series.original_language,
            Some(serde_json::json!({"id": 1, "name": "English"}))
        );
        assert_eq!(series.image("poster"), Some("https://p"));
    }
}
