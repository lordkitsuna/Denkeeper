//! Webhook payloads per event (upstream's `WebhookBase`: `BuildOnGrab`,
//! `BuildOnDownload`, `BuildOnRenamePayload`, `BuildOnSeriesAdd`,
//! `BuildOnSeriesDelete`,
//! `BuildHealthPayload`, `BuildHealthRestoredPayload`), built from a
//! [`Notice`]. Property names are camelCase and absent values are left out,
//! as upstream's serializer writes them; `eventType` keeps upstream's
//! PascalCase names. A notice with a movie gets Radarr's payloads
//! (`movie_message`; D166).

use serde_json::{Map, Value, json};

use crate::events::Event;
use crate::notice::{Notice, NoticeEpisode, NoticeFile, NoticeMovie, NoticeSeries};

/// Drops `null` members, as upstream's `NullValueHandling.Ignore`.
pub(crate) fn compact(value: Value) -> Value {
    match value {
        Value::Object(map) => Value::Object(
            map.into_iter()
                .filter(|(_, value)| !value.is_null())
                .map(|(key, value)| (key, compact(value)))
                .collect::<Map<_, _>>(),
        ),
        Value::Array(items) => Value::Array(items.into_iter().map(compact).collect()),
        other => other,
    }
}

/// Upstream's `WebhookSeries`.
fn series(series: &NoticeSeries) -> Value {
    json!({
        "id": series.id,
        "title": series.title,
        "titleSlug": series.title_slug,
        "path": series.path,
        "tvdbId": series.tvdb_id,
        "tvMazeId": series.tv_maze_id,
        "tmdbId": series.tmdb_id,
        "imdbId": series.imdb_id,
        "type": series.series_type,
        "year": series.year,
        "genres": series.genres,
        "images": series.images.iter().map(|image| json!({
            "coverType": image["coverType"],
            "remoteUrl": image["remoteUrl"],
        })).collect::<Vec<_>>(),
        "tags": series.tags,
        "originalLanguage": series.original_language,
        "originalCountry": series.original_country,
    })
}

/// Upstream's `WebhookEpisode`.
fn episode(episode: &NoticeEpisode) -> Value {
    json!({
        "id": episode.id,
        "episodeNumber": episode.episode_number,
        "seasonNumber": episode.season_number,
        "title": episode.title,
        "overview": episode.overview,
        "airDate": episode.air_date,
        "airDateUtc": episode.air_date_utc,
        "seriesId": episode.series_id,
        "tvdbId": episode.tvdb_id,
        "finaleType": episode.finale_type,
    })
}

/// Upstream's `WebhookEpisodeFile`.
fn file(file: &NoticeFile) -> Value {
    json!({
        "id": file.id,
        "relativePath": file.relative_path,
        "path": file.path,
        "quality": file.quality,
        "qualityVersion": file.quality_version,
        "releaseGroup": file.release_group,
        "sceneName": file.scene_name,
        "size": file.size,
        "dateAdded": file.date_added,
        "languages": file.languages,
        "sourcePath": file.source_path,
    })
}

fn custom_format_info(formats: &[String], score: i32) -> Value {
    json!({
        "customFormats": formats.iter().map(|name| json!({"name": name})).collect::<Vec<_>>(),
        "customFormatScore": score,
    })
}

/// `MissingFromDisk` → `missingFromDisk`.
fn camel_case(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_lowercase().chain(chars).collect()
    })
}

/// Radarr's `WebhookMovie` (`GetMovie`: no `filePath`). Images keep
/// TMDB's URL only: Denkeeper's own copies aren't served to others.
fn movie(movie: &NoticeMovie) -> Value {
    json!({
        "id": movie.id,
        "title": movie.title,
        "year": movie.year,
        "releaseDate": movie.release_date,
        "folderPath": movie.path,
        "tmdbId": movie.tmdb_id,
        "imdbId": movie.imdb_id,
        "overview": movie.overview,
        "genres": movie.genres,
        "images": movie.images.iter().map(|image| json!({
            "coverType": image["coverType"],
            "remoteUrl": image["remoteUrl"],
        })).collect::<Vec<_>>(),
        "tags": movie.tags,
        "originalLanguage": movie.original_language,
    })
}

/// Radarr's `WebhookRemoteMovie(Movie)`.
fn remote_movie(movie: &NoticeMovie) -> Value {
    json!({
        "tmdbId": movie.tmdb_id,
        "imdbId": movie.imdb_id,
        "title": movie.title,
        "year": movie.year,
    })
}

/// Radarr's `WebhookMovieFile`: its indexer flags as the C# `[Flags]`
/// enum prints them (`0` for none).
fn movie_file(file: &NoticeFile) -> Value {
    json!({
        "id": file.id,
        "relativePath": file.relative_path,
        "path": file.path,
        "quality": file.quality,
        "qualityVersion": file.quality_version,
        "releaseGroup": file.release_group,
        "sceneName": file.scene_name,
        "indexerFlags": if file.indexer_flags.is_empty() {
            "0".to_owned()
        } else {
            file.indexer_flags.join(", ")
        },
        "size": file.size,
        "dateAdded": file.date_added,
        "languages": file.languages,
        "sourcePath": file.source_path,
        "recycleBinPath": file.recycle_bin_path,
    })
}

/// Radarr's `WebhookGrabbedRelease`: without a grab, the file's flags.
fn grabbed_release(notice: &Notice, file_flags: &[String]) -> Value {
    match &notice.release {
        Some(release) => json!({
            "releaseTitle": release.title,
            "indexer": release.indexer,
            "size": release.size,
            "indexerFlags": release.indexer_flags,
        }),
        None => json!({"size": 0, "indexerFlags": file_flags}),
    }
}

/// Radarr's payloads (`WebhookBase` at the Radarr reference; D166).
fn movie_message(notice: &Notice, found: &NoticeMovie, mut payload: Value) -> Option<Value> {
    let download = notice.download.clone().unwrap_or_default();
    let client = |payload: &mut Value| {
        payload["downloadClient"] = json!(download.client);
        payload["downloadClientType"] = json!(download.client_type);
        payload["downloadId"] = json!(download.download_id);
    };
    payload["movie"] = movie(found);
    match notice.event {
        Event::Grab => {
            let release = notice.release.clone().unwrap_or_default();
            payload["eventType"] = json!("Grab");
            payload["remoteMovie"] = remote_movie(found);
            payload["release"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "releaseGroup": release.release_group,
                "releaseTitle": release.title,
                "indexer": release.indexer,
                "size": release.size,
                "customFormatScore": release.custom_format_score,
                "customFormats": release.custom_formats,
                "languages": release.languages,
                "indexerFlags": release.indexer_flags,
            });
            client(&mut payload);
            payload["customFormatInfo"] =
                custom_format_info(&release.custom_formats, release.custom_format_score);
        }
        Event::Download | Event::Upgrade => {
            let new_file = notice.file.clone().unwrap_or_default();
            payload["eventType"] = json!("Download");
            payload["remoteMovie"] = remote_movie(found);
            payload["movieFile"] = movie_file(&new_file);
            payload["release"] = grabbed_release(notice, &new_file.indexer_flags);
            payload["isUpgrade"] = json!(notice.is_upgrade());
            client(&mut payload);
            payload["customFormatInfo"] =
                custom_format_info(&new_file.custom_formats, new_file.custom_format_score);
            if notice.is_upgrade() {
                payload["deletedFiles"] = json!(
                    notice
                        .replaced_files
                        .iter()
                        .map(movie_file)
                        .collect::<Vec<_>>()
                );
            }
        }
        Event::MovieAdded => {
            payload["eventType"] = json!("MovieAdded");
            payload["addMethod"] = json!(notice.add_method.as_deref().map(camel_case));
        }
        Event::MovieFileDelete | Event::MovieFileDeleteForUpgrade => {
            payload["eventType"] = json!("MovieFileDelete");
            payload["movieFile"] = movie_file(&notice.file.clone().unwrap_or_default());
            payload["deleteReason"] = json!(notice.delete_reason.as_deref().map(camel_case));
        }
        Event::MovieDelete => {
            payload["eventType"] = json!("MovieDelete");
            payload["deletedFiles"] = json!(notice.deleted_files);
            payload["movieFolderSize"] = json!(notice.movie_folder_size);
        }
        Event::Rename => {
            payload["eventType"] = json!("Rename");
            payload["renamedMovieFiles"] = json!(
                notice
                    .files
                    .iter()
                    .map(|renamed| {
                        let mut value = movie_file(renamed);
                        value["previousRelativePath"] = json!(renamed.previous_relative_path);
                        value["previousPath"] = json!(renamed.previous_path);
                        value
                    })
                    .collect::<Vec<_>>()
            );
        }
        Event::ManualInteractionRequired => {
            let release = notice.release.clone().unwrap_or_default();
            payload["eventType"] = json!("ManualInteractionRequired");
            payload["downloadInfo"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "title": notice.download_title,
                "size": notice.download_size.unwrap_or(0),
            });
            client(&mut payload);
            payload["downloadStatus"] = json!(notice.download_status);
            payload["downloadStatusMessages"] = json!(notice.status_messages);
            payload["customFormatInfo"] =
                custom_format_info(&release.custom_formats, release.custom_format_score);
            payload["release"] = grabbed_release(notice, &[]);
        }
        _ => return None,
    }
    Some(compact(payload))
}

/// The payload for `notice`, or `None` for an event this port doesn't send
/// yet. `application_url` is the general settings' Application URL
/// (upstream's `ConfigService.ApplicationUrl`, empty when unset).
pub(crate) fn message(
    notice: &Notice,
    instance_name: &str,
    application_url: &str,
) -> Option<Value> {
    let mut payload = json!({
        "instanceName": instance_name,
        "applicationUrl": application_url,
    });
    if let Some(found) = &notice.movie {
        return movie_message(notice, found, payload);
    }
    // Lidarr's failures name no artist: sent though it is gone.
    if notice.artist.is_some() || notice.event.is_lidarrs_own() {
        return crate::music_messages::webhook_payload(notice, payload);
    }
    let download = notice.download.clone().unwrap_or_default();
    match notice.event {
        Event::Grab => {
            let release = notice.release.clone().unwrap_or_default();
            payload["eventType"] = json!("Grab");
            payload["series"] = series(notice.series.as_ref()?);
            payload["episodes"] = json!(notice.episodes.iter().map(episode).collect::<Vec<_>>());
            payload["release"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "releaseGroup": release.release_group,
                "releaseTitle": release.title,
                "indexer": release.indexer,
                "size": release.size,
                "customFormatScore": release.custom_format_score,
                "customFormats": release.custom_formats,
                "languages": release.languages,
            });
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            payload["customFormatInfo"] =
                custom_format_info(&release.custom_formats, release.custom_format_score);
        }
        Event::Download | Event::Upgrade => {
            let new_file = notice.file.clone().unwrap_or_default();
            payload["eventType"] = json!("Download");
            payload["series"] = series(notice.series.as_ref()?);
            payload["episodes"] = json!(notice.episodes.iter().map(episode).collect::<Vec<_>>());
            payload["episodeFile"] = file(&new_file);
            payload["isUpgrade"] = json!(notice.is_upgrade());
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            payload["customFormatInfo"] =
                custom_format_info(&new_file.custom_formats, new_file.custom_format_score);
            if let Some(release) = &notice.release {
                payload["release"] = json!({
                    "releaseTitle": release.title,
                    "indexer": release.indexer,
                    "size": release.size,
                });
            }
            if notice.is_upgrade() {
                payload["deletedFiles"] =
                    json!(notice.replaced_files.iter().map(file).collect::<Vec<_>>());
            }
        }
        Event::ImportComplete => {
            let release = notice.release.clone().unwrap_or_default();
            // Upstream sends import complete with the import's event type.
            payload["eventType"] = json!("Download");
            payload["series"] = series(notice.series.as_ref()?);
            payload["episodes"] = json!(notice.episodes.iter().map(episode).collect::<Vec<_>>());
            payload["episodeFiles"] = json!(notice.files.iter().map(file).collect::<Vec<_>>());
            payload["release"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "releaseGroup": release.release_group,
                "releaseTitle": release.title,
                "indexer": release.indexer,
                "size": release.size,
            });
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            payload["sourcePath"] = json!(notice.source_path);
            payload["destinationPath"] = json!(notice.destination_path);
        }
        Event::EpisodeFileDelete | Event::EpisodeFileDeleteForUpgrade => {
            payload["eventType"] = json!("EpisodeFileDelete");
            payload["series"] = series(notice.series.as_ref()?);
            payload["episodes"] = json!(notice.episodes.iter().map(episode).collect::<Vec<_>>());
            payload["episodeFile"] = file(&notice.file.clone().unwrap_or_default());
            // Upstream's enum, camelCase as its other enums.
            payload["deleteReason"] = json!(notice.delete_reason.as_deref().map(camel_case));
        }
        Event::ManualInteractionRequired => {
            let release = notice.release.clone().unwrap_or_default();
            payload["eventType"] = json!("ManualInteractionRequired");
            if let Some(found) = &notice.series {
                payload["series"] = series(found);
            }
            payload["episodes"] = json!(notice.episodes.iter().map(episode).collect::<Vec<_>>());
            payload["downloadInfo"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "title": notice.download_title,
                "indexer": release.indexer,
                "size": notice.download_size.unwrap_or(0),
            });
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            payload["downloadStatus"] = json!(notice.download_status);
            payload["downloadStatusMessages"] = json!(notice.status_messages);
        }
        Event::Rename => {
            payload["eventType"] = json!("Rename");
            payload["series"] = series(notice.series.as_ref()?);
            payload["renamedEpisodeFiles"] = json!(
                notice
                    .files
                    .iter()
                    .map(|renamed| {
                        let mut value = file(renamed);
                        value["previousRelativePath"] = json!(renamed.previous_relative_path);
                        value["previousPath"] = json!(renamed.previous_path);
                        value
                    })
                    .collect::<Vec<_>>()
            );
        }
        Event::SeriesAdd => {
            payload["eventType"] = json!("SeriesAdd");
            payload["series"] = series(notice.series.as_ref()?);
        }
        Event::SeriesDelete => {
            payload["eventType"] = json!("SeriesDelete");
            payload["series"] = series(notice.series.as_ref()?);
            payload["deletedFiles"] = json!(notice.deleted_files);
        }
        Event::HealthIssue | Event::HealthRestored => {
            let health = notice.health.as_ref()?;
            payload["eventType"] = json!(if notice.event == Event::HealthIssue {
                "Health"
            } else {
                "HealthRestored"
            });
            payload["level"] = json!(health.kind);
            payload["message"] = json!(health.message);
            payload["type"] = json!(health.source);
            payload["wikiUrl"] = json!(health.wiki_url);
            // Upstream's health payloads have no application URL.
            if let Some(map) = payload.as_object_mut() {
                map.remove("applicationUrl");
            }
        }
        _ => return None,
    }
    Some(compact(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeHealth, NoticeRelease};

    #[test]
    fn a_grab_payload_has_upstreams_shape() {
        let mut notice = Notice::new(Event::Grab);
        notice.series = Some(NoticeSeries {
            id: 3,
            title: "Kim Possible".to_owned(),
            series_type: "standard".to_owned(),
            ..NoticeSeries::default()
        });
        notice.episodes = vec![NoticeEpisode {
            id: 9,
            season_number: 1,
            episode_number: 2,
            ..NoticeEpisode::default()
        }];
        notice.release = Some(NoticeRelease {
            title: "Kim.Possible.S01E02".to_owned(),
            quality: "HDTV-720p".to_owned(),
            quality_version: 1,
            ..NoticeRelease::default()
        });
        let payload = message(&notice, "Denkeeper", "https://media.example/sonarr").unwrap();
        assert_eq!(payload["eventType"], "Grab");
        assert_eq!(payload["instanceName"], "Denkeeper");
        assert_eq!(
            payload["applicationUrl"], "https://media.example/sonarr",
            "the configured Application URL, as WebhookBase sends it"
        );
        assert_eq!(payload["series"]["type"], "standard");
        assert!(payload["series"].get("imdbId").is_none(), "nulls left out");
        assert_eq!(payload["episodes"][0]["episodeNumber"], 2);
        assert_eq!(payload["release"]["releaseTitle"], "Kim.Possible.S01E02");
        assert_eq!(payload["customFormatInfo"]["customFormatScore"], 0);
    }

    #[test]
    fn a_rename_lists_each_file_with_its_old_path() {
        let mut notice = Notice::new(Event::Rename);
        notice.series = Some(NoticeSeries::default());
        notice.files = vec![NoticeFile {
            id: 4,
            relative_path: "Season 1/New.mkv".to_owned(),
            path: "/tv/Show/Season 1/New.mkv".to_owned(),
            previous_relative_path: Some("Season 1/Old.mkv".to_owned()),
            previous_path: Some("/tv/Show/Season 1/Old.mkv".to_owned()),
            ..NoticeFile::default()
        }];
        let payload = message(&notice, "Denkeeper", "").unwrap();
        assert_eq!(payload["eventType"], "Rename");
        let renamed = &payload["renamedEpisodeFiles"][0];
        assert_eq!(renamed["relativePath"], "Season 1/New.mkv");
        assert_eq!(renamed["previousRelativePath"], "Season 1/Old.mkv");
        assert_eq!(renamed["previousPath"], "/tv/Show/Season 1/Old.mkv");
    }

    #[test]
    fn health_payloads_name_the_level_and_check() {
        let mut notice = Notice::new(Event::HealthRestored);
        notice.health = Some(NoticeHealth {
            source: "IndexerStatusCheck".to_owned(),
            kind: "error".to_owned(),
            message: "All indexers are unavailable due to failures".to_owned(),
            wiki_url: Some("https://wiki.servarr.com/sonarr/system#x".to_owned()),
        });
        let payload = message(&notice, "Denkeeper", "").unwrap();
        assert_eq!(payload["eventType"], "HealthRestored");
        assert_eq!(payload["level"], "error");
        assert_eq!(payload["type"], "IndexerStatusCheck");
        assert!(
            payload.get("applicationUrl").is_none(),
            "a health payload without an application URL leaves it out: {payload}"
        );
    }

    #[test]
    fn delete_reasons_are_camel_case() {
        let mut notice = Notice::new(Event::EpisodeFileDelete);
        notice.series = Some(NoticeSeries::default());
        notice.delete_reason = Some("MissingFromDisk".to_owned());
        let payload = message(&notice, "x", "").unwrap();
        assert_eq!(payload["eventType"], "EpisodeFileDelete");
        assert_eq!(payload["deleteReason"], "missingFromDisk");
    }

    fn heist() -> NoticeMovie {
        NoticeMovie {
            id: 7,
            title: "Possible Heist".to_owned(),
            year: 2021,
            path: "/movies/Possible Heist (2021)".to_owned(),
            release_date: "2021-06-03".to_owned(),
            tmdb_id: 900_001,
            imdb_id: Some("tt9100010".to_owned()),
            tags: vec!["heist".to_owned()],
            ..NoticeMovie::default()
        }
    }

    #[test]
    fn movie_payloads_are_radarrs() {
        let mut grab = Notice::new(Event::Grab);
        grab.movie = Some(heist());
        grab.release = Some(NoticeRelease {
            title: "Possible.Heist.2021.1080p.WEB-DL-GRP".to_owned(),
            quality: "WEBDL-1080p".to_owned(),
            quality_version: 1,
            ..NoticeRelease::default()
        });
        let payload = message(&grab, "Denkeeper", "").unwrap();
        assert_eq!(payload["eventType"], "Grab");
        assert_eq!(
            payload["movie"]["folderPath"],
            "/movies/Possible Heist (2021)"
        );
        assert_eq!(payload["movie"]["releaseDate"], "2021-06-03");
        assert!(
            payload["movie"].get("filePath").is_none(),
            "a grab's movie has no file path: {payload}"
        );
        assert_eq!(payload["remoteMovie"]["tmdbId"], 900_001);
        assert_eq!(payload["release"]["indexerFlags"], json!([]));
        assert!(
            payload.get("series").is_none(),
            "a movie payload has no series: {payload}"
        );

        let mut import = Notice::new(Event::Download);
        import.movie = Some(heist());
        import.file = Some(NoticeFile {
            id: 3,
            relative_path: "Possible Heist (2021).mkv".to_owned(),
            ..NoticeFile::default()
        });
        import.replaced_files = vec![NoticeFile {
            recycle_bin_path: Some("/recycle/old.mkv".to_owned()),
            ..NoticeFile::default()
        }];
        let payload = message(&import, "Denkeeper", "").unwrap();
        assert_eq!(payload["eventType"], "Download");
        assert_eq!(payload["isUpgrade"], true);
        assert_eq!(payload["movieFile"]["indexerFlags"], "0");
        assert_eq!(payload["release"], json!({"size": 0, "indexerFlags": []}));
        assert_eq!(
            payload["deletedFiles"][0]["recycleBinPath"],
            "/recycle/old.mkv"
        );

        let mut added = Notice::new(Event::MovieAdded);
        added.movie = Some(heist());
        added.add_method = Some("List".to_owned());
        let payload = message(&added, "x", "").unwrap();
        assert_eq!(payload["eventType"], "MovieAdded");
        assert_eq!(payload["addMethod"], "list");

        let mut deleted = Notice::new(Event::MovieDelete);
        deleted.movie = Some(heist());
        deleted.deleted_files = true;
        deleted.movie_folder_size = Some(42);
        let payload = message(&deleted, "x", "").unwrap();
        assert_eq!(payload["movieFolderSize"], 42);

        let mut removed = Notice::new(Event::MovieFileDeleteForUpgrade);
        removed.movie = Some(heist());
        removed.delete_reason = Some("Upgrade".to_owned());
        let payload = message(&removed, "x", "").unwrap();
        assert_eq!(payload["eventType"], "MovieFileDelete");
        assert_eq!(payload["deleteReason"], "upgrade");
    }

    #[test]
    fn a_music_failure_is_sent_without_its_artist() {
        let mut failed = Notice::new(Event::DownloadFailure);
        failed.release = Some(NoticeRelease {
            title: "Band - Album (2001) [FLAC]".to_owned(),
            quality: "FLAC".to_owned(),
            ..NoticeRelease::default()
        });
        let payload = message(&failed, "x", "").unwrap();
        assert_eq!(payload["eventType"], "DownloadFailure", "{payload}");
        assert_eq!(payload["releaseTitle"], "Band - Album (2001) [FLAC]");
        assert!(
            Event::ImportFailure.is_lidarrs_own() && !Event::Grab.is_lidarrs_own(),
            "only Lidarr's own events"
        );
    }

    #[test]
    fn events_not_ported_yet_send_nothing() {
        assert!(
            message(&Notice::new(Event::Rename), "x", "").is_none(),
            "no series"
        );
    }
}
