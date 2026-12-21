//! Lidarr's identification distances (D177): `Distance` (beets'
//! weighted penalties), `DistanceCalculator` (a file to a track, files
//! to a release) and `IdentificationService.MapReleaseTracks` (files to
//! a release's tracks by [`munkres`]). Pure: the caller passes what the
//! files' tags read and the candidate release.
//! Ported from Lidarr (GPLv3, Copyright Team Lidarr).

use chrono::{Datelike, NaiveDate};
use denkeeper_parser::remove_accent;
use unicode_general_category::{GeneralCategory, get_general_category};

use crate::fuzzy::levenshtein_coefficient;
use crate::munkres::munkres;

/// A penalty's name, with beets' weight (Lidarr's `Weights`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Penalty {
    Source,
    Artist,
    Album,
    MediaCount,
    MediaFormat,
    Year,
    Country,
    Label,
    CatalogNumber,
    AlbumDisambiguation,
    AlbumId,
    Tracks,
    MissingTracks,
    UnmatchedTracks,
    TrackTitle,
    TrackArtist,
    TrackIndex,
    TrackLength,
    RecordingId,
}

impl Penalty {
    #[must_use]
    pub fn weight(self) -> f64 {
        match self {
            Self::Source | Self::Tracks | Self::TrackArtist | Self::TrackLength => 2.0,
            Self::Artist | Self::Album | Self::TrackTitle => 3.0,
            Self::MediaCount | Self::MediaFormat | Self::Year | Self::TrackIndex => 1.0,
            Self::Country | Self::Label | Self::CatalogNumber | Self::AlbumDisambiguation => 0.5,
            Self::AlbumId => 5.0,
            Self::MissingTracks => 0.6,
            Self::UnmatchedTracks => 0.9,
            Self::RecordingId => 10.0,
        }
    }

    /// Upstream's key with spaces for underscores, as `Reasons` shows it.
    #[must_use]
    pub fn reason(self) -> &'static str {
        match self {
            Self::Source => "source",
            Self::Artist => "artist",
            Self::Album => "album",
            Self::MediaCount => "media count",
            Self::MediaFormat => "media format",
            Self::Year => "year",
            Self::Country => "country",
            Self::Label => "label",
            Self::CatalogNumber => "catalog number",
            Self::AlbumDisambiguation => "album disambiguation",
            Self::AlbumId => "album id",
            Self::Tracks => "tracks",
            Self::MissingTracks => "missing tracks",
            Self::UnmatchedTracks => "unmatched tracks",
            Self::TrackTitle => "track title",
            Self::TrackArtist => "track artist",
            Self::TrackIndex => "track index",
            Self::TrackLength => "track length",
            Self::RecordingId => "recording id",
        }
    }
}

/// Lidarr's `Distance`: penalties between 0 and 1 per name, in the order
/// the names were first added.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Distance {
    penalties: Vec<(Penalty, Vec<f64>)>,
}

impl Distance {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn penalties(&self) -> &[(Penalty, Vec<f64>)] {
        &self.penalties
    }

    /// Upstream's `Reasons`: the names with a penalty above 0, as
    /// `[a, b]`; empty when there are none.
    #[must_use]
    pub fn reasons(&self) -> String {
        let names: Vec<&str> = self
            .penalties
            .iter()
            .filter(|(_, values)| values.iter().any(|value| *value > 0.0))
            .map(|(penalty, _)| penalty.reason())
            .collect();
        if names.is_empty() {
            String::new()
        } else {
            format!("[{}]", names.join(", "))
        }
    }

    #[must_use]
    pub fn max_distance(&self) -> f64 {
        Self::max_of(self.penalties.iter())
    }

    #[allow(clippy::cast_precision_loss)] // Counts of penalties.
    fn max_of<'a>(penalties: impl Iterator<Item = &'a (Penalty, Vec<f64>)>) -> f64 {
        penalties
            .map(|(penalty, values)| values.len() as f64 * penalty.weight())
            .sum()
    }

    #[must_use]
    pub fn raw_distance(&self) -> f64 {
        Self::raw_of(self.penalties.iter())
    }

    fn raw_of<'a>(penalties: impl Iterator<Item = &'a (Penalty, Vec<f64>)>) -> f64 {
        penalties
            .map(|(penalty, values)| values.iter().sum::<f64>() * penalty.weight())
            .sum()
    }

    /// The raw distance over the maximum; 0 without penalties.
    #[must_use]
    pub fn normalized_distance(&self) -> f64 {
        self.normalized_excluding(&[])
    }

    /// Upstream's `NormalizedDistanceExcluding`.
    #[must_use]
    pub fn normalized_excluding(&self, excluded: &[Penalty]) -> f64 {
        let kept = || {
            self.penalties
                .iter()
                .filter(|(penalty, _)| !excluded.contains(penalty))
        };
        let max = Self::max_of(kept());
        if max > 0.0 {
            Self::raw_of(kept()) / max
        } else {
            0.0
        }
    }

    pub fn add(&mut self, penalty: Penalty, distance: f64) {
        match self
            .penalties
            .iter_mut()
            .find(|(known, _)| *known == penalty)
        {
            Some((_, values)) => values.push(distance),
            None => self.penalties.push((penalty, vec![distance])),
        }
    }

    /// `value` as a ratio of `target`, clamped to 0..=1; 0 for a target
    /// of 0 or less.
    pub fn add_ratio(&mut self, penalty: Penalty, value: f64, target: f64) {
        let distance = if target > 0.0 {
            value.min(target).max(0.0) / target
        } else {
            0.0
        };
        self.add(penalty, distance);
    }

    /// One full penalty per unit of difference; a single 0 when equal.
    pub fn add_number(&mut self, penalty: Penalty, value: i32, target: i32) {
        let difference = value.abs_diff(target);
        if difference == 0 {
            self.add(penalty, 0.0);
        }
        for _ in 0..difference {
            self.add(penalty, 1.0);
        }
    }

    /// 1 less the Levenshtein coefficient of the cleaned strings; 1 when
    /// only the value is blank, 0 when both are.
    pub fn add_string(&mut self, penalty: Penalty, value: &str, target: &str) {
        let value = clean(value);
        let target = clean(target);
        let distance = match (value.is_empty(), target.is_empty()) {
            (true, false) => 1.0,
            (true, true) => 0.0,
            _ => 1.0 - levenshtein_coefficient(&value, &target),
        };
        self.add(penalty, distance);
    }

    pub fn add_bool(&mut self, penalty: Penalty, expression: bool) {
        self.add(penalty, if expression { 1.0 } else { 0.0 });
    }

    pub fn add_equality<T: PartialEq>(&mut self, penalty: Penalty, value: &T, options: &[T]) {
        self.add_bool(penalty, !options.contains(value));
    }

    /// The value's place among `options` in steps of `1 / options`; 1 when
    /// it isn't one.
    #[allow(clippy::cast_precision_loss)] // Short lists.
    pub fn add_priority<T: PartialEq>(&mut self, penalty: Penalty, value: &T, options: &[T]) {
        let unit = 1.0 / options.len().max(1) as f64;
        let distance = options
            .iter()
            .position(|option| option == value)
            .map_or(1.0, |index| index as f64 * unit);
        self.add(penalty, distance);
    }

    /// The first option any of `values` is, in steps of `1 / options`; 1
    /// when none is.
    #[allow(clippy::cast_precision_loss)] // Short lists.
    pub fn add_priority_any<T: PartialEq>(
        &mut self,
        penalty: Penalty,
        values: &[T],
        options: &[T],
    ) {
        let distance = options
            .iter()
            .position(|option| values.contains(option))
            .map_or(1.0, |index| index as f64 / options.len() as f64);
        self.add(penalty, distance);
    }
}

/// Upstream's `Clean`: lower case, accents removed, then only what .NET's
/// `char.IsLetterOrDigit` keeps (letters and decimal digits of the Basic
/// Multilingual Plane: .NET looks at UTF-16 units, and a surrogate is
/// neither).
fn clean(input: &str) -> String {
    remove_accent(&input.to_lowercase())
        .chars()
        .filter(|c| {
            c.len_utf16() == 1
                && matches!(
                    get_general_category(*c),
                    GeneralCategory::UppercaseLetter
                        | GeneralCategory::LowercaseLetter
                        | GeneralCategory::TitlecaseLetter
                        | GeneralCategory::ModifierLetter
                        | GeneralCategory::OtherLetter
                        | GeneralCategory::DecimalNumber
                )
        })
        .collect()
}

/// Lidarr's `VariousArtistIds`.
pub const VARIOUS_ARTIST_IDS: [&str; 1] = ["89ad4ac3-39f7-470e-963a-56509c546377"];
const VARIOUS_ARTIST_NAMES: [&str; 4] = ["various artists", "various", "va", "unknown"];
/// Lidarr's `PreferredCountries`, by name.
const PREFERRED_COUNTRIES: [&str; 4] = ["United States", "United Kingdom", "Europe", "[Worldwide]"];

/// What a file's tags read (Lidarr's `ParsedTrackInfo`, the fields the
/// distances use).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileTrackInfo {
    /// The title as tagged (or read from the file's name).
    pub title: Option<String>,
    /// The title without featured artists and edition notes
    /// (`CleanTrackTitle`).
    pub clean_title: Option<String>,
    pub artist_title: Option<String>,
    pub album_title: Option<String>,
    pub track_numbers: Vec<i32>,
    pub disc_number: i32,
    pub disc_count: i32,
    /// The country's name as Lidarr's `IsoCountries` has it.
    pub country: Option<String>,
    pub year: u32,
    pub label: Option<String>,
    pub disambiguation: Option<String>,
    /// The release group's id (Lidarr's `AlbumMBId`).
    pub album_mb_id: Option<String>,
    pub release_mb_id: Option<String>,
    pub recording_mb_id: Option<String>,
    /// Seconds.
    pub duration: f64,
}

/// A file to identify (Lidarr's `LocalTrack`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct LocalTrack {
    pub path: String,
    pub info: FileTrackInfo,
    /// Recording ids AcoustID gave for the file's fingerprint (19k).
    pub acoust_id_results: Option<Vec<String>>,
}

/// A track of a candidate release (Lidarr's `Track`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CandidateTrack {
    pub title: String,
    /// Milliseconds.
    pub duration: i64,
    pub absolute_track_number: i32,
    pub medium_number: i32,
    pub foreign_recording_id: String,
    pub old_foreign_recording_ids: Vec<String>,
    /// The track's artist's name.
    pub artist_name: String,
}

/// A candidate release with its album (Lidarr's `AlbumRelease` and the
/// `Album` it is of).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CandidateRelease {
    pub foreign_release_id: String,
    pub old_foreign_release_ids: Vec<String>,
    pub title: String,
    pub disambiguation: String,
    pub release_date: Option<NaiveDate>,
    /// Its media's formats, one per medium.
    pub media_formats: Vec<String>,
    pub countries: Vec<String>,
    pub labels: Vec<String>,
    pub album_title: String,
    pub album_release_date: Option<NaiveDate>,
    pub album_artist_foreign_id: String,
    pub album_artist_name: String,
    pub tracks: Vec<CandidateTrack>,
}

/// Lidarr's `TrackMapping`: files to tracks by index, with each pair's
/// distance; the files and tracks left over.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TrackMapping {
    /// `(file, track, distance)`, by file.
    pub mapping: Vec<(usize, usize, Distance)>,
    /// Files with no track (`LocalExtra`).
    pub local_extra: Vec<usize>,
    /// Tracks with no file (`MBExtra`).
    pub mb_extra: Vec<usize>,
}

/// Upstream's `GetTotalTrackNumber`: the track's number counted across
/// the earlier media.
#[must_use]
pub fn total_track_number(track: &CandidateTrack, all: &[CandidateTrack]) -> i32 {
    let earlier = all
        .iter()
        .filter(|other| other.medium_number < track.medium_number)
        .count();
    track.absolute_track_number + i32::try_from(earlier).unwrap_or(i32::MAX)
}

/// Lidarr's `TrackDistance`: length (10 s free, 30 s more to a full
/// penalty; the track's length in whole seconds), title, the artist when
/// asked (not for "Various Artists" and the like), the number (on its
/// medium or across them), the recording id and AcoustID's.
#[must_use]
#[allow(clippy::cast_precision_loss)] // Seconds.
pub fn track_distance(
    local: &LocalTrack,
    track: &CandidateTrack,
    total_track_number: i32,
    include_artist: bool,
) -> Distance {
    let mut distance = Distance::new();
    let info = &local.info;
    // Upstream divides the milliseconds as integers.
    let track_length = track.duration / 1000;
    if track_length > 0 {
        let difference = (info.duration - track_length as f64).abs() - 10.0;
        distance.add_ratio(Penalty::TrackLength, difference, 30.0);
    }
    distance.add_string(
        Penalty::TrackTitle,
        info.clean_title.as_deref().unwrap_or_default(),
        &track.title,
    );
    if include_artist
        && let Some(artist) = info
            .artist_title
            .as_deref()
            .filter(|name| !name.trim().is_empty())
        && !VARIOUS_ARTIST_NAMES.contains(&artist.to_lowercase().as_str())
    {
        distance.add_string(Penalty::TrackArtist, artist, &track.artist_name);
    }
    if let Some(&number) = info.track_numbers.first()
        && number > 0
        && track.absolute_track_number > 0
    {
        distance.add_bool(
            Penalty::TrackIndex,
            number != track.absolute_track_number && number != total_track_number,
        );
    }
    if let Some(recording) = info
        .recording_mb_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
    {
        distance.add_bool(
            Penalty::RecordingId,
            recording != track.foreign_recording_id
                && !track
                    .old_foreign_recording_ids
                    .iter()
                    .any(|old| old == recording),
        );
    }
    if let Some(results) = &local.acoust_id_results {
        distance.add_bool(
            Penalty::RecordingId,
            !results.contains(&track.foreign_recording_id),
        );
    }
    distance
}

/// Upstream's `MostCommon`: the value most files share, the first seen
/// among equals; `None` without files.
pub fn most_common<T: PartialEq + Clone>(values: impl Iterator<Item = T>) -> Option<T> {
    let mut counts: Vec<(T, usize)> = Vec::new();
    for value in values {
        match counts.iter_mut().find(|(known, _)| *known == value) {
            Some((_, count)) => *count += 1,
            None => counts.push((value, 1)),
        }
    }
    let best = counts.iter().map(|(_, count)| *count).max()?;
    counts
        .into_iter()
        .find(|(_, count)| *count == best)
        .map(|(value, _)| value)
}

fn blank(text: Option<&str>) -> bool {
    text.is_none_or(|text| text.trim().is_empty())
}

/// Lidarr's `AlbumReleaseDistance`: what the files mostly say (artist,
/// album title, disc count, year, country, label, disambiguation,
/// release id) against the release, then the mapped tracks' distances,
/// and a full penalty per missing track and per unmatched file (at most
/// as many as there are files). `current_year` stands for upstream's
/// `DateTime.Now.Year`.
#[must_use]
#[allow(clippy::cast_precision_loss)] // Years.
pub fn album_release_distance(
    files: &[LocalTrack],
    release: &CandidateRelease,
    mapping: &TrackMapping,
    current_year: i32,
) -> Distance {
    let mut distance = Distance::new();
    let infos = || files.iter().map(|file| &file.info);
    if !VARIOUS_ARTIST_IDS.contains(&release.album_artist_foreign_id.as_str()) {
        let artist = most_common(infos().map(|info| info.artist_title.clone())).flatten();
        distance.add_string(
            Penalty::Artist,
            artist.as_deref().unwrap_or_default(),
            &release.album_artist_name,
        );
    }
    let title = most_common(infos().map(|info| info.album_title.clone())).flatten();
    distance.add_string(
        Penalty::Album,
        title.as_deref().unwrap_or_default(),
        &release.album_title,
    );
    let mut disc_count = most_common(infos().map(|info| info.disc_count)).unwrap_or(0);
    if disc_count == 0 {
        disc_count = infos().map(|info| info.disc_number).max().unwrap_or(0);
    }
    if disc_count > 0 {
        let media = i32::try_from(release.media_formats.len()).unwrap_or(i32::MAX);
        distance.add_number(Penalty::MediaCount, disc_count, media);
    }
    if release
        .media_formats
        .iter()
        .any(|format| format == "Unknown")
    {
        distance.add(Penalty::MediaFormat, 1.0);
    }
    let local_year = most_common(infos().map(|info| info.year)).unwrap_or(0);
    if local_year > 0 && (release.album_release_date.is_some() || release.release_date.is_some()) {
        let album_year = release.album_release_date.map_or(0, |date| date.year());
        let release_year = release.release_date.map_or(0, |date| date.year());
        let local_year = i64::from(local_year);
        if local_year == i64::from(album_year) || local_year == i64::from(release_year) {
            distance.add(Penalty::Year, 0.0);
        } else {
            let remote_year = if album_year > 0 {
                album_year
            } else {
                release_year
            };
            let difference = (local_year - i64::from(remote_year)).abs();
            let most = (i64::from(current_year) - i64::from(remote_year)).abs();
            distance.add_ratio(Penalty::Year, difference as f64, most as f64);
        }
    }
    let country = most_common(infos().map(|info| info.country.clone())).flatten();
    if release.countries.is_empty() {
        // A release without a country takes the full penalty.
        distance.add(Penalty::Country, 1.0);
    } else if let Some(country) = country {
        distance.add_equality(Penalty::Country, &country, &release.countries);
    } else {
        let preferred: Vec<String> = PREFERRED_COUNTRIES
            .iter()
            .map(|&name| name.to_owned())
            .collect();
        distance.add_priority_any(Penalty::Country, &release.countries, &preferred);
    }
    let label = most_common(infos().map(|info| info.label.clone())).flatten();
    if !blank(label.as_deref()) {
        let label = label.unwrap_or_default();
        distance.add_equality(Penalty::Label, &label, &release.labels);
    }
    let disambiguation = most_common(infos().map(|info| info.disambiguation.clone())).flatten();
    if !blank(disambiguation.as_deref()) {
        distance.add_string(
            Penalty::AlbumDisambiguation,
            disambiguation.as_deref().unwrap_or_default(),
            &release.disambiguation,
        );
    }
    let release_id = most_common(infos().map(|info| info.release_mb_id.clone())).flatten();
    if let Some(release_id) = release_id.filter(|id| !id.trim().is_empty()) {
        distance.add_bool(
            Penalty::AlbumId,
            release_id != release.foreign_release_id
                && !release.old_foreign_release_ids.contains(&release_id),
        );
    }
    for (_, _, pair) in &mapping.mapping {
        distance.add(Penalty::Tracks, pair.normalized_distance());
    }
    for _ in mapping.mb_extra.iter().take(files.len()) {
        distance.add(Penalty::MissingTracks, 1.0);
    }
    for _ in mapping.local_extra.iter().take(files.len()) {
        distance.add(Penalty::UnmatchedTracks, 1.0);
    }
    distance
}

/// Lidarr's `MapReleaseTracks`: each file against each track (without
/// the artist), the cheapest assignment by [`munkres`].
#[must_use]
pub fn map_release_tracks(files: &[LocalTrack], tracks: &[CandidateTrack]) -> TrackMapping {
    let mut distances: Vec<Vec<Distance>> = vec![Vec::with_capacity(tracks.len()); files.len()];
    for track in tracks {
        let total = total_track_number(track, tracks);
        for (row, file) in files.iter().enumerate() {
            distances[row].push(track_distance(file, track, total, false));
        }
    }
    let costs: Vec<Vec<f64>> = distances
        .iter()
        .map(|row| row.iter().map(Distance::normalized_distance).collect())
        .collect();
    let mapping: Vec<(usize, usize, Distance)> = munkres(&costs)
        .into_iter()
        .map(|(row, col)| (row, col, distances[row][col].clone()))
        .collect();
    let local_extra = (0..files.len())
        .filter(|row| !mapping.iter().any(|(mapped, _, _)| mapped == row))
        .collect();
    let mb_extra = (0..tracks.len())
        .filter(|col| !mapping.iter().any(|(_, mapped, _)| mapped == col))
        .collect();
    TrackMapping {
        mapping,
        local_extra,
        mb_extra,
    }
}

/// A candidate release with the library's files of its album that count
/// with the files being identified (Lidarr's `CandidateAlbumRelease`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Candidate {
    pub release: CandidateRelease,
    pub existing: Vec<LocalTrack>,
}

/// The best of the candidates for some files (Lidarr's
/// `LocalAlbumRelease` after `GetBestRelease`).
#[derive(Debug, Clone, PartialEq)]
pub struct ReleaseMatch {
    /// Which candidate.
    pub candidate: usize,
    /// The files, then the candidate's existing files not among them (by
    /// path); the mapping's rows index these.
    pub files: Vec<LocalTrack>,
    /// How many of `files` are existing ones, at the end.
    pub existing: usize,
    pub distance: Distance,
    pub mapping: TrackMapping,
}

/// Lidarr's `GetBestRelease`: each candidate's tracks mapped to the files
/// and its existing ones, the release distance normalized; the lowest
/// under 1, the first among equals, stopping at a perfect match.
#[must_use]
pub fn best_release(
    files: &[LocalTrack],
    candidates: &[Candidate],
    current_year: i32,
) -> Option<ReleaseMatch> {
    let mut best: Option<ReleaseMatch> = None;
    let mut best_distance = 1.0;
    for (index, candidate) in candidates.iter().enumerate() {
        let mut all = files.to_vec();
        for extra in &candidate.existing {
            if !all.iter().any(|file| file.path == extra.path) {
                all.push(extra.clone());
            }
        }
        let mapping = map_release_tracks(&all, &candidate.release.tracks);
        let distance = album_release_distance(&all, &candidate.release, &mapping, current_year);
        let normalized = distance.normalized_distance();
        if normalized < best_distance {
            best_distance = normalized;
            best = Some(ReleaseMatch {
                candidate: index,
                existing: all.len() - files.len(),
                files: all,
                distance,
                mapping,
            });
            if normalized == 0.0 {
                break;
            }
        }
    }
    best
}
