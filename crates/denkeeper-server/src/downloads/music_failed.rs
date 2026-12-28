//! Failing a music download (Lidarr's `FailedDownloadService` with the
//! `DownloadFailedEvent` handlers of `BlocklistService`,
//! `EntityHistoryService`, `RedownloadFailedDownloadService` and
//! `DownloadEventHub`; D177): one transaction for the blocklist row, a
//! `downloadFailed` row per album, the tracked state and the search that
//! replaces it, then the client removes the download. Ported from
//! Lidarr (GPLv3, Copyright Team Lidarr).

use chrono::{DateTime, Utc};
use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, NewCommand};
use denkeeper_db::downloads::{self, DownloadClientRow, TrackedDownload, TrackedState};
use denkeeper_db::music::{
    self, MusicHistoryEvent, MusicHistoryRow, NewMusicBlocklist, NewMusicHistory,
};
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_notifications::{Event, NoticeDownload, NoticeRelease};
use denkeeper_parser::music_quality::MusicQuality;
use denkeeper_parser::music_title_parser::parse_album_title;
use denkeeper_profiles::DownloadProtocol;
use denkeeper_profiles::Library;
use serde_json::{Map, Value, json};

use crate::downloads::failed_common::{
    failure_message, from_interactive_search, redownload_allowed, remove_download,
    remove_failed_from_client, search_command, text,
};
use crate::music_search::music_grab::music_flag_bits;
use crate::notifications::notice_builder;

/// One failed music download: the grab (or the history row a user marked
/// failed), the albums it was for and, when it is in a client, its
/// tracked row.
pub struct FailedMusicDownload<'a> {
    pub event: &'a MusicHistoryRow,
    /// Lidarr's `GetAlbumIds`: every album grabbed under the download id.
    pub album_ids: Vec<i32>,
    /// The tracked download the failure came with (Lidarr's
    /// `TrackedDownload` on the event): its hash, client and size.
    pub tracked: Option<&'a TrackedDownload>,
    /// A tracked row to leave the queue as failed.
    pub failed_row: Option<i32>,
    pub message: String,
    /// Lidarr's `SkipRedownload`.
    pub skip_redownload: bool,
    /// Lidarr's `DownloadEventHub`: the client removes it, when its
    /// settings say so.
    pub remove_from_client: bool,
}

/// Lidarr's `GetGrabbedHistory` and `GetAlbumIds`: the download's grabs,
/// newest first, and their albums, each once.
///
/// # Errors
/// The database's.
pub async fn grabbed_history(
    pool: &PgPool,
    download_id: &str,
) -> Result<(Vec<MusicHistoryRow>, Vec<i32>), sqlx::Error> {
    let grabs = music::music_grabs_of_download(pool, download_id).await?;
    let album_ids = album_ids_of(&grabs);
    Ok((grabs, album_ids))
}

pub(crate) fn album_ids_of(events: &[MusicHistoryRow]) -> Vec<i32> {
    let mut ids = Vec::new();
    for id in events.iter().filter_map(|event| event.album_id) {
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    ids
}

/// Lidarr's `UsenetBlocklist` and `TorrentBlocklist`: a row for the grab's
/// protocol; none for a protocol neither knows.
#[must_use]
pub fn music_blocklist_row(failed: &FailedMusicDownload<'_>) -> Option<NewMusicBlocklist> {
    let event = failed.event;
    let empty = Map::new();
    let data = event.data.as_object().unwrap_or(&empty);
    let protocol = match text(data, "protocol") {
        Some("UsenetDownloadProtocol") => "usenet",
        Some("TorrentDownloadProtocol") => "torrent",
        _ => return None,
    };
    Some(NewMusicBlocklist {
        artist_id: event.artist_id,
        album_ids: failed.album_ids.clone(),
        source_title: event.source_title.clone(),
        quality_id: event.quality_id,
        revision_version: event.revision_version,
        revision_real: event.revision_real,
        revision_is_repack: event.revision_is_repack,
        published_date: text(data, "publishedDate")
            .and_then(|date| DateTime::parse_from_rfc3339(date).ok())
            .map(|date| date.with_timezone(&Utc)),
        size: Some(
            text(data, "size")
                .and_then(|size| size.parse().ok())
                .unwrap_or(0),
        ),
        protocol: protocol.to_owned(),
        indexer: text(data, "indexer").map(str::to_owned),
        indexer_flags: text(data, "indexerFlags").map_or(0, music_flag_bits),
        message: Some(failed.message.clone()),
        torrent_info_hash: match failed.tracked {
            Some(tracked)
                if protocol == "torrent" && tracked.protocol == DownloadProtocol::Torrent =>
            {
                Some(tracked.view.download_id.clone())
            }
            _ if protocol == "torrent" => text(data, "torrentInfoHash").map(str::to_owned),
            _ => None,
        },
    })
}

/// Lidarr's `EntityHistoryService.Handle(DownloadFailedEvent)`: one row
/// per album.
fn failed_history(failed: &FailedMusicDownload<'_>) -> Vec<NewMusicHistory> {
    let event = failed.event;
    let empty = Map::new();
    let data = event.data.as_object().unwrap_or(&empty);
    let tracked = failed.tracked;
    let mut out = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            out.insert(key.to_owned(), Value::String(value));
        }
    };
    put(
        "downloadClient",
        text(data, "downloadClient").map(str::to_owned),
    );
    put("message", Some(failed.message.clone()));
    put(
        "releaseGroup",
        tracked
            .and_then(|tracked| parse_album_title(&tracked.view.title))
            .and_then(|parsed| parsed.release_group)
            .or_else(|| text(data, "releaseGroup").map(str::to_owned)),
    );
    put(
        "size",
        tracked
            .map(|tracked| tracked.view.total_size.to_string())
            .or_else(|| text(data, "size").map(str::to_owned)),
    );
    put(
        "indexer",
        tracked
            .and_then(|tracked| tracked.indexer.clone())
            .or_else(|| text(data, "indexer").map(str::to_owned)),
    );
    let data = Value::Object(out);
    failed
        .album_ids
        .iter()
        .map(|album_id| NewMusicHistory {
            artist_id: event.artist_id,
            album_id: Some(*album_id),
            track_id: None,
            event_type: MusicHistoryEvent::DownloadFailed,
            quality_id: event.quality_id,
            revision_version: event.revision_version,
            revision_real: event.revision_real,
            revision_is_repack: event.revision_is_repack,
            source_title: event.source_title.clone(),
            download_id: event.download_id.clone(),
            data: data.clone(),
        })
        .collect()
}

/// Lidarr's `RedownloadFailedDownloadService`: one album searched alone,
/// every album of the artist as an artist search, else the albums.
async fn redownload_command(
    pool: &PgPool,
    failed: &FailedMusicDownload<'_>,
) -> Result<Option<NewCommand>, sqlx::Error> {
    let artist_id = failed.event.artist_id;
    let (name, body) = match failed.album_ids.as_slice() {
        [] => return Ok(None),
        [album_id] => (
            command_names::ALBUM_SEARCH,
            json!({ "albumIds": [album_id] }),
        ),
        album_ids => {
            let of_artist = music::artist_album_matches(pool, artist_id).await?.len();
            if album_ids.len() == of_artist {
                (
                    command_names::ARTIST_SEARCH,
                    json!({ "artistId": artist_id }),
                )
            } else {
                (
                    command_names::ALBUM_SEARCH,
                    json!({ "albumIds": album_ids }),
                )
            }
        }
    };
    Ok(Some(search_command(name, body)))
}

/// Fails the download as one transaction, then asks the client to remove
/// it when its settings say so (best effort, as the shows': D26).
///
/// # Errors
/// A database error; nothing was written then.
pub async fn mark_music_failed(
    pool: &PgPool,
    failed: &FailedMusicDownload<'_>,
) -> Result<(), sqlx::Error> {
    let interactive = from_interactive_search(&failed.event.data);
    let allowed = redownload_allowed(pool, interactive).await?;
    let redownload = if !failed.skip_redownload && allowed {
        redownload_command(pool, failed).await?
    } else {
        None
    };
    let mut connection = pool.acquire().await?;
    let mut transaction = connection.begin().await?;
    if let Some(row) = music_blocklist_row(failed) {
        row.insert(&mut transaction).await?;
    }
    for row in failed_history(failed) {
        row.insert(&mut transaction).await?;
    }
    if let Some(id) = failed.failed_row {
        downloads::set_tracked_state(&mut *transaction, id, TrackedState::Failed).await?;
    }
    if let Some(command) = &redownload {
        commands::push_in(&mut transaction, command).await?;
    }
    // Lidarr's notification reads the tracked download's artist: a
    // download marked failed from history, without one, has none.
    if failed.tracked.is_some() {
        let event = failed.event;
        let mut notice = notice_builder::artist_notice(
            &mut transaction,
            Event::DownloadFailure,
            event.artist_id,
            &failed.album_ids,
        )
        .await?;
        notice.release = Some(NoticeRelease {
            title: event.source_title.clone(),
            quality: MusicQuality::find_by_id(event.quality_id)
                .map(|quality| quality.name.to_owned())
                .unwrap_or_default(),
            quality_version: i32::from(event.revision_version),
            ..NoticeRelease::default()
        });
        notice.download = Some(NoticeDownload {
            client: event.data["downloadClient"].as_str().map(str::to_owned),
            client_type: None,
            download_id: event.download_id.clone(),
        });
        notice.failure_message = Some(failed.message.clone());
        notice_builder::queue_for_music(&mut transaction, &notice).await?;
    }
    transaction.commit().await?;
    tracing::info!(title = %failed.event.source_title, message = %failed.message, "music download marked failed");
    if let Some(tracked) = failed.tracked.filter(|_| failed.remove_from_client) {
        remove_failed_from_client(pool, tracked, Library::Music).await;
    }
    Ok(())
}

/// Removes a download and its data from a music client.
///
/// # Errors
/// The client's, as text.
pub async fn remove_from(client: &DownloadClientRow, download_id: &str) -> Result<(), String> {
    remove_download(client, download_id, Library::Music).await
}

/// Lidarr's `ProcessFailed`: each of the client's `failedPending`
/// downloads Denkeeper grabbed is failed, blocklisted and replaced. The
/// message is the client's for a failed item that gives one.
///
/// # Errors
/// A database error.
pub async fn process_failed_music(pool: &PgPool, client_id: i32) -> Result<usize, sqlx::Error> {
    let mut failed = 0;
    for tracked in
        downloads::tracked_downloads_in_state(pool, client_id, TrackedState::FailedPending).await?
    {
        let (grabs, album_ids) = grabbed_history(pool, &tracked.view.download_id).await?;
        let Some(grab) = grabs.first() else {
            crate::downloads::failed_common::warn_no_grab_history(pool, &tracked).await?;
            continue;
        };
        let message = failure_message(&tracked);
        mark_music_failed(
            pool,
            &FailedMusicDownload {
                event: grab,
                album_ids,
                tracked: Some(&tracked),
                failed_row: Some(tracked.id),
                message,
                skip_redownload: false,
                remove_from_client: true,
            },
        )
        .await?;
        failed += 1;
    }
    Ok(failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(album_id: Option<i32>, protocol: &str) -> MusicHistoryRow {
        MusicHistoryRow {
            id: 1,
            artist_id: 7,
            album_id,
            track_id: None,
            event_type: MusicHistoryEvent::Grabbed,
            date: Utc::now(),
            quality_id: 6,
            revision_version: 1,
            revision_real: 0,
            revision_is_repack: false,
            source_title: "Band - Album (2001) [FLAC]".to_owned(),
            download_id: Some("abc".to_owned()),
            data: json!({
                "protocol": protocol,
                "size": "1000",
                "indexer": "Feed",
                "publishedDate": "2026-12-01T10:00:00Z",
                "indexerFlags": "Freeleech, Internal",
                "torrentInfoHash": "hash",
                "downloadClient": "Transmission",
            }),
        }
    }

    fn failed<'a>(event: &'a MusicHistoryRow, album_ids: Vec<i32>) -> FailedMusicDownload<'a> {
        FailedMusicDownload {
            event,
            album_ids,
            tracked: None,
            failed_row: None,
            message: "Manually marked as failed".to_owned(),
            skip_redownload: false,
            remove_from_client: false,
        }
    }

    #[test]
    fn rows_follow_lidarrs_handlers() {
        let usenet = event(Some(3), "UsenetDownloadProtocol");
        let row = music_blocklist_row(&failed(&usenet, vec![3, 4])).unwrap();
        assert_eq!(row.protocol, "usenet");
        assert_eq!(row.album_ids, [3, 4]);
        assert_eq!(row.size, Some(1000));
        assert_eq!(row.indexer_flags, 9);
        assert_eq!(row.torrent_info_hash, None);
        assert!(
            row.published_date.is_some(),
            "the failed release's publish date is kept"
        );
        let torrent = event(Some(3), "TorrentDownloadProtocol");
        let row = music_blocklist_row(&failed(&torrent, vec![3])).unwrap();
        assert_eq!(row.torrent_info_hash.as_deref(), Some("hash"));
        let unknown = event(Some(3), "Other");
        assert!(
            music_blocklist_row(&failed(&unknown, vec![3])).is_none(),
            "an unknown protocol makes no blocklist row"
        );

        let history = failed_history(&failed(&usenet, vec![3, 4]));
        assert_eq!(history.len(), 2);
        assert_eq!(history[1].album_id, Some(4));
        assert_eq!(history[0].data["downloadClient"], "Transmission");
        assert_eq!(history[0].data["message"], "Manually marked as failed");
        assert_eq!(history[0].data["size"], "1000");
        assert_eq!(history[0].data["indexer"], "Feed");

        let grabs = [
            event(Some(3), "x"),
            event(Some(4), "x"),
            event(Some(3), "x"),
            event(None, "x"),
        ];
        assert_eq!(album_ids_of(&grabs), [3, 4]);
    }
}
