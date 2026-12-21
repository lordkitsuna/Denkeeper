//! Identifying files as a library release (Lidarr's
//! `IdentificationService` with its `CandidateService` over the library;
//! D177): the files grouped, the releases their tags point at, the best
//! by distance. Fingerprinting (19k) and releases not in the library
//! (Lidarr's `AddNewArtists`) are not tried.

use std::path::PathBuf;

use denkeeper_db::music::{self, LibraryRelease, TrackFileSelection};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::find_music::{album_candidates, artist_candidates};
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_matching::music_distance::{
    Candidate, Distance, LocalTrack, Penalty, ReleaseMatch, TrackMapping, VARIOUS_ARTIST_IDS,
    best_release, most_common,
};
use denkeeper_matching::music_filename::aggregate_filename_info;
use denkeeper_matching::music_grouping::{group_tracks, is_various_artists};

use crate::music_import::audio_tag::{file_track_info, read_audio_tag};

/// What the user chose for the files (Lidarr's `IdentificationOverrides`):
/// the most specific one given wins.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdentificationOverrides {
    pub artist_id: Option<i32>,
    pub album_id: Option<i32>,
    pub release_id: Option<i32>,
}

/// Lidarr's `ImportDecisionMakerConfig` as identification reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct IdentificationConfig {
    /// The files are one release: no grouping.
    pub single_release: bool,
    /// The library's files of a candidate's album count with the files.
    pub include_existing: bool,
}

/// A file of an identified release.
#[derive(Debug, Clone, PartialEq)]
pub struct IdentifiedFile {
    pub track: LocalTrack,
    /// A library file of the album, not one being identified.
    pub existing: bool,
    /// The library track it was mapped to, with the pair's distance.
    pub mapped: Option<(i32, Distance)>,
}

/// Files identified as one release (Lidarr's `LocalAlbumRelease`).
#[derive(Debug, Clone, PartialEq)]
pub struct IdentifiedRelease {
    /// The group's files and, with a match, the album's existing ones.
    pub files: Vec<IdentifiedFile>,
    /// The matched release; `None` when no candidate was found or none
    /// came closer than the full distance.
    pub release: Option<LibraryRelease>,
    /// The release's distance; without a match upstream's placeholder, a
    /// full `album_id` penalty.
    pub distance: Distance,
    pub mapping: Option<TrackMapping>,
    /// Without a candidate, the overrides as given (Lidarr sets them on
    /// the files).
    pub overrides: IdentificationOverrides,
}

/// Lidarr's `Identify`: the files grouped (or taken as one release), each
/// group matched to the closest library release.
///
/// # Errors
/// The database's.
pub async fn identify(
    pool: &PgPool,
    tracks: Vec<LocalTrack>,
    overrides: IdentificationOverrides,
    config: IdentificationConfig,
    current_year: i32,
) -> Result<Vec<IdentifiedRelease>, sqlx::Error> {
    let mut groups = if config.single_release {
        vec![tracks]
    } else {
        group_tracks(tracks)
    };
    // Lidarr's release augmenters, before candidates are looked for.
    for group in &mut groups {
        aggregate_filename_info(group);
    }
    let mut identified = Vec::with_capacity(groups.len());
    for group in groups {
        identified.push(identify_release(pool, group, overrides, config, current_year).await?);
    }
    Ok(identified)
}

async fn identify_release(
    pool: &PgPool,
    tracks: Vec<LocalTrack>,
    overrides: IdentificationOverrides,
    config: IdentificationConfig,
    current_year: i32,
) -> Result<IdentifiedRelease, sqlx::Error> {
    let release_ids = candidates_from_tags(pool, &tracks, overrides).await?;
    let releases = music::library_releases(pool, &release_ids).await?;
    let mut placeholder = Distance::new();
    placeholder.add(Penalty::AlbumId, 1.0);
    let unmatched = |tracks: Vec<LocalTrack>, overrides| IdentifiedRelease {
        files: tracks
            .into_iter()
            .map(|track| IdentifiedFile {
                track,
                existing: false,
                mapped: None,
            })
            .collect(),
        release: None,
        distance: placeholder.clone(),
        mapping: None,
        overrides,
    };
    if releases.is_empty() {
        return Ok(unmatched(tracks, overrides));
    }
    let candidates = with_existing(pool, &tracks, releases.iter(), config).await?;
    let Some(found) = best_release(&tracks, &candidates, current_year) else {
        return Ok(unmatched(tracks, IdentificationOverrides::default()));
    };
    Ok(populate_match(found, releases))
}

/// Lidarr's `PopulateMatch`: every file (the existing ones too) of the
/// release, those mapped with their track.
fn populate_match(found: ReleaseMatch, mut releases: Vec<LibraryRelease>) -> IdentifiedRelease {
    let release = releases.swap_remove(found.candidate);
    let first_existing = found.files.len() - found.existing;
    let files = found
        .files
        .into_iter()
        .enumerate()
        .map(|(row, track)| IdentifiedFile {
            track,
            existing: row >= first_existing,
            mapped: found
                .mapping
                .mapping
                .iter()
                .find(|(mapped, _, _)| *mapped == row)
                .map(|(_, col, distance)| (release.track_ids[*col], distance.clone())),
        })
        .collect();
    IdentifiedRelease {
        files,
        release: Some(release),
        distance: found.distance,
        mapping: Some(found.mapping),
        overrides: IdentificationOverrides::default(),
    }
}

/// The candidates with their albums' files in the library when those
/// count (Lidarr's `ToLocalTrack`: a file among those being identified is
/// taken as it is, the others' tags are read).
async fn with_existing(
    pool: &PgPool,
    tracks: &[LocalTrack],
    releases: impl Iterator<Item = &LibraryRelease>,
    config: IdentificationConfig,
) -> Result<Vec<Candidate>, sqlx::Error> {
    let mut candidates = Vec::new();
    let mut read: Vec<(i32, Vec<LocalTrack>)> = Vec::new();
    for library in releases {
        let existing = if config.include_existing {
            if let Some((_, files)) = read.iter().find(|(album, _)| *album == library.album_id) {
                files.clone()
            } else {
                let files = existing_files(pool, tracks, library.album_id).await?;
                read.push((library.album_id, files.clone()));
                files
            }
        } else {
            Vec::new()
        };
        candidates.push(Candidate {
            release: library.release.clone(),
            existing,
        });
    }
    Ok(candidates)
}

async fn existing_files(
    pool: &PgPool,
    tracks: &[LocalTrack],
    album_id: i32,
) -> Result<Vec<LocalTrack>, sqlx::Error> {
    let files = music::track_files(pool, &TrackFileSelection::Albums(vec![album_id])).await?;
    let mut known = Vec::new();
    let mut to_read = Vec::new();
    for file in files {
        match tracks.iter().find(|track| track.path == file.path) {
            Some(track) => known.push(track.clone()),
            None => to_read.push(PathBuf::from(file.path)),
        }
    }
    let read = tokio::task::spawn_blocking(move || {
        to_read
            .into_iter()
            .map(|path| {
                let tag = read_audio_tag(&path);
                LocalTrack {
                    path: path.to_string_lossy().into_owned(),
                    info: file_track_info(&tag, country_name),
                    ..LocalTrack::default()
                }
            })
            .collect::<Vec<_>>()
    })
    .await
    .unwrap_or_default();
    known.extend(read);
    Ok(known)
}

/// `IsoCountries.Find` by code or name, as its name.
pub fn country_name(value: &str) -> Option<String> {
    find_iso_country(value).map(|country| country.name.to_owned())
}

/// Lidarr's `GetDbCandidatesFromTags`: the release the tags name, unless
/// an override names another (a release; an album or artist it isn't
/// of); else the override's album's or artist's releases, or those of
/// the artists and albums the tags fit. Release ids, best first.
async fn candidates_from_tags(
    pool: &PgPool,
    tracks: &[LocalTrack],
    overrides: IdentificationOverrides,
) -> Result<Vec<i32>, sqlx::Error> {
    let mut tagged_ids: Vec<Option<&str>> = Vec::new();
    for track in tracks {
        let id = track.info.release_mb_id.as_deref();
        if !tagged_ids.contains(&id) {
            tagged_ids.push(id);
        }
    }
    let tagged = match tagged_ids.as_slice() {
        [Some(id)] if !id.trim().is_empty() => music::release_by_foreign_id(pool, id).await?,
        _ => None,
    };
    if let Some(release) = overrides.release_id {
        return Ok(vec![release]);
    }
    if let Some(album) = overrides.album_id {
        if let Some(tagged) = tagged.filter(|tagged| tagged.album_id == album) {
            return Ok(vec![tagged.id]);
        }
        return releases_of_album(pool, tracks.len(), album).await;
    }
    if let Some(artist) = overrides.artist_id {
        if let Some(tagged) = tagged.filter(|tagged| tagged.artist_id == artist) {
            return Ok(vec![tagged.id]);
        }
        return releases_of_artist(pool, tracks, artist).await;
    }
    if let Some(tagged) = tagged {
        return Ok(vec![tagged.id]);
    }
    let mut releases = Vec::new();
    if is_various_artists(tracks)
        && let Some(various) = music::artist_id_by_foreign(pool, VARIOUS_ARTIST_IDS[0]).await?
    {
        releases.extend(releases_of_artist(pool, tracks, various).await?);
    }
    let artist_tag = most_common(tracks.iter().map(|track| track.info.artist_title.clone()))
        .flatten()
        .unwrap_or_default();
    if !artist_tag.trim().is_empty() {
        let artists = music::music_artist_identities(pool).await?;
        for artist in artist_candidates(&artists, &artist_tag) {
            releases.extend(releases_of_artist(pool, tracks, artist.id).await?);
        }
    }
    Ok(releases)
}

/// Lidarr's `GetDbCandidatesByArtist`: the releases of the artist's
/// albums whose titles fit the most common album tag.
async fn releases_of_artist(
    pool: &PgPool,
    tracks: &[LocalTrack],
    artist_id: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    let album_tag = most_common(tracks.iter().map(|track| track.info.album_title.clone()))
        .flatten()
        .unwrap_or_default();
    if album_tag.trim().is_empty() {
        return Ok(Vec::new());
    }
    let albums: Vec<_> = music::artist_album_matches(pool, artist_id)
        .await?
        .into_iter()
        .map(|album| album.identity)
        .collect();
    let mut releases = Vec::new();
    for album in album_candidates(&albums, &album_tag, None) {
        releases.extend(releases_of_album(pool, tracks.len(), album.id).await?);
    }
    Ok(releases)
}

/// Lidarr's `GetDbCandidatesByAlbum`: the album's releases, those with
/// the closest track count first.
async fn releases_of_album(
    pool: &PgPool,
    file_count: usize,
    album_id: i32,
) -> Result<Vec<i32>, sqlx::Error> {
    let count = i64::try_from(file_count).unwrap_or(i64::MAX);
    let mut releases = music::album_release_counts(pool, album_id).await?;
    releases.sort_by_key(|(_, tracks)| (count - i64::from(*tracks)).abs());
    Ok(releases.into_iter().map(|(id, _)| id).collect())
}
