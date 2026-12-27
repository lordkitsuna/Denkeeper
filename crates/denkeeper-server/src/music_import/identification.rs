//! Identifying files as a library release (Lidarr's
//! `IdentificationService` with its `CandidateService` over the library;
//! D177): the files grouped, the releases their tags point at, the best
//! by distance; with AcoustID, the files' fingerprints when the tags find
//! nothing or nothing close (19k). Releases not in the library (Lidarr's
//! `AddNewArtists`) are not tried.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
use denkeeper_metadata::acoustid::{AcoustIdClient, FingerprintQuery};

use crate::music_import::audio_tag::{file_track_info, read_audio_tag};
use crate::music_import::fingerprint::fingerprint_file;

/// Lidarr's score a result must pass for its recordings to count.
const ACOUSTID_THRESHOLD: f64 = 0.5;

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
    identify_with(pool, tracks, overrides, config, current_year, None).await
}

/// [`identify`], with fingerprints looked up on `acoustid` where Lidarr
/// would (`acoustid` given only when the setting allows it).
///
/// # Errors
/// The database's; AcoustID's are logged and leave the files as they
/// were, as Lidarr's.
pub async fn identify_with(
    pool: &PgPool,
    tracks: Vec<LocalTrack>,
    overrides: IdentificationOverrides,
    config: IdentificationConfig,
    current_year: i32,
    acoustid: Option<&AcoustIdClient>,
) -> Result<Vec<IdentifiedRelease>, sqlx::Error> {
    let mut fingerprints = acoustid.map(Fingerprints::new);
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
        identified.push(
            identify_release(
                pool,
                group,
                overrides,
                config,
                current_year,
                fingerprints.as_mut(),
            )
            .await?,
        );
    }
    Ok(identified)
}

/// Lidarr's `FingerprintingService.Lookup` for an identification: each
/// file fingerprinted once, the prints looked up together, the
/// recordings found kept by path for the files met again.
struct Fingerprints<'a> {
    client: &'a AcoustIdClient,
    /// AcoustID's answer by path; `None` for no results or no print.
    found: HashMap<String, Option<Vec<String>>>,
}

impl<'a> Fingerprints<'a> {
    fn new(client: &'a AcoustIdClient) -> Self {
        Self {
            client,
            found: HashMap::new(),
        }
    }

    /// The files' AcoustID recordings set on them, looking up those not
    /// looked up yet. A file that can't be fingerprinted, or a failed
    /// lookup, leaves them unset (Lidarr's `null`).
    async fn lookup(&mut self, tracks: &mut [LocalTrack]) {
        let mut to_print: Vec<String> = Vec::new();
        for track in tracks.iter() {
            if !self.found.contains_key(&track.path) && !to_print.contains(&track.path) {
                to_print.push(track.path.clone());
            }
        }
        if !to_print.is_empty() {
            let printed = tokio::task::spawn_blocking(move || {
                to_print
                    .into_iter()
                    .map(|path| {
                        let print = fingerprint_file(Path::new(&path));
                        (path, print)
                    })
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            let mut paths = Vec::new();
            let mut queries = Vec::new();
            for (path, print) in printed {
                match print {
                    Ok(print) => {
                        paths.push(path);
                        queries.push(FingerprintQuery {
                            duration: print.duration,
                            fingerprint: print.fingerprint,
                        });
                    }
                    Err(error) => {
                        tracing::debug!(%path, %error, "no fingerprint");
                        self.found.insert(path, None);
                    }
                }
            }
            if !queries.is_empty() {
                match self.client.lookup(&queries, ACOUSTID_THRESHOLD).await {
                    Ok(results) => self.found.extend(paths.into_iter().zip(results)),
                    Err(error) => tracing::warn!(%error, "AcoustID lookup failed"),
                }
            }
        }
        for track in tracks {
            if let Some(found) = self.found.get(&track.path) {
                track.acoust_id_results.clone_from(found);
            }
        }
    }
}

/// Lidarr's `ShouldFingerprint`: no match, or one not close (over 0.15),
/// with files or tracks left over, or a file far from its track (over
/// 0.40).
fn should_fingerprint(found: Option<&ReleaseMatch>) -> bool {
    let Some(found) = found else {
        return true;
    };
    let worst = found
        .mapping
        .mapping
        .iter()
        .map(|(_, _, distance)| distance.normalized_distance())
        .reduce(f64::max)
        .unwrap_or(1.0);
    found.distance.normalized_distance() > 0.15
        || !found.mapping.local_extra.is_empty()
        || !found.mapping.mb_extra.is_empty()
        || worst > 0.40
}

/// Lidarr's `IdentifyRelease`.
async fn identify_release(
    pool: &PgPool,
    mut tracks: Vec<LocalTrack>,
    overrides: IdentificationOverrides,
    config: IdentificationConfig,
    current_year: i32,
    mut fingerprints: Option<&mut Fingerprints<'_>>,
) -> Result<IdentifiedRelease, sqlx::Error> {
    let mut fingerprinted = false;
    let mut release_ids = candidates_from_tags(pool, &tracks, overrides).await?;
    if release_ids.is_empty()
        && let Some(fingerprints) = fingerprints.as_deref_mut()
    {
        fingerprints.lookup(&mut tracks).await;
        fingerprinted = true;
        release_ids = candidates_from_fingerprints(pool, &tracks, overrides).await?;
    }
    let mut releases = music::library_releases(pool, &release_ids).await?;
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
    let mut candidates = with_existing(pool, &tracks, releases.iter(), config).await?;
    let mut found = best_release(&tracks, &candidates, current_year);
    // Not close enough: fingerprints may find other releases, and better
    // the same ones' tracks.
    if !fingerprinted
        && let Some(fingerprints) = fingerprints
        && should_fingerprint(found.as_ref())
    {
        fingerprints.lookup(&mut tracks).await;
        if overrides.album_id.is_none() && overrides.release_id.is_none() {
            let more: Vec<i32> = candidates_from_fingerprints(pool, &tracks, overrides)
                .await?
                .into_iter()
                .filter(|id| !releases.iter().any(|release| release.id == *id))
                .collect();
            let added = music::library_releases(pool, &more).await?;
            candidates.extend(with_existing(pool, &tracks, added.iter(), config).await?);
            releases.extend(added);
        }
        for candidate in &mut candidates {
            fingerprints.lookup(&mut candidate.existing).await;
        }
        found = best_release(&tracks, &candidates, current_year);
    }
    let Some(found) = found else {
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

/// Lidarr's `GetDbCandidatesFromFingerprint`: library releases sharing
/// recordings with what AcoustID found for the files, within the
/// overrides, where the shared recordings are over 0.6 of the files;
/// the closest in track count first, then the most shared, ten at most.
/// Lidarr divides whole numbers there (only releases sharing at least as
/// many recordings as there are files pass); the share is a fraction
/// here.
async fn candidates_from_fingerprints(
    pool: &PgPool,
    tracks: &[LocalTrack],
    overrides: IdentificationOverrides,
) -> Result<Vec<i32>, sqlx::Error> {
    let recordings: Vec<String> = tracks
        .iter()
        .filter_map(|track| track.acoust_id_results.as_ref())
        .flatten()
        .cloned()
        .collect();
    if recordings.is_empty() {
        return Ok(Vec::new());
    }
    let releases = music::releases_by_recording_ids(pool, &recordings).await?;
    let fits = |release: &music::RecordingRelease| {
        if let Some(id) = overrides.release_id {
            release.id == id
        } else if let Some(album) = overrides.album_id {
            release.album_id == album
        } else if let Some(artist) = overrides.artist_id {
            release.artist_id == artist
        } else {
            true
        }
    };
    #[expect(clippy::cast_precision_loss, reason = "counts of files")]
    let files = tracks.len() as f64;
    let file_count = i64::try_from(tracks.len()).unwrap_or(i64::MAX);
    let mut scored: Vec<(i32, i64, f64)> = releases
        .into_iter()
        .filter(|release| fits(release))
        .map(|release| {
            let mut shared: Vec<&String> = release
                .recording_ids
                .iter()
                .filter(|id| recordings.contains(id))
                .collect();
            shared.sort();
            shared.dedup();
            #[expect(clippy::cast_precision_loss, reason = "counts of tracks")]
            let proportion = shared.len() as f64 / files;
            let apart = (i64::from(release.track_count) - file_count).abs();
            (release.id, apart, proportion)
        })
        .filter(|(_, _, proportion)| *proportion > 0.6)
        .collect();
    scored.sort_by(|a, b| a.1.cmp(&b.1).then(b.2.total_cmp(&a.2)));
    Ok(scored.into_iter().take(10).map(|(id, _, _)| id).collect())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_poor_match_is_fingerprinted() {
        assert!(should_fingerprint(None), "no match");
        let close = ReleaseMatch {
            candidate: 0,
            files: vec![LocalTrack::default()],
            existing: 0,
            distance: Distance::new(),
            mapping: TrackMapping {
                mapping: vec![(0, 0, Distance::new())],
                local_extra: Vec::new(),
                mb_extra: Vec::new(),
            },
        };
        assert!(
            !should_fingerprint(Some(&close)),
            "a close match is not fingerprinted"
        );
        let mut far = Distance::new();
        far.add(Penalty::AlbumId, 1.0);
        let mut poor = close.clone();
        poor.distance = far.clone();
        assert!(should_fingerprint(Some(&poor)), "the release far");
        let mut poor = close.clone();
        poor.mapping.mapping[0].2 = far;
        assert!(should_fingerprint(Some(&poor)), "a file far from its track");
        let mut poor = close.clone();
        poor.mapping.mb_extra.push(1);
        assert!(should_fingerprint(Some(&poor)), "a track without a file");
        let mut poor = close;
        poor.mapping.local_extra.push(1);
        assert!(should_fingerprint(Some(&poor)), "a file without a track");
    }
}
