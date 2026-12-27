//! Grabbing a music release (Lidarr's `DownloadService.DownloadReport`;
//! D177): one of the music's clients chosen as for the shows and movies,
//! the release handed over, then the tracked download with its albums
//! and a `grabbed` history row per album (Lidarr's
//! `EntityHistoryService.Handle(AlbumGrabbedEvent)`), in one transaction.
//! Seed goals come from the music indexer.

use chrono::{NaiveDate, Utc};
use denkeeper_db::downloads::{self, DownloadClientRow, MusicGrab};
use denkeeper_db::indexers;
use denkeeper_db::music::{MusicHistoryEvent, NewMusicHistory};
use denkeeper_db::sqlx::PgPool;
use denkeeper_download::{AddRequest, SeedGoal};
use denkeeper_indexers::{DownloadProtocol, NewznabSettings};
use denkeeper_notifications::{Event, NoticeDownload, NoticeRelease};
use denkeeper_profiles::Library;
use serde_json::{Map, Value};

use crate::client_cache;
use crate::music_search::music_decision::MusicDecision;
use crate::notifications::notice_builder;
use crate::search::grab::{
    BlocklistOwner, GrabError, ReleaseSource, choose_clients, ensure_hash_not_blocklisted,
    plan_grab, release_source, send_release,
};

/// Lidarr's `IndexerFlags`, by bit.
const FLAGS: [(i32, &str); 7] = [
    (1, "Freeleech"),
    (2, "Halfleech"),
    (4, "DoubleUpload"),
    (8, "Internal"),
    (16, "Scene"),
    (32, "Freeleech75"),
    (64, "Freeleech25"),
];

/// What to grab, for which artist and albums.
#[derive(Debug, Clone)]
pub struct MusicGrabRequest {
    pub decision: MusicDecision,
    pub artist_id: i32,
    /// In the release's order; never empty.
    pub album_ids: Vec<i32>,
    /// The client the user picked, else chosen as Lidarr.
    pub download_client_id: Option<i32>,
    /// The artist's tags, for choosing a client.
    pub artist_tags: Vec<i32>,
    /// Lidarr's `IsRecentAlbum`: the client's recent priority.
    pub recent: bool,
    pub source: ReleaseSource,
}

/// Lidarr's `IsRecentAlbum`: an album released in the last 14 days, or
/// later.
#[must_use]
pub fn is_recent_album(release_dates: &[Option<NaiveDate>], today: NaiveDate) -> bool {
    let since = today - chrono::Duration::days(14);
    release_dates
        .iter()
        .any(|date| date.is_some_and(|date| date >= since))
}

/// Lidarr's flag names, as .NET writes a `[Flags]` enum: `0` without any.
#[must_use]
pub fn music_flag_names(bits: i32) -> String {
    if bits == 0 {
        return "0".to_owned();
    }
    FLAGS
        .iter()
        .filter(|(bit, _)| bits & bit == *bit)
        .map(|(_, name)| *name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Bits from [`music_flag_names`]' text, a number, or names case
/// ignored; 0 for anything else (Lidarr's `Enum.TryParse`).
#[must_use]
pub fn music_flag_bits(text: &str) -> i32 {
    if let Ok(bits) = text.trim().parse::<i32>() {
        return bits;
    }
    let mut bits = 0;
    for name in text.split(',') {
        match FLAGS
            .iter()
            .find(|(_, flag)| flag.eq_ignore_ascii_case(name.trim()))
        {
            Some((bit, _)) => bits |= bit,
            None => return 0,
        }
    }
    bits
}

/// Sends the release to one of the music's clients and records the grab.
/// Returns the download id (empty for a blackhole).
///
/// # Errors
/// [`GrabError`]: the release couldn't be fetched, no client took it, or
/// the database's.
pub async fn grab_music(pool: &PgPool, request: &MusicGrabRequest) -> Result<String, GrabError> {
    let release = &request.decision.release;
    let protocol = release.protocol.as_str();
    let clients = choose_clients(
        pool,
        Library::Music,
        request.download_client_id,
        protocol,
        request.decision.source.id,
        &request.artist_tags,
    )
    .await?;
    if clients.is_empty() {
        return Err(GrabError::Client(format!(
            "No {protocol} download client available"
        )));
    }
    if crate::dry_run::active() {
        return Err(plan_grab(
            pool,
            Library::Music,
            release,
            &request.decision.source.name,
            &clients,
        )
        .await);
    }
    let (source, hash, file_name) = release_source(
        pool,
        request.decision.source.id,
        release,
        &clients,
        Library::Music,
    )
    .await?;
    ensure_hash_not_blocklisted(
        pool,
        release,
        request.source,
        request.decision.source.id,
        BlocklistOwner::Artist(request.artist_id),
        &hash,
    )
    .await?;
    let add = AddRequest {
        hash,
        source,
        recent: request.recent,
        seed: seed_goal(pool, &request.decision).await?,
        file_name,
        // Lidarr's clients don't tag downloads.
        series_tag_labels: Vec::new(),
    };
    let (client, download_id) = send_release(&clients, Library::Music, release, &add).await?;
    record(pool, request, &client, &download_id).await?;
    Ok(download_id)
}

/// Lidarr's `SeedConfigProvider`: the music indexer's seed ratio and time,
/// its discography seed time for a discography.
async fn seed_goal(pool: &PgPool, decision: &MusicDecision) -> Result<SeedGoal, GrabError> {
    if decision.release.protocol != DownloadProtocol::Torrent {
        return Ok(SeedGoal::default());
    }
    let Some(row) = indexers::indexer(pool, Library::Music, decision.source.id).await? else {
        return Ok(SeedGoal::default());
    };
    let Ok(indexer) = client_cache::music_indexer(
        row.id,
        &row.definition.implementation,
        &row.definition.settings,
    ) else {
        return Ok(SeedGoal::default());
    };
    let discography = decision
        .parsed
        .as_ref()
        .is_some_and(|parsed| parsed.discography);
    Ok(seed_goal_of(indexer.settings(), discography))
}

/// Lidarr's `GetSeedConfiguration(indexerId, discography)`: the ratio
/// either way, the discography seed time for a discography (empty leaves
/// the client's own, not the plain seed time).
fn seed_goal_of(settings: &NewznabSettings, discography: bool) -> SeedGoal {
    let idle_minutes = if discography {
        settings.discography_seed_time
    } else {
        settings.seed_time
    };
    SeedGoal {
        ratio: settings.seed_ratio,
        idle_minutes,
    }
}

/// The tracked download and a history row per album, together. A
/// blackhole gives no download id: only the history rows (as the shows',
/// D82).
async fn record(
    pool: &PgPool,
    request: &MusicGrabRequest,
    client: &DownloadClientRow,
    download_id: &str,
) -> Result<(), GrabError> {
    let decision = &request.decision;
    let release = &decision.release;
    let mut transaction = pool.begin().await?;
    let tracked = !download_id.is_empty();
    if tracked {
        downloads::record_music_grab(
            &mut transaction,
            &MusicGrab {
                download_client_id: client.id,
                download_id: download_id.to_owned(),
                protocol: release.protocol,
                title: release.title.clone(),
                indexer: decision.source.name.clone(),
                artist_id: request.artist_id,
                album_ids: request.album_ids.clone(),
            },
        )
        .await?;
    }
    let quality = &decision.quality;
    let data = Value::Object(history_data(request, client));
    for album_id in &request.album_ids {
        NewMusicHistory {
            artist_id: request.artist_id,
            album_id: Some(*album_id),
            track_id: None,
            event_type: MusicHistoryEvent::Grabbed,
            quality_id: quality.quality.id,
            revision_version: revision_part(quality.revision.version),
            revision_real: revision_part(quality.revision.real),
            revision_is_repack: quality.revision.is_repack,
            source_title: release.title.clone(),
            download_id: tracked.then(|| download_id.to_owned()),
            data: data.clone(),
        }
        .insert(&mut transaction)
        .await?;
    }
    let mut notice = notice_builder::artist_notice(
        &mut transaction,
        Event::Grab,
        request.artist_id,
        &request.album_ids,
    )
    .await?;
    notice.release = Some(NoticeRelease {
        title: release.title.clone(),
        indexer: Some(decision.source.name.clone()),
        size: release.size,
        quality: quality.quality.name.to_owned(),
        quality_version: quality.revision.version,
        release_group: decision
            .parsed
            .as_ref()
            .and_then(|parsed| parsed.release_group.clone()),
        custom_formats: decision
            .custom_formats
            .iter()
            .map(|(_, name)| name.clone())
            .collect(),
        custom_format_score: decision.custom_format_score,
        ..NoticeRelease::default()
    });
    notice.download = Some(NoticeDownload {
        client: Some(client.definition.name.clone()),
        client_type: Some(client.definition.implementation.clone()),
        download_id: tracked.then(|| download_id.to_owned()),
    });
    notice_builder::queue(&mut transaction, &notice).await?;
    transaction.commit().await?;
    Ok(())
}

fn revision_part(value: i32) -> i16 {
    i16::try_from(value).unwrap_or(i16::MAX)
}

/// Lidarr's grabbed history data, camelCase as its API shows it; absent
/// values are left out. `protocol` is Lidarr's class name.
fn history_data(request: &MusicGrabRequest, client: &DownloadClientRow) -> Map<String, Value> {
    let decision = &request.decision;
    let release = &decision.release;
    let parsed = decision.parsed.as_ref();
    let age = Utc::now() - release.publish_date;
    let mut data = Map::new();
    let mut put = |key: &str, value: Option<String>| {
        if let Some(value) = value {
            data.insert(key.to_owned(), Value::String(value));
        }
    };
    put("indexer", Some(decision.source.name.clone()));
    put("nzbInfoUrl", release.info_url.clone());
    put(
        "releaseGroup",
        parsed.and_then(|parsed| parsed.release_group.clone()),
    );
    put("age", Some(age.num_days().to_string()));
    #[expect(clippy::cast_precision_loss, reason = "seconds of a release's age")]
    let seconds = age.num_seconds() as f64;
    put("ageHours", Some(format!("{}", seconds / 3600.0)));
    put("ageMinutes", Some(format!("{}", seconds / 60.0)));
    put(
        "publishedDate",
        Some(
            release
                .publish_date
                .format("%Y-%m-%dT%H:%M:%SZ")
                .to_string(),
        ),
    );
    put(
        "downloadClient",
        Some(client.definition.implementation.clone()),
    );
    put("size", Some(release.size.to_string()));
    put("downloadUrl", release.download_url.clone());
    put("guid", Some(release.guid.clone()));
    put(
        "protocol",
        Some(
            match release.protocol {
                DownloadProtocol::Usenet => "UsenetDownloadProtocol",
                DownloadProtocol::Torrent => "TorrentDownloadProtocol",
            }
            .to_owned(),
        ),
    );
    put(
        "downloadForced",
        Some(
            if decision.download_allowed {
                "False"
            } else {
                "True"
            }
            .to_owned(),
        ),
    );
    put(
        "customFormatScore",
        Some(decision.custom_format_score.to_string()),
    );
    put("releaseSource", Some(request.source.as_str().to_owned()));
    let flags = if release.protocol == DownloadProtocol::Torrent {
        release.indexer_flags.0 & 127
    } else {
        0
    };
    put("indexerFlags", Some(music_flag_names(flags)));
    if release.protocol == DownloadProtocol::Torrent {
        put("torrentInfoHash", release.info_hash.clone());
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_albums_are_lidarrs() {
        let today = NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();
        let day = |d| NaiveDate::from_ymd_opt(2026, 6, d);
        assert!(
            is_recent_album(&[None, day(1)], today),
            "one release 14 days back is enough for a recent album"
        );
        assert!(
            !is_recent_album(&[day(1).map(|d| d.pred_opt().unwrap())], today),
            "a release 15 days back is no longer recent"
        );
        assert!(is_recent_album(&[day(30)], today), "announced");
        assert!(
            !is_recent_album(&[None], today),
            "an album without dates is never recent"
        );
    }

    #[test]
    fn a_discography_seeds_for_the_discography_seed_time() {
        let stored = serde_json::json!({"baseUrl": "http://127.0.0.1:1/", "apiKey": "k",
            "seedCriteria.seedRatio": 1.0, "seedCriteria.seedTime": 60,
            "seedCriteria.discographySeedTime": 600});
        let settings = NewznabSettings::from_stored_for(
            denkeeper_indexers::Flavor::Torznab,
            Library::Music,
            stored.as_object().expect("object"),
        )
        .expect("settings");
        assert_eq!(
            seed_goal_of(&settings, false),
            SeedGoal {
                ratio: Some(1.0),
                idle_minutes: Some(60)
            },
            "an album"
        );
        assert_eq!(
            seed_goal_of(&settings, true),
            SeedGoal {
                ratio: Some(1.0),
                idle_minutes: Some(600)
            },
            "a discography"
        );
    }

    #[test]
    fn flags_read_and_write_as_dotnets() {
        assert_eq!(music_flag_names(0), "0");
        assert_eq!(music_flag_names(17), "Freeleech, Scene");
        assert_eq!(music_flag_bits("Freeleech, Scene"), 17);
        assert_eq!(music_flag_bits("scene"), 16);
        assert_eq!(music_flag_bits("3"), 3);
        assert_eq!(music_flag_bits("Unknown"), 0);
    }
}
