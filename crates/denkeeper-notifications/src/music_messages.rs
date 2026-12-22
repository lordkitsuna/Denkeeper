//! Lidarr's messages for a music notice (D177): its titles
//! (`NotificationBase`), its `NotificationService` lines (for Telegram
//! and Emby / Jellyfin) and its Webhook payloads (`WebhookBase`), built
//! from a [`Notice`] with an artist.
// Ported from Lidarr's NotificationService.cs, NotificationBase.cs,
// ArtistDeleteMessage.cs, AlbumDeleteMessage.cs and
// Webhook/WebhookBase.cs with its payload classes (Copyright (c) Team
// Lidarr, GPLv3).

use serde_json::{Value, json};

use crate::events::Event;
use crate::notice::{Notice, NoticeAlbum, NoticeArtist, NoticeFile, NoticeTrack};

/// Lidarr's titles (`ALBUM_GRABBED_TITLE` and so on) for a music
/// notice; `None` for events without one. Health and update notices
/// carry no artist and keep the shared titles.
#[must_use]
pub fn title(event: Event) -> Option<&'static str> {
    Some(match event {
        Event::Grab => "Album Grabbed",
        Event::ReleaseImport => "Album Downloaded",
        Event::ArtistAdd => "Artist Added",
        Event::ArtistDelete => "Artist Deleted",
        Event::AlbumDelete => "Album Deleted",
        Event::DownloadFailure => "Download Failed",
        Event::ImportFailure => "Import Failed",
        Event::TrackRetag => "Track File Tags Updated",
        _ => return None,
    })
}

/// `ArtistDeleteMessage` / `AlbumDeleteMessage`'s `DeletedFilesMessage`.
#[must_use]
pub fn deleted_files_message(what: &str, deleted_files: bool) -> String {
    if deleted_files {
        format!("{what} removed and all files were deleted")
    } else {
        format!("{what} removed, files were not deleted")
    }
}

fn album_titles(albums: &[NoticeAlbum]) -> String {
    albums
        .iter()
        .map(|album| album.title.as_str())
        .collect::<Vec<_>>()
        .join(" + ")
}

/// Lidarr's `FormatMissing`.
fn or_missing(value: Option<&str>) -> &str {
    value
        .filter(|value| !value.trim().is_empty())
        .unwrap_or("<missing>")
}

/// Lidarr's message line for a music notice (`GetMessage`,
/// `GetAlbumDownloadMessage`, the delete messages,
/// `GetAlbumIncompleteImportMessage`, `GetTrackRetagMessage`); `None`
/// for events without one.
#[must_use]
pub fn message(notice: &Notice) -> Option<String> {
    let artist = notice.artist.as_ref();
    Some(match notice.event {
        Event::Grab => {
            let release = notice.release.as_ref()?;
            let proper = if release.quality_version > 1 {
                " Proper"
            } else {
                ""
            };
            format!(
                "{} - {} - [{}{proper}]",
                artist?.name,
                album_titles(&notice.albums),
                release.quality
            )
        }
        Event::ReleaseImport => format!(
            "{} - {} ({} Tracks Imported)",
            artist?.name,
            notice.albums.first()?.title,
            notice.files.len()
        ),
        Event::ArtistAdd => artist?.name.clone(),
        Event::ArtistDelete => format!(
            "{} - {}",
            artist?.name,
            deleted_files_message("Artist", notice.deleted_files)
        ),
        Event::AlbumDelete => format!(
            "{} - {}",
            notice.albums.first()?.title,
            deleted_files_message("Album", notice.deleted_files)
        ),
        Event::DownloadFailure => notice.failure_message.clone()?,
        Event::ImportFailure => format!(
            "Denkeeper failed to Import all tracks for {}",
            notice.download_title.as_deref().unwrap_or_default()
        ),
        // Lidarr's line, its " ? " between the values included.
        Event::TrackRetag => {
            let file = notice.file.as_ref()?;
            let changes: Vec<String> = notice
                .tag_changes
                .iter()
                .map(|change| {
                    format!(
                        "{}: {} ? {}",
                        change.field,
                        or_missing(change.old_value.as_deref()),
                        or_missing(change.new_value.as_deref())
                    )
                })
                .collect();
            format!("{}:\n{}", file.path, changes.join("\n"))
        }
        _ => return None,
    })
}

/// Lidarr's `WebhookArtist`. Images keep the remote URL only: Denkeeper's
/// own copies aren't served to others.
fn webhook_artist(artist: &NoticeArtist) -> Value {
    json!({
        "id": artist.id,
        "name": artist.name,
        "disambiguation": artist.disambiguation,
        "path": artist.path,
        "mbId": artist.foreign_artist_id,
        "type": artist.artist_type,
        "overview": artist.overview,
        "genres": artist.genres,
        "images": images(&artist.images),
        "tags": artist.tags,
    })
}

fn images(images: &[Value]) -> Vec<Value> {
    images
        .iter()
        .map(|image| json!({"coverType": image["coverType"], "remoteUrl": image["remoteUrl"]}))
        .collect()
}

/// Lidarr's `WebhookAlbum`.
fn webhook_album(album: &NoticeAlbum) -> Value {
    json!({
        "id": album.id,
        "mbId": album.foreign_album_id,
        "title": album.title,
        "disambiguation": album.disambiguation,
        "overview": album.overview,
        "albumType": album.album_type,
        "secondaryAlbumTypes": album.secondary_types,
        "releaseDate": album.release_date,
        "genres": album.genres,
        "images": images(&album.images),
    })
}

/// Lidarr's `WebhookTrack` (its quality fields left unset, as Lidarr's).
fn webhook_track(track: &NoticeTrack) -> Value {
    json!({
        "id": track.id,
        "title": track.title,
        "trackNumber": track.track_number,
        "qualityVersion": 0,
    })
}

/// Lidarr's `WebhookTrackFile`; a renamed one's `previousPath`.
fn webhook_track_file(file: &NoticeFile) -> Value {
    json!({
        "id": file.id,
        "path": file.path,
        "quality": file.quality,
        "qualityVersion": file.quality_version,
        "releaseGroup": file.release_group,
        "sceneName": file.scene_name,
        "size": file.size,
        "dateAdded": file.date_added,
        "previousPath": file.previous_path,
    })
}

/// Lidarr's Webhook payloads (`WebhookBase`) for a music notice; `None`
/// for events it doesn't send. `payload` holds the instance name and
/// application URL.
#[must_use]
pub(crate) fn webhook_payload(notice: &Notice, mut payload: Value) -> Option<Value> {
    let artist = notice.artist.as_ref().map(webhook_artist);
    let download = notice.download.clone().unwrap_or_default();
    let event_type = match notice.event {
        Event::Grab => {
            let release = notice.release.clone().unwrap_or_default();
            payload["artist"] = artist?;
            payload["albums"] = json!(notice.albums.iter().map(webhook_album).collect::<Vec<_>>());
            payload["release"] = json!({
                "quality": release.quality,
                "qualityVersion": release.quality_version,
                "releaseGroup": release.release_group,
                "releaseTitle": release.title,
                "indexer": release.indexer,
                "size": release.size,
                "customFormatScore": release.custom_format_score,
                "customFormats": release.custom_formats,
            });
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            "Grab"
        }
        Event::ReleaseImport | Event::ImportFailure => {
            // Lidarr's incomplete import says only the download's title.
            if notice.event == Event::ReleaseImport {
                payload["artist"] = json!(artist);
                payload["album"] = json!(notice.albums.first().map(webhook_album));
            }
            payload["tracks"] = json!(notice.tracks.iter().map(webhook_track).collect::<Vec<_>>());
            payload["trackFiles"] = json!(
                notice
                    .files
                    .iter()
                    .map(webhook_track_file)
                    .collect::<Vec<_>>()
            );
            payload["isUpgrade"] = json!(notice.is_upgrade());
            if notice.is_upgrade() {
                payload["deletedFiles"] = json!(
                    notice
                        .replaced_files
                        .iter()
                        .map(webhook_track_file)
                        .collect::<Vec<_>>()
                );
            }
            payload["downloadClient"] = json!(download.client);
            payload["downloadClientType"] = json!(download.client_type);
            payload["downloadId"] = json!(download.download_id);
            if notice.event == Event::ReleaseImport {
                "Download"
            } else {
                "ImportFailure"
            }
        }
        Event::DownloadFailure => {
            let release = notice.release.clone().unwrap_or_default();
            payload["downloadClient"] = json!(download.client);
            payload["downloadId"] = json!(download.download_id);
            payload["quality"] = json!(release.quality);
            payload["qualityVersion"] = json!(release.quality_version);
            payload["releaseTitle"] = json!(release.title);
            "DownloadFailure"
        }
        Event::Rename => {
            payload["artist"] = artist?;
            payload["renamedTrackFiles"] = json!(
                notice
                    .files
                    .iter()
                    .map(webhook_track_file)
                    .collect::<Vec<_>>()
            );
            "Rename"
        }
        Event::TrackRetag => {
            payload["artist"] = artist?;
            payload["trackFile"] = webhook_track_file(notice.file.as_ref()?);
            "Retag"
        }
        Event::ArtistAdd => {
            payload["artist"] = artist?;
            "ArtistAdd"
        }
        Event::ArtistDelete => {
            payload["artist"] = artist?;
            payload["deletedFiles"] = json!(notice.deleted_files);
            "ArtistDelete"
        }
        Event::AlbumDelete => {
            payload["artist"] = artist?;
            payload["album"] = webhook_album(notice.albums.first()?);
            payload["deletedFiles"] = json!(notice.deleted_files);
            "AlbumDelete"
        }
        _ => return None,
    };
    payload["eventType"] = json!(event_type);
    Some(crate::webhook_messages::compact(payload))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notice::{NoticeDownload, NoticeRelease, NoticeTagChange};

    fn sample(event: Event) -> Notice {
        let mut notice = Notice::new(event);
        notice.artist = Some(NoticeArtist {
            id: 4,
            name: "Made Up Band".to_owned(),
            path: "/music/Made Up Band".to_owned(),
            foreign_artist_id: "mbid-artist".to_owned(),
            artist_type: Some("Group".to_owned()),
            genres: vec!["Rock".to_owned()],
            images: vec![json!({"coverType": "fanart", "remoteUrl": "https://f"})],
            tags: vec!["loud".to_owned()],
            ..NoticeArtist::default()
        });
        notice.albums = vec![NoticeAlbum {
            id: 7,
            foreign_album_id: "mbid-album".to_owned(),
            title: "First Album".to_owned(),
            album_type: "Album".to_owned(),
            images: vec![json!({"coverType": "cover", "remoteUrl": "https://c"})],
            rating: Some(8.5),
            ..NoticeAlbum::default()
        }];
        notice
    }

    fn track_file(id: i32, size: i64) -> NoticeFile {
        NoticeFile {
            id,
            path: format!("/music/Made Up Band/First Album/0{id} - Song.flac"),
            quality: "FLAC".to_owned(),
            quality_version: 1,
            release_group: Some("GRP".to_owned()),
            size,
            ..NoticeFile::default()
        }
    }

    #[test]
    fn lines_are_lidarrs() {
        let mut grab = sample(Event::Grab);
        grab.albums.push(NoticeAlbum {
            title: "Second".to_owned(),
            ..NoticeAlbum::default()
        });
        grab.release = Some(NoticeRelease {
            quality: "MP3-320".to_owned(),
            quality_version: 2,
            ..NoticeRelease::default()
        });
        assert_eq!(
            message(&grab).as_deref(),
            Some("Made Up Band - First Album + Second - [MP3-320 Proper]")
        );
        let mut import = sample(Event::ReleaseImport);
        import.files = vec![track_file(1, 10), track_file(2, 20)];
        assert_eq!(
            message(&import).as_deref(),
            Some("Made Up Band - First Album (2 Tracks Imported)")
        );
        let mut deleted = sample(Event::ArtistDelete);
        deleted.deleted_files = true;
        assert_eq!(
            message(&deleted).as_deref(),
            Some("Made Up Band - Artist removed and all files were deleted")
        );
        assert_eq!(
            message(&sample(Event::AlbumDelete)).as_deref(),
            Some("First Album - Album removed, files were not deleted")
        );
        let mut retag = sample(Event::TrackRetag);
        retag.file = Some(track_file(1, 10));
        retag.tag_changes = vec![
            NoticeTagChange {
                field: "Title".to_owned(),
                old_value: Some("Wrong".to_owned()),
                new_value: Some("Song".to_owned()),
            },
            NoticeTagChange {
                field: "Year".to_owned(),
                old_value: None,
                new_value: Some("2001".to_owned()),
            },
        ];
        assert_eq!(
            message(&retag).as_deref(),
            Some(
                "/music/Made Up Band/First Album/01 - Song.flac:\n\
                 Title: Wrong ? Song\nYear: <missing> ? 2001"
            )
        );
        let mut failed = sample(Event::ImportFailure);
        failed.download_title = Some("Made.Up.Band-First.Album-FLAC".to_owned());
        assert_eq!(
            message(&failed).as_deref(),
            Some("Denkeeper failed to Import all tracks for Made.Up.Band-First.Album-FLAC")
        );
        assert_eq!(message(&sample(Event::Rename)), None);
    }

    #[test]
    fn webhook_payloads_are_lidarrs() {
        let base = || json!({"instanceName": "Denkeeper", "applicationUrl": ""});
        let mut grab = sample(Event::Grab);
        grab.release = Some(NoticeRelease {
            title: "Made.Up.Band-First.Album-FLAC".to_owned(),
            quality: "FLAC".to_owned(),
            quality_version: 1,
            size: 300,
            ..NoticeRelease::default()
        });
        grab.download = Some(NoticeDownload {
            client: Some("Transmission".to_owned()),
            client_type: Some("Transmission".to_owned()),
            download_id: Some("HASH".to_owned()),
        });
        let payload = webhook_payload(&grab, base()).unwrap();
        assert_eq!(payload["eventType"], "Grab");
        assert_eq!(
            payload["artist"],
            json!({"id": 4, "name": "Made Up Band", "path": "/music/Made Up Band",
                   "mbId": "mbid-artist", "type": "Group", "genres": ["Rock"],
                   "images": [{"coverType": "fanart", "remoteUrl": "https://f"}],
                   "tags": ["loud"]})
        );
        assert_eq!(payload["albums"][0]["mbId"], "mbid-album");
        assert_eq!(payload["albums"][0]["secondaryAlbumTypes"], json!([]));
        assert_eq!(
            payload["release"],
            json!({"quality": "FLAC", "qualityVersion": 1,
                   "releaseTitle": "Made.Up.Band-First.Album-FLAC", "size": 300,
                   "customFormatScore": 0, "customFormats": []})
        );
        assert_eq!(payload["downloadId"], "HASH");

        let mut import = sample(Event::ReleaseImport);
        import.files = vec![track_file(1, 10)];
        import.replaced_files = vec![track_file(9, 5)];
        import.tracks = vec![NoticeTrack {
            id: 11,
            title: "Song".to_owned(),
            track_number: "1".to_owned(),
        }];
        let payload = webhook_payload(&import, base()).unwrap();
        assert_eq!(payload["eventType"], "Download");
        assert_eq!(payload["album"]["title"], "First Album");
        assert_eq!(
            payload["tracks"],
            json!([{"id": 11, "title": "Song", "trackNumber": "1", "qualityVersion": 0}])
        );
        assert_eq!(payload["trackFiles"][0]["releaseGroup"], "GRP");
        assert_eq!(payload["isUpgrade"], true);
        assert_eq!(payload["deletedFiles"][0]["id"], 9);

        let mut renamed = sample(Event::Rename);
        let mut file = track_file(1, 10);
        file.previous_path = Some("/music/old.flac".to_owned());
        renamed.files = vec![file];
        let payload = webhook_payload(&renamed, base()).unwrap();
        assert_eq!(payload["eventType"], "Rename");
        assert_eq!(
            payload["renamedTrackFiles"][0]["previousPath"],
            "/music/old.flac"
        );

        let mut deleted = sample(Event::AlbumDelete);
        deleted.deleted_files = true;
        let payload = webhook_payload(&deleted, base()).unwrap();
        assert_eq!(
            (
                &payload["eventType"],
                &payload["album"]["id"],
                &payload["deletedFiles"]
            ),
            (&json!("AlbumDelete"), &json!(7), &json!(true))
        );
    }
}
