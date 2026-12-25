//! Which MusicBrainz release a group of album files is (D198, step 23):
//! MusicBrainz's releases made the import's candidates (Lidarr's
//! `CandidateAlbumRelease`, here from MusicBrainz's answers rather than
//! the library's rows), compared with the files by Lidarr's distance
//! (tracks, durations, titles, numbers), the closest kept, and the
//! verdict the review starts from: a sure match, one to check, or a
//! local album. Pure.

use chrono::Datelike;
use denkeeper_matching::iso_countries::find_iso_country;
use denkeeper_matching::music_distance::{
    CandidateRelease, CandidateTrack, LocalTrack, album_release_distance, map_release_tracks,
};
use denkeeper_metadata::musicbrainz::mb_models::MbRelease;
use denkeeper_metadata::{AlbumDetails, MusicArtist, map_album, map_artist, map_release};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Candidates kept per group: the closest and a few others.
pub const CANDIDATES: usize = 5;

/// Release groups a search's hits are looked at, at most: each costs
/// two requests or more at MusicBrainz's one a second.
pub const RELEASE_GROUPS: usize = 3;

/// Lidarr's `CloseAlbumMatchSpecification` thresholds, as distances,
/// the import's own (`music_import_decision.rs`): a proposed match
/// passes them as a new download would.
pub const ALBUM_THRESHOLD: f64 = 0.20;
pub const TRACK_THRESHOLD: f64 = 0.40;

/// The farthest a release may be to be offered as the group's, for the
/// user to check. The import's worst-track bound: a release closer as a
/// whole than one track of a sure match may be is likely the album
/// (another edition, a track more or less); farther, it is likelier
/// another album, and the group goes local unless the user picks it.
pub const GUESS_THRESHOLD: f64 = 0.40;

/// `chosen` for a group to be added as a local album.
pub const LOCAL: &str = "local";

/// What a group's candidates were found by, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The MusicBrainz release (or release group) id in the tags.
    TagId,
    /// A search by the album and artist the tags give.
    Tags,
    /// A search by the folder's name.
    Folder,
    /// AcoustID's recordings for the files' fingerprints.
    Fingerprint,
    /// The user's search.
    Search,
    /// Nothing to search by.
    None,
}

impl Basis {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TagId => "tag-id",
            Self::Tags => "tags",
            Self::Folder => "folder",
            Self::Fingerprint => "fingerprint",
            Self::Search => "search",
            Self::None => "none",
        }
    }
}

/// A MusicBrainz release offered for a group, as its candidates keep it
/// (`music_folder_albums.candidates`), closest first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AlbumCandidate {
    pub foreign_release_id: String,
    /// The release group: the album.
    pub foreign_album_id: String,
    /// The album's title.
    pub title: String,
    /// The release's, when MusicBrainz gives one (`Deluxe edition`).
    #[serde(default)]
    pub disambiguation: String,
    pub artist_name: String,
    pub foreign_artist_id: String,
    /// The release's year, else the album's.
    #[serde(default)]
    pub year: Option<i32>,
    pub track_count: usize,
    /// The group's files mapped to its tracks.
    pub matched: usize,
    /// Lidarr's normalized distance, 0 (the same) to 1.
    pub distance: f64,
    /// The farthest mapped file from its track; 1 when none is mapped.
    #[serde(default)]
    pub worst_track: f64,
    /// What counted against it, as Lidarr's `Reasons` (`[tracks, year]`).
    #[serde(default)]
    pub reasons: String,
    /// The album is in the library already.
    #[serde(default)]
    pub existing: bool,
    /// Its media, as MusicBrainz shows them (`2×CD`).
    #[serde(default)]
    pub format: String,
    #[serde(default)]
    pub country: String,
}

impl AlbumCandidate {
    /// How close, in whole percent (`100` the same).
    #[must_use]
    pub fn percent(&self) -> String {
        format!("{:.0}", (1.0 - self.distance).clamp(0.0, 1.0) * 100.0)
    }

    /// `Title - Artist (year), 12 of 12 tracks, 94% match`, as the page
    /// shows it.
    #[must_use]
    pub fn label(&self) -> String {
        let mut label = format!("{} - {}", self.title, self.artist_name);
        if let Some(year) = self.year {
            label = format!("{label} ({year})");
        }
        if !self.disambiguation.trim().is_empty() {
            label = format!("{label} [{}]", self.disambiguation.trim());
        }
        let mut notes: Vec<String> = Vec::new();
        if !self.format.is_empty() {
            notes.push(self.format.clone());
        }
        if !self.country.is_empty() {
            notes.push(self.country.clone());
        }
        let notes = if notes.is_empty() {
            String::new()
        } else {
            format!(" {}", notes.join(", "))
        };
        format!(
            "{label}{notes}, {} of {} tracks, {}% match",
            self.matched,
            self.track_count,
            self.percent()
        )
    }
}

/// A group's stored candidates; none when they can't be read.
#[must_use]
pub fn candidates_of(value: &Value) -> Vec<AlbumCandidate> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

/// Candidates as stored.
#[must_use]
pub fn candidates_value(candidates: &[AlbumCandidate]) -> Value {
    serde_json::to_value(candidates).unwrap_or_else(|_| Value::Array(Vec::new()))
}

/// A MusicBrainz release to compare a group's files with.
#[derive(Debug, Clone, PartialEq)]
pub struct OfferedRelease {
    /// Its release group.
    pub foreign_album_id: String,
    pub release: CandidateRelease,
}

/// An album's releases as candidates (what `library_releases` builds
/// from the library's rows, built from MusicBrainz's): each track's
/// artist named from the album's credits, the tracks by medium and
/// number, countries by name as Lidarr's metadata has them.
#[must_use]
pub fn offered_releases(details: &AlbumDetails) -> Vec<OfferedRelease> {
    let artist = &details.artist;
    let name_of = |id: &str| {
        std::iter::once(artist)
            .chain(&details.credited)
            .find(|known| known.foreign_artist_id == id)
            .map_or_else(|| artist.name.clone(), |known| known.name.clone())
    };
    details
        .album
        .releases
        .iter()
        .map(|release| {
            let mut media: Vec<(i32, String)> = release
                .media
                .iter()
                .map(|medium| (medium.number, medium.format.clone()))
                .collect();
            media.sort_by_key(|(number, _)| *number);
            let mut tracks: Vec<CandidateTrack> = release
                .tracks
                .iter()
                .map(|track| CandidateTrack {
                    title: track.title.clone(),
                    duration: track.duration_ms,
                    absolute_track_number: track.absolute_track_number,
                    medium_number: track.medium_number,
                    foreign_recording_id: track.foreign_recording_id.clone(),
                    old_foreign_recording_ids: Vec::new(),
                    artist_name: name_of(&track.artist_id),
                })
                .collect();
            tracks.sort_by_key(|track| (track.medium_number, track.absolute_track_number));
            OfferedRelease {
                foreign_album_id: details.album.foreign_album_id.clone(),
                release: CandidateRelease {
                    foreign_release_id: release.foreign_release_id.clone(),
                    old_foreign_release_ids: Vec::new(),
                    title: release.title.clone(),
                    disambiguation: release.disambiguation.clone(),
                    release_date: release.release_date,
                    media_formats: media.into_iter().map(|(_, format)| format).collect(),
                    countries: release
                        .countries
                        .iter()
                        .map(|code| {
                            find_iso_country(code)
                                .map_or_else(|| code.clone(), |country| country.name.to_owned())
                        })
                        .collect(),
                    labels: release.labels.clone(),
                    album_title: details.album.title.clone(),
                    album_release_date: details.album.release_date,
                    album_artist_foreign_id: artist.foreign_artist_id.clone(),
                    album_artist_name: artist.name.clone(),
                    tracks,
                },
            }
        })
        .collect()
}

/// A release looked up by its id, as an album of that one release (the
/// shape `album_details` gives): its release group's first credited
/// artist (else the release's), the other track artists. `None` without
/// a release group, an artist or any audio track.
#[must_use]
pub fn looked_up_release(release: &MbRelease) -> Option<AlbumDetails> {
    let group = release.release_group.as_ref()?;
    let credit = group
        .artist_credit
        .first()
        .or_else(|| release.artist_credit.first())
        .filter(|credit| !credit.artist.id.is_empty())?;
    let artist = map_artist(&credit.artist);
    let mapped = map_release(release, &artist.foreign_artist_id)?;
    let mut credited: Vec<MusicArtist> = Vec::new();
    let credits = release
        .media
        .iter()
        .flat_map(|medium| &medium.tracks)
        .filter_map(|track| track.artist_credit.first());
    for credit in credits {
        let id = &credit.artist.id;
        if *id != artist.foreign_artist_id
            && !id.is_empty()
            && !credited.iter().any(|known| known.foreign_artist_id == *id)
        {
            credited.push(map_artist(&credit.artist));
        }
    }
    Some(AlbumDetails {
        album: map_album(group, vec![mapped]),
        artist,
        credited,
    })
}

/// A release's media as MusicBrainz shows them: `CD`, `2×CD`, `CD +
/// DVD-Video`.
fn media_label(formats: &[String]) -> String {
    let mut counted: Vec<(&str, usize)> = Vec::new();
    for format in formats {
        match counted.last_mut() {
            Some((last, count)) if *last == format.as_str() => *count += 1,
            _ => counted.push((format.as_str(), 1)),
        }
    }
    counted
        .into_iter()
        .map(|(format, count)| match count {
            1 => format.to_owned(),
            _ => format!("{count}\u{d7}{format}"),
        })
        .collect::<Vec<_>>()
        .join(" + ")
}

/// The offered releases compared with the files (Lidarr's
/// `GetBestRelease` for each: its tracks mapped to the files, the release
/// distance normalized), closest first (the first offered among equals),
/// each release once, the first [`CANDIDATES`]. `current_year` stands
/// for upstream's `DateTime.Now.Year`.
#[must_use]
pub fn rank(
    files: &[LocalTrack],
    offered: &[OfferedRelease],
    current_year: i32,
) -> Vec<AlbumCandidate> {
    let mut ranked: Vec<AlbumCandidate> = Vec::new();
    for offer in offered {
        let release = &offer.release;
        if ranked
            .iter()
            .any(|known| known.foreign_release_id == release.foreign_release_id)
        {
            continue;
        }
        let mapping = map_release_tracks(files, &release.tracks);
        let distance = album_release_distance(files, release, &mapping, current_year);
        let worst_track = mapping
            .mapping
            .iter()
            .map(|(_, _, pair)| pair.normalized_distance())
            .reduce(f64::max)
            .unwrap_or(1.0);
        ranked.push(AlbumCandidate {
            foreign_release_id: release.foreign_release_id.clone(),
            foreign_album_id: offer.foreign_album_id.clone(),
            title: release.album_title.clone(),
            disambiguation: release.disambiguation.clone(),
            artist_name: release.album_artist_name.clone(),
            foreign_artist_id: release.album_artist_foreign_id.clone(),
            year: release
                .release_date
                .or(release.album_release_date)
                .map(|date| date.year()),
            track_count: release.tracks.len(),
            matched: mapping.mapping.len(),
            distance: distance.normalized_distance(),
            worst_track,
            reasons: distance.reasons(),
            existing: false,
            format: media_label(&release.media_formats),
            country: release.countries.first().cloned().unwrap_or_default(),
        });
    }
    // Stable: the first offered stays first among equals.
    ranked.sort_by(|a, b| a.distance.total_cmp(&b.distance));
    ranked.truncate(CANDIDATES);
    ranked
}

/// Where identifying leaves a group, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// The closest release fits as a sure match: confirmed with the
    /// other sure ones at once, or alone.
    Proposed,
    /// The closest is offered, to check.
    Guessed,
    /// Nothing fits closely: a local album, unless the user picks or
    /// searches for a release.
    Local,
}

impl Verdict {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Guessed => "guessed",
            Self::Local => "local",
        }
    }
}

/// The verdict on the closest candidate for a group of `files` files:
/// proposed when it passes the import's close-album-match check (album
/// and worst track) and has as many tracks as there are files; guessed
/// within [`GUESS_THRESHOLD`]; local otherwise.
#[must_use]
pub fn verdict(best: Option<&AlbumCandidate>, files: usize) -> Verdict {
    match best {
        Some(best)
            if best.distance <= ALBUM_THRESHOLD
                && best.worst_track <= TRACK_THRESHOLD
                && best.track_count == files =>
        {
            Verdict::Proposed
        }
        Some(best) if best.distance <= GUESS_THRESHOLD => Verdict::Guessed,
        _ => Verdict::Local,
    }
}

/// The group's choice and why the user is needed, for a verdict on its
/// candidates (closest first): the closest release when proposed or
/// guessed, else a local album.
#[must_use]
pub fn proposal(verdict: Verdict, candidates: &[AlbumCandidate]) -> (String, Option<String>) {
    let best = candidates.first();
    let chosen = match (verdict, best) {
        (Verdict::Proposed | Verdict::Guessed, Some(best)) => best.foreign_release_id.clone(),
        _ => LOCAL.to_owned(),
    };
    let message = match (verdict, best) {
        (Verdict::Proposed, Some(best)) if best.existing => {
            Some("The album is in the library already: these files join it".to_owned())
        }
        (Verdict::Proposed, _) => None,
        (Verdict::Guessed, Some(best)) => Some(format!(
            "Not a sure match ({}% {}): check it's the right release",
            best.percent(),
            best.reasons
        )),
        (_, Some(best)) => Some(format!(
            "Nothing on MusicBrainz fits closely (the closest is a {}% match): \
             added as a local album unless you pick or search for a release",
            best.percent()
        )),
        (_, None) => Some(
            "MusicBrainz has nothing like it: added as a local album unless you search for a release"
                .to_owned(),
        ),
    };
    (chosen, message)
}

#[cfg(test)]
mod tests {
    use chrono::NaiveDate;
    use denkeeper_matching::music_distance::FileTrackInfo;
    use denkeeper_metadata::{MusicAlbum, MusicMedium, MusicRelease, MusicTrack};

    use super::*;

    fn candidate(distance: f64, worst_track: f64, track_count: usize) -> AlbumCandidate {
        AlbumCandidate {
            foreign_release_id: "r1".to_owned(),
            foreign_album_id: "g1".to_owned(),
            title: "First".to_owned(),
            disambiguation: String::new(),
            artist_name: "Made Up Band".to_owned(),
            foreign_artist_id: "a1".to_owned(),
            year: Some(2001),
            track_count,
            matched: track_count,
            distance,
            worst_track,
            reasons: String::new(),
            existing: false,
            format: "CD".to_owned(),
            country: "United Kingdom".to_owned(),
        }
    }

    #[test]
    fn verdicts_follow_the_imports_thresholds() {
        assert_eq!(
            verdict(Some(&candidate(0.20, 0.40, 12)), 12),
            Verdict::Proposed,
            "at the import's bounds"
        );
        assert_eq!(
            verdict(Some(&candidate(0.05, 0.41, 12)), 12),
            Verdict::Guessed,
            "a track too far"
        );
        assert_eq!(
            verdict(Some(&candidate(0.05, 0.0, 13)), 12),
            Verdict::Guessed,
            "a track more than the files"
        );
        assert_eq!(
            verdict(Some(&candidate(0.40, 0.0, 12)), 12),
            Verdict::Guessed,
            "within the looser bound"
        );
        assert_eq!(
            verdict(Some(&candidate(0.41, 0.0, 12)), 12),
            Verdict::Local,
            "too far"
        );
        assert_eq!(verdict(None, 12), Verdict::Local, "nothing found");
        let (chosen, message) = proposal(Verdict::Local, &[candidate(0.6, 0.0, 12)]);
        assert_eq!(chosen, LOCAL, "local");
        assert!(
            message
                .as_deref()
                .is_some_and(|text| text.contains("40% match")),
            "{message:?}"
        );
        let (chosen, message) = proposal(Verdict::Proposed, &[candidate(0.0, 0.0, 12)]);
        assert_eq!((chosen.as_str(), message), ("r1", None), "the closest");
    }

    #[test]
    fn candidates_read_back_and_label_themselves() {
        let mut stored = candidate(0.06, 0.1, 12);
        stored.format = "2\u{d7}CD".to_owned();
        let value = candidates_value(std::slice::from_ref(&stored));
        assert_eq!(
            (&value[0]["foreignReleaseId"], &value[0]["trackCount"]),
            (&serde_json::json!("r1"), &serde_json::json!(12)),
            "camelCase as the page and the add read it"
        );
        assert_eq!(candidates_of(&value), vec![stored.clone()], "round trip");
        assert_eq!(
            stored.label(),
            "First - Made Up Band (2001) 2\u{d7}CD, United Kingdom, 12 of 12 tracks, 94% match",
            "label"
        );
        assert!(
            candidates_of(&serde_json::json!({"not": "a list"})).is_empty(),
            "unreadable as none"
        );
        assert_eq!(
            media_label(&["CD".to_owned(), "CD".to_owned(), "DVD-Video".to_owned()]),
            "2\u{d7}CD + DVD-Video",
            "media counted"
        );
    }

    fn file(path: &str, number: i32, title: &str, seconds: f64) -> LocalTrack {
        LocalTrack {
            path: path.to_owned(),
            info: FileTrackInfo {
                title: Some(title.to_owned()),
                clean_title: Some(title.to_owned()),
                artist_title: Some("Made Up Band".to_owned()),
                album_title: Some("First".to_owned()),
                track_numbers: vec![number],
                disc_number: 1,
                duration: seconds,
                ..FileTrackInfo::default()
            },
            acoust_id_results: None,
        }
    }

    fn music_release(id: &str, titles: &[&str]) -> MusicRelease {
        let tracks: Vec<MusicTrack> = titles
            .iter()
            .enumerate()
            .map(|(at, title)| {
                let number = i32::try_from(at + 1).unwrap_or(0);
                MusicTrack {
                    foreign_track_id: format!("{id}-t{number}"),
                    foreign_recording_id: format!("{id}-rec{number}"),
                    title: (*title).to_owned(),
                    track_number: number.to_string(),
                    absolute_track_number: number,
                    duration_ms: 200_000,
                    medium_number: 1,
                    artist_id: if number == 2 { "a2" } else { "a1" }.to_owned(),
                }
            })
            .collect();
        MusicRelease {
            foreign_release_id: id.to_owned(),
            title: "First".to_owned(),
            status: "Official".to_owned(),
            labels: Vec::new(),
            countries: vec!["GB".to_owned()],
            release_date: NaiveDate::from_ymd_opt(2001, 1, 1),
            disambiguation: String::new(),
            media: vec![MusicMedium {
                number: 1,
                name: String::new(),
                format: "CD".to_owned(),
            }],
            duration_ms: 0,
            tracks,
            monitored: false,
            has_front_cover: false,
        }
    }

    fn artist(id: &str, name: &str) -> MusicArtist {
        map_artist(&denkeeper_metadata::musicbrainz::mb_models::MbArtist {
            id: id.to_owned(),
            name: name.to_owned(),
            ..Default::default()
        })
    }

    /// MusicBrainz's releases are compared as the import compares the
    /// library's: the release with the files' tracks first.
    #[test]
    fn releases_rank_by_their_distance_to_the_files() {
        let details = AlbumDetails {
            artist: artist("a1", "Made Up Band"),
            album: MusicAlbum {
                foreign_album_id: "g1".to_owned(),
                title: "First".to_owned(),
                disambiguation: String::new(),
                release_date: NaiveDate::from_ymd_opt(2001, 1, 1),
                album_type: "Album".to_owned(),
                secondary_types: Vec::new(),
                releases: vec![
                    music_release("short", &["One"]),
                    music_release("full", &["One", "Two"]),
                ],
                has_cover: false,
            },
            credited: vec![artist("a2", "Guest")],
        };
        let offered = offered_releases(&details);
        assert_eq!(
            (
                offered[0].release.countries.as_slice(),
                offered[0].release.tracks[0].artist_name.as_str(),
                offered[1].release.tracks[1].artist_name.as_str()
            ),
            (
                ["United Kingdom".to_owned()].as_slice(),
                "Made Up Band",
                "Guest"
            ),
            "countries by name, track artists from the credits"
        );
        let files = vec![
            file("/m/01.flac", 1, "One", 200.0),
            file("/m/02.flac", 2, "Two", 200.0),
        ];
        let ranked = rank(&files, &offered, 2026);
        let order: Vec<(&str, usize, usize)> = ranked
            .iter()
            .map(|found| {
                (
                    found.foreign_release_id.as_str(),
                    found.matched,
                    found.track_count,
                )
            })
            .collect();
        assert_eq!(
            order,
            [("full", 2, 2), ("short", 1, 1)],
            "the release with both tracks first"
        );
        assert_eq!(
            verdict(ranked.first(), files.len()),
            Verdict::Proposed,
            "{ranked:?}"
        );
        assert_eq!(
            (ranked[0].foreign_album_id.as_str(), ranked[0].year),
            ("g1", Some(2001)),
            "its album and year"
        );
    }

    #[test]
    fn a_looked_up_release_is_an_album_of_one_release() {
        let looked_up: MbRelease = serde_json::from_value(serde_json::json!({
            "id": "r1", "title": "First", "date": "2001",
            "artist-credit": [{"artist": {"id": "a1", "name": "Made Up Band"}}],
            "release-group": {"id": "g1", "title": "First", "artist-credit": []},
            "media": [{"position": 1, "format": "CD", "tracks": [
                {"id": "t1", "number": "1", "title": "One", "position": 1, "length": 1000,
                 "recording": {"id": "rec1"},
                 "artist-credit": [{"artist": {"id": "a2", "name": "Guest"}}]}
            ]}]
        }))
        .expect("a release");
        let details = looked_up_release(&looked_up).expect("an album");
        assert_eq!(
            (
                details.artist.foreign_artist_id.as_str(),
                details.album.foreign_album_id.as_str(),
                details.album.releases.len(),
                details.credited.len()
            ),
            ("a1", "g1", 1, 1),
            "the release's artist when its group names none; the guest credited"
        );
        let mut without_group = looked_up;
        without_group.release_group = None;
        assert!(
            looked_up_release(&without_group).is_none(),
            "no release group, no album"
        );
    }
}
