//! Webhook payloads per event (upstream's `WebhookBase`: `BuildOnGrab`,
//! `BuildOnDownload`, `BuildOnRenamePayload`, `BuildOnSeriesAdd`,
//! `BuildOnSeriesDelete`,
//! `BuildHealthPayload`, `BuildHealthRestoredPayload`), built from a
//! [`Notice`]. Property names are camelCase and absent values are left out,
//! as upstream's serializer writes them; `eventType` keeps upstream's
//! PascalCase names.

use serde_json::{Map, Value, json};

use crate::events::Event;
use crate::notice::{Notice, NoticeEpisode, NoticeFile, NoticeSeries};

/// Drops `null` members, as upstream's `NullValueHandling.Ignore`.
fn compact(value: Value) -> Value {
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

/// The payload for `notice`, or `None` for an event this port doesn't send
/// yet.
pub(crate) fn message(notice: &Notice, instance_name: &str) -> Option<Value> {
    let mut payload = json!({
        "instanceName": instance_name,
        "applicationUrl": "",
    });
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
        let payload = message(&notice, "sonarr-rs").unwrap();
        assert_eq!(payload["eventType"], "Grab");
        assert_eq!(payload["instanceName"], "sonarr-rs");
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
        let payload = message(&notice, "sonarr-rs").unwrap();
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
        let payload = message(&notice, "sonarr-rs").unwrap();
        assert_eq!(payload["eventType"], "HealthRestored");
        assert_eq!(payload["level"], "error");
        assert_eq!(payload["type"], "IndexerStatusCheck");
        assert!(payload.get("applicationUrl").is_none());
    }

    #[test]
    fn delete_reasons_are_camel_case() {
        let mut notice = Notice::new(Event::EpisodeFileDelete);
        notice.series = Some(NoticeSeries::default());
        notice.delete_reason = Some("MissingFromDisk".to_owned());
        let payload = message(&notice, "x").unwrap();
        assert_eq!(payload["eventType"], "EpisodeFileDelete");
        assert_eq!(payload["deleteReason"], "missingFromDisk");
    }

    #[test]
    fn events_not_ported_yet_send_nothing() {
        assert!(
            message(&Notice::new(Event::Rename), "x").is_none(),
            "no series"
        );
    }
}
