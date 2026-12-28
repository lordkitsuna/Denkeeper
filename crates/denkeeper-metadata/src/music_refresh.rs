//! Refreshing a library artist from MusicBrainz (D177), as upstream
//! Lidarr's `RefreshArtistService`, `RefreshAlbumService` and
//! `RefreshAlbumReleaseService` do it: everything is fetched first, then
//! written in one transaction. Albums MusicBrainz no longer lists for
//! the artist go, but for those added by hand or with track files, which
//! are refreshed one by one (as `RefreshAlbum` refreshes one); new ones
//! are monitored by the artist's "monitor new items" rule
//! (`MonitorNewAlbumService`); stored albums and releases keep their
//! monitoring. Local artists and albums (D198), made from their files'
//! tags, are never looked up, changed or removed by a refresh. Ported
//! from Lidarr (GPLv3, Copyright Team Lidarr).

use chrono::{NaiveDate, Utc};
use denkeeper_db::music::{
    self, AlbumInput, AlbumMerge, ArtistMetadataInput, ReleaseInput, StoredAlbum, TrackInput,
};
use denkeeper_db::sqlx::{self, PgConnection, PgPool};
use denkeeper_parser::music_title::clean_artist_name;
use denkeeper_profiles::music_profiles::{
    PRIMARY_ALBUM_TYPES, RELEASE_STATUSES, SECONDARY_ALBUM_TYPES, allowed_names,
};
use serde_json::json;

use crate::music_metadata::{
    AlbumDetails, AlbumFilter, MusicAlbum, MusicArtist, album_details, artist_details,
};
use crate::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};

#[derive(Debug, thiserror::Error)]
pub enum ArtistRefreshError {
    #[error("no artist {0}")]
    MissingArtist(i32),
    #[error("artist {0}'s metadata profile is missing")]
    MissingProfile(i32),
    #[error("Album with ID {0} does not exist")]
    MissingAlbum(i32),
    #[error(transparent)]
    MusicBrainz(#[from] MusicBrainzError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// An album a refresh added, as Lidarr's `AlbumInfoRefreshedEvent`
/// lists it for the search that follows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AddedAlbum {
    pub id: i32,
    pub release_date: Option<NaiveDate>,
    pub monitored: bool,
}

/// What a refresh does, in its transaction, with the albums it is about
/// to remove (Lidarr's `AlbumDeletedEvent`, which its
/// `NotificationService` sends as `OnAlbumDelete`). The server queues
/// the notices; this crate knows no connections.
pub trait RemovedAlbums {
    /// Called before `album_ids`, all the library artist `artist_id`'s,
    /// are deleted in the same transaction; an error rolls the refresh
    /// back.
    fn removing(
        &self,
        connection: &mut PgConnection,
        artist_id: i32,
        album_ids: &[i32],
    ) -> impl std::future::Future<Output = Result<(), sqlx::Error>> + Send;
}

/// What a refresh changed, for the log and the command's message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtistRefreshReport {
    pub albums_added: usize,
    pub albums_updated: usize,
    pub albums_removed: u64,
    /// MusicBrainz no longer has the artist: it was marked deleted and
    /// nothing else changed.
    pub removed: bool,
    pub added: Vec<AddedAlbum>,
}

/// The metadata row's fields from MusicBrainz's artist.
#[must_use]
pub fn metadata_input(artist: &MusicArtist) -> ArtistMetadataInput {
    ArtistMetadataInput {
        foreign_artist_id: artist.foreign_artist_id.clone(),
        name: artist.name.clone(),
        sort_name: artist.sort_name.clone(),
        disambiguation: artist.disambiguation.clone(),
        artist_type: artist.artist_type.clone(),
        status: if artist.ended { "ended" } else { "continuing" }.to_owned(),
        aliases: artist.aliases.clone(),
        genres: artist.genres.clone(),
        links: artist
            .links
            .iter()
            .map(|(name, url)| json!({"url": url, "name": name}))
            .collect(),
        rating: artist.rating.map(average_as_real),
        rating_votes: artist.rating_votes,
    }
}

/// A 0 to 5 average, which a `real` holds closely enough.
fn average_as_real(average: f64) -> f32 {
    average as f32
}

/// Upstream's `MonitorNewAlbumService.ShouldMonitorNewAlbum`: `all`
/// monitors every new album, `none` none, `new` those released on or
/// after the newest dated album already there (undated ones only when
/// none is dated).
#[must_use]
pub fn should_monitor_new_album(
    release_date: Option<NaiveDate>,
    existing: &[StoredAlbum],
    monitor_new_items: &str,
) -> bool {
    match monitor_new_items {
        "all" => true,
        "new" => {
            let newest = existing.iter().filter_map(|album| album.release_date).max();
            match (release_date, newest) {
                (_, None) => true,
                (None, Some(_)) => false,
                (Some(date), Some(newest)) => date >= newest,
            }
        }
        _ => false,
    }
}

/// Refreshes one library artist: its metadata, then its albums with their
/// releases and tracks, filtered by its metadata profile. A local artist
/// (D198) asks MusicBrainz nothing and keeps its albums: only its last
/// refresh time is set. A MusicBrainz artist's local albums are neither
/// looked up nor removed. The albums it removes go through `removed`
/// first, in its transaction.
///
/// # Errors
/// A missing artist or profile, MusicBrainz's failure (nothing is
/// written then) or the database's.
pub async fn refresh_artist<R: RemovedAlbums + Sync>(
    pool: &PgPool,
    client: &MusicBrainzClient,
    artist_id: i32,
    removed: &R,
) -> Result<ArtistRefreshReport, ArtistRefreshError> {
    let artist = music::artist_for_refresh(pool, artist_id)
        .await?
        .ok_or(ArtistRefreshError::MissingArtist(artist_id))?;
    if artist.local {
        tracing::debug!(
            artist_id,
            name = %artist.name,
            "local artist: nothing to refresh from MusicBrainz"
        );
        let mut connection = pool.acquire().await?;
        music::finish_artist_refresh(&mut connection, artist_id, Utc::now()).await?;
        return Ok(ArtistRefreshReport::default());
    }
    let profile = music::music_metadata_profiles(pool)
        .await?
        .into_iter()
        .find(|profile| profile.id == artist.metadata_profile_id)
        .ok_or(ArtistRefreshError::MissingProfile(artist_id))?;
    let filter = AlbumFilter {
        primary_types: allowed_names(&profile.primary_album_types, &PRIMARY_ALBUM_TYPES),
        secondary_types: allowed_names(&profile.secondary_album_types, &SECONDARY_ALBUM_TYPES),
        release_statuses: allowed_names(&profile.release_statuses, &RELEASE_STATUSES),
    };
    let mut details = match artist_details(client, &artist.foreign_artist_id, &filter).await {
        Ok(details) => details,
        // Lidarr's `ArtistNotFoundException` (the artist's own lookup
        // answered 404; a later request's 404 is a failed fetch): marked
        // deleted, which its `RemovedArtistCheck` reads. Lidarr also
        // deletes an artist with no track files; here the library keeps
        // it (D177).
        Err(MusicBrainzError::NotFound(path)) if path.starts_with("/artist/") => {
            tracing::error!(
                artist_id,
                mbid = %artist.foreign_artist_id,
                "Artist '{}' was not found, it may have been removed from MusicBrainz",
                artist.name
            );
            music::set_artist_metadata_status(pool, artist.artist_metadata_id, "deleted").await?;
            return Ok(ArtistRefreshReport {
                removed: true,
                ..ArtistRefreshReport::default()
            });
        }
        Err(error) => return Err(error.into()),
    };
    // Lidarr's `GetRemoteChildren`: excluded albums are left out, so a
    // stored one is removed as one MusicBrainz no longer lists.
    let listed: Vec<String> = details
        .albums
        .iter()
        .map(|album| album.foreign_album_id.clone())
        .collect();
    let excluded = music::excluded_music_ids(pool, &listed).await?;
    details
        .albums
        .retain(|album| !excluded.contains(&album.foreign_album_id));
    // Lidarr's `RefreshAlbumService.GetRemoteData` for the albums a
    // refresh keeps though unlisted: each looked up by itself, one
    // MusicBrainz no longer has (or has without releases) kept as it is.
    // One it answers for with a listed album was merged into that one
    // (Lidarr's `OldForeignAlbumIds`): it is re-keyed below, not written
    // twice.
    let remaining: Vec<String> = details
        .albums
        .iter()
        .map(|album| album.foreign_album_id.clone())
        .collect();
    let mut merges: Vec<AlbumMerge> = Vec::new();
    for foreign in music::kept_albums(pool, artist.artist_metadata_id, &remaining).await? {
        match kept_album_details(client, &foreign).await? {
            Some(found) if remaining.contains(&found.answered_id) => merges.push(AlbumMerge {
                old_foreign_album_id: foreign,
                foreign_album_id: found.answered_id,
            }),
            Some(KeptAlbum { details: found, .. }) => {
                for credited in found.credited {
                    if credited.foreign_artist_id != details.artist.foreign_artist_id
                        && !details
                            .credited
                            .iter()
                            .any(|known| known.foreign_artist_id == credited.foreign_artist_id)
                    {
                        details.credited.push(credited);
                    }
                }
                details.albums.push(found.album);
            }
            None => tracing::error!(
                artist_id,
                mbid = %foreign,
                "Album {foreign} was not found, it may have been removed from Metadata sources."
            ),
        }
    }

    let now = Utc::now();
    let mut transaction = pool.begin().await?;
    music::update_artist_metadata(
        &mut transaction,
        artist.artist_metadata_id,
        &metadata_input(&details.artist),
    )
    .await?;
    let mut metadata_ids = vec![(
        details.artist.foreign_artist_id.clone(),
        artist.artist_metadata_id,
    )];
    for credited in &details.credited {
        let id = music::note_credited_artist(&mut transaction, &metadata_input(credited)).await?;
        metadata_ids.push((credited.foreign_artist_id.clone(), id));
    }
    let keep: Vec<String> = details
        .albums
        .iter()
        .map(|album| album.foreign_album_id.clone())
        .collect();
    // A release MusicBrainz moved between two of these albums is moved,
    // with its files, by the album it's now under, whichever is first.
    let releases: Vec<String> = details
        .albums
        .iter()
        .flat_map(|album| &album.releases)
        .map(|release| release.foreign_release_id.clone())
        .collect();
    let release_albums: Vec<String> = details
        .albums
        .iter()
        .flat_map(|album| {
            album
                .releases
                .iter()
                .map(|_| album.foreign_album_id.clone())
        })
        .collect();
    // A stored album merged at MusicBrainz into a listed one is re-keyed
    // to it before anything is removed or written, so it keeps its row,
    // monitoring, release choice, files and history instead of being
    // removed (or kept beside an empty copy) while the listed one is
    // added anew.
    for merge in music::albums_merged_by_release(
        &mut *transaction,
        artist.artist_metadata_id,
        &keep,
        &releases,
        &release_albums,
    )
    .await?
    {
        if !merges
            .iter()
            .any(|known| known.old_foreign_album_id == merge.old_foreign_album_id)
        {
            merges.push(merge);
        }
    }
    for merge in &merges {
        if let Some(merged) = music::merge_album(
            &mut transaction,
            artist.artist_metadata_id,
            &merge.old_foreign_album_id,
            &merge.foreign_album_id,
        )
        .await?
        {
            tracing::info!(
                artist_id,
                album_id = merged.id,
                old_mbid = %merge.old_foreign_album_id,
                mbid = %merge.foreign_album_id,
                folded = ?merged.folded,
                "album merged into another at MusicBrainz: kept under the new id"
            );
        }
    }
    let removing =
        music::removable_albums(&mut transaction, artist.artist_metadata_id, &keep).await?;
    if !removing.is_empty() {
        removed
            .removing(&mut transaction, artist_id, &removing)
            .await?;
    }
    let albums_removed =
        music::delete_albums_except(&mut transaction, artist.artist_metadata_id, &keep).await?;
    // Upstream counts every stored album still listed as "existing".
    let existing = music::stored_albums(&mut transaction, artist.artist_metadata_id).await?;
    let mut report = ArtistRefreshReport {
        albums_removed,
        ..ArtistRefreshReport::default()
    };
    for album in &details.albums {
        let is_new = !existing
            .iter()
            .any(|stored| stored.foreign_album_id == album.foreign_album_id);
        let monitored = is_new
            && should_monitor_new_album(album.release_date, &existing, &artist.monitor_new_items);
        let input = album_input(album, &metadata_ids, artist.artist_metadata_id);
        let album_id = music::write_album(
            &mut transaction,
            artist.artist_metadata_id,
            &input,
            monitored,
            &releases,
            now,
        )
        .await?;
        if is_new {
            report.added.push(AddedAlbum {
                id: album_id,
                release_date: album.release_date,
                monitored,
            });
            report.albums_added += 1;
        } else {
            report.albums_updated += 1;
        }
    }
    music::finish_artist_refresh(&mut transaction, artist_id, now).await?;
    transaction.commit().await?;
    tracing::info!(
        artist_id,
        name = %details.artist.name,
        added = report.albums_added,
        updated = report.albums_updated,
        removed = report.albums_removed,
        "artist refreshed"
    );
    Ok(report)
}

/// A kept album as MusicBrainz answered for it.
struct KeptAlbum {
    /// Its details, under the id it's stored as.
    details: AlbumDetails,
    /// The id MusicBrainz answered with: a merged release group answers
    /// with the one it was merged into.
    answered_id: String,
}

/// A kept album's details; `None` when MusicBrainz doesn't have it or
/// has no releases for it.
async fn kept_album_details(
    client: &MusicBrainzClient,
    foreign: &str,
) -> Result<Option<KeptAlbum>, MusicBrainzError> {
    match album_details(client, foreign).await {
        Ok(mut found) if !found.album.releases.is_empty() => {
            let answered_id =
                std::mem::replace(&mut found.album.foreign_album_id, foreign.to_owned());
            Ok(Some(KeptAlbum {
                details: found,
                answered_id,
            }))
        }
        Ok(_) | Err(MusicBrainzError::NotFound(_)) => Ok(None),
        Err(error) => Err(error),
    }
}

/// What [`refresh_album`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlbumRefreshOutcome {
    Updated,
    /// A local album (D198): nothing to ask MusicBrainz, left as it is.
    Local,
    /// MusicBrainz doesn't have it (or has no releases for it); kept as
    /// it was added by hand or has files.
    Kept,
    /// Not found, and neither added by hand nor with files.
    Deleted,
}

/// Refreshes one album (Lidarr's `RefreshAlbumService.RefreshAlbumInfo`
/// as `RefreshAlbum` runs it): its releases and tracks, under the artist
/// it's stored with (Lidarr moves an album MusicBrainz credits to
/// another artist; here it stays). Its monitoring is kept. A local
/// album (D198) is left as it is, with no request made. An album it
/// deletes goes through `removed` first, in the delete's transaction.
///
/// # Errors
/// A missing album, MusicBrainz's failure (nothing is written) or the
/// database's.
pub async fn refresh_album<R: RemovedAlbums + Sync>(
    pool: &PgPool,
    client: &MusicBrainzClient,
    album_id: i32,
    removed: &R,
) -> Result<AlbumRefreshOutcome, ArtistRefreshError> {
    let album = music::album_for_refresh(pool, album_id)
        .await?
        .ok_or(ArtistRefreshError::MissingAlbum(album_id))?;
    if album.local {
        tracing::debug!(
            album_id,
            id = %album.foreign_album_id,
            "local album: nothing to refresh from MusicBrainz"
        );
        return Ok(AlbumRefreshOutcome::Local);
    }
    let Some(KeptAlbum { details: found, .. }) =
        kept_album_details(client, &album.foreign_album_id).await?
    else {
        // Read again, its row locked, in the delete's transaction: an
        // import may have given it a file during the request, or the
        // user added it by hand.
        if album.deletable {
            let mut transaction = pool.begin().await?;
            if music::lock_deletable_album(&mut transaction, album_id).await? {
                tracing::warn!(album_id, mbid = %album.foreign_album_id, "Album not found in metadata and is being deleted");
                if let Some(artist_id) = album.artist_id {
                    removed
                        .removing(&mut transaction, artist_id, &[album_id])
                        .await?;
                }
                if music::delete_album_row(&mut *transaction, album_id).await? {
                    transaction.commit().await?;
                    return Ok(AlbumRefreshOutcome::Deleted);
                }
            }
            // What was said of its removal goes with the transaction.
            transaction.rollback().await?;
        }
        tracing::error!(album_id, mbid = %album.foreign_album_id, "Album was not found, it may have been removed from Metadata sources.");
        return Ok(AlbumRefreshOutcome::Kept);
    };
    write_album_details(
        pool,
        &found,
        album.artist_metadata_id,
        &album.foreign_artist_id,
        false,
    )
    .await?;
    Ok(AlbumRefreshOutcome::Updated)
}

/// Writes an album found by [`album_details`] under the artist whose
/// metadata row is `artist_metadata_id` (`artist_foreign_id` its
/// MusicBrainz id): track artists noted, then the album, its releases
/// and tracks, in one transaction. A new album takes `monitored_if_new`;
/// a stored one keeps its flags. The album's id.
///
/// # Errors
/// The database's.
pub async fn write_album_details(
    pool: &PgPool,
    found: &AlbumDetails,
    artist_metadata_id: i32,
    artist_foreign_id: &str,
    monitored_if_new: bool,
) -> Result<i32, sqlx::Error> {
    let mut transaction = pool.begin().await?;
    let id = write_album_details_in(
        &mut transaction,
        found,
        artist_metadata_id,
        artist_foreign_id,
        monitored_if_new,
    )
    .await?;
    transaction.commit().await?;
    Ok(id)
}

/// [`write_album_details`] on a connection, so the album can be written
/// in the transaction of a larger change (an album's add); the caller
/// commits.
///
/// # Errors
/// The database's.
pub async fn write_album_details_in(
    connection: &mut PgConnection,
    found: &AlbumDetails,
    artist_metadata_id: i32,
    artist_foreign_id: &str,
    monitored_if_new: bool,
) -> Result<i32, sqlx::Error> {
    let mut metadata_ids = vec![(artist_foreign_id.to_owned(), artist_metadata_id)];
    for credited in &found.credited {
        if credited.foreign_artist_id != artist_foreign_id {
            let id = music::note_credited_artist(connection, &metadata_input(credited)).await?;
            metadata_ids.push((credited.foreign_artist_id.clone(), id));
        }
    }
    let input = album_input(&found.album, &metadata_ids, artist_metadata_id);
    music::write_album(
        connection,
        artist_metadata_id,
        &input,
        monitored_if_new,
        &[],
        Utc::now(),
    )
    .await
}

/// An album with its releases and tracks, track artists as metadata ids
/// (the artist's own when a credit is unknown).
fn album_input(album: &MusicAlbum, metadata_ids: &[(String, i32)], artist: i32) -> AlbumInput {
    let metadata_id = |foreign: &str| {
        metadata_ids
            .iter()
            .find(|(id, _)| id == foreign)
            .map_or(artist, |(_, id)| *id)
    };
    AlbumInput {
        foreign_album_id: album.foreign_album_id.clone(),
        title: album.title.clone(),
        clean_title: clean_artist_name(&album.title),
        disambiguation: album.disambiguation.clone(),
        release_date: album.release_date,
        album_type: album.album_type.clone(),
        secondary_types: album.secondary_types.clone(),
        images: if album.has_cover {
            json!([{"coverType": "cover",
                    "remoteUrl": crate::cover_art::album_cover_url(&album.foreign_album_id)}])
        } else {
            json!([])
        },
        releases: album
            .releases
            .iter()
            .map(|release| ReleaseInput {
                foreign_release_id: release.foreign_release_id.clone(),
                title: release.title.clone(),
                status: release.status.clone(),
                duration: release.duration_ms,
                labels: release.labels.clone(),
                countries: release.countries.clone(),
                disambiguation: release.disambiguation.clone(),
                release_date: release.release_date,
                media: release
                    .media
                    .iter()
                    .map(|medium| {
                        json!({"mediumNumber": medium.number, "mediumName": medium.name,
                               "mediumFormat": medium.format})
                    })
                    .collect(),
                monitored: release.monitored,
                tracks: release
                    .tracks
                    .iter()
                    .map(|track| TrackInput {
                        foreign_track_id: track.foreign_track_id.clone(),
                        foreign_recording_id: track.foreign_recording_id.clone(),
                        artist_metadata_id: metadata_id(&track.artist_id),
                        track_number: track.track_number.clone(),
                        absolute_track_number: track.absolute_track_number,
                        title: track.title.clone(),
                        duration: track.duration_ms,
                        medium_number: track.medium_number,
                    })
                    .collect(),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(date: Option<NaiveDate>) -> StoredAlbum {
        StoredAlbum {
            id: 1,
            foreign_album_id: String::new(),
            monitored: true,
            release_date: date,
        }
    }

    #[test]
    fn new_albums_are_monitored_by_the_artists_rule() {
        let day = |y, m, d| NaiveDate::from_ymd_opt(y, m, d);
        let existing = [
            stored(day(2010, 1, 1)),
            stored(None),
            stored(day(2015, 6, 1)),
        ];
        assert!(
            should_monitor_new_album(None, &existing, "all"),
            "all monitors an album without a date"
        );
        assert!(
            !should_monitor_new_album(day(2030, 1, 1), &existing, "none"),
            "none monitors no album, even a future one"
        );
        assert!(
            should_monitor_new_album(day(2015, 6, 1), &existing, "new"),
            "new monitors an album released on the latest one's day"
        );
        assert!(
            !should_monitor_new_album(day(2012, 1, 1), &existing, "new"),
            "new skips an album older than the latest one"
        );
        assert!(
            !should_monitor_new_album(None, &existing, "new"),
            "new skips an undated album when others have dates"
        );
        assert!(
            should_monitor_new_album(None, &[stored(None)], "new"),
            "new monitors an undated album when none has a date"
        );
        assert!(
            should_monitor_new_album(day(1990, 1, 1), &[], "new"),
            "new monitors any album of an artist without albums"
        );
    }
}
