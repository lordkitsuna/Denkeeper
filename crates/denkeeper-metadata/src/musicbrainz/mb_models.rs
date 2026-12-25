//! The fields of MusicBrainz's JSON the music library reads. Missing
//! fields default, as MusicBrainz leaves many out.

use serde::Deserialize;

/// `GET /artist/{mbid}?inc=aliases+genres+ratings+url-rels`, and an entry
/// of a search or a track's credit (fewer fields).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbArtist {
    pub id: String,
    pub name: String,
    pub sort_name: String,
    pub disambiguation: String,
    /// `Person`, `Group`, `Orchestra`...
    #[serde(rename = "type")]
    pub artist_type: Option<String>,
    pub life_span: MbLifeSpan,
    pub aliases: Vec<MbAlias>,
    pub genres: Vec<MbGenre>,
    pub rating: Option<MbRating>,
    pub relations: Vec<MbRelation>,
    /// A search hit's score, 0 to 100.
    pub score: Option<u32>,
    pub country: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbLifeSpan {
    pub ended: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbAlias {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbGenre {
    pub name: String,
    pub count: i32,
}

/// Votes and their average, 0 to 5.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbRating {
    pub value: Option<f64>,
    pub votes_count: i32,
}

/// A relationship; only URL ones are asked for.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbRelation {
    /// `official homepage`, `discogs`, `wikidata`...
    #[serde(rename = "type")]
    pub relation_type: String,
    pub url: Option<MbUrl>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbUrl {
    pub resource: String,
}

/// `GET /release-group?artist=`: one page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbReleaseGroupBrowse {
    pub release_group_count: u32,
    pub release_group_offset: u32,
    pub release_groups: Vec<MbReleaseGroup>,
}

/// A release group: Lidarr's album.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbReleaseGroup {
    pub id: String,
    pub title: String,
    pub disambiguation: String,
    pub primary_type: Option<String>,
    pub secondary_types: Vec<String>,
    /// `YYYY`, `YYYY-MM` or `YYYY-MM-DD`; empty when unknown.
    pub first_release_date: String,
    pub artist_credit: Vec<MbArtistCredit>,
    /// A search hit's score, 0 to 100.
    pub score: Option<u32>,
}

/// `GET /series/{mbid}?inc=release-group-rels`: a series and the
/// release groups in it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbSeries {
    pub id: String,
    pub name: String,
    pub relations: Vec<MbSeriesRelation>,
}

/// One of a series' relationships; only release groups are asked for.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbSeriesRelation {
    /// `part of` for a release group in the series.
    #[serde(rename = "type")]
    pub relation_type: String,
    pub release_group: Option<MbReleaseGroup>,
}

/// `GET /release-group?query=`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbReleaseGroupSearch {
    pub release_groups: Vec<MbReleaseGroup>,
}

/// `GET /release?release-group=`: one page.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbReleaseBrowse {
    pub release_count: u32,
    pub release_offset: u32,
    pub releases: Vec<MbRelease>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbRelease {
    pub id: String,
    pub title: String,
    pub status: Option<String>,
    pub disambiguation: String,
    pub date: String,
    pub country: Option<String>,
    pub release_events: Vec<MbReleaseEvent>,
    pub label_info: Vec<MbLabelInfo>,
    pub media: Vec<MbMedium>,
    pub cover_art_archive: MbCoverArtArchive,
    /// The release's credits: given by a lookup with `artist-credits`.
    pub artist_credit: Vec<MbArtistCredit>,
    /// The release group it is of: given by a lookup with
    /// `release-groups` (with its credits when `artist-credits` too).
    pub release_group: Option<MbReleaseGroup>,
}

/// Whether the Cover Art Archive has images of a release.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbCoverArtArchive {
    pub front: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbReleaseEvent {
    pub area: Option<MbArea>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbArea {
    pub name: String,
    pub iso_3166_1_codes: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbLabelInfo {
    pub label: Option<MbLabel>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbLabel {
    pub name: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbMedium {
    pub position: i32,
    pub title: String,
    /// `CD`, `Digital Media`, `12" Vinyl`, `DVD-Video`...; absent when
    /// unknown.
    pub format: Option<String>,
    pub tracks: Vec<MbTrack>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct MbTrack {
    pub id: String,
    /// As printed: `1`, `A1`.
    pub number: String,
    pub title: String,
    pub position: i32,
    /// Milliseconds.
    pub length: Option<i64>,
    pub recording: MbRecording,
    pub artist_credit: Vec<MbArtistCredit>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbRecording {
    pub id: String,
    pub length: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbArtistCredit {
    pub artist: MbArtist,
}

/// `GET /artist?query=`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbArtistSearch {
    pub artists: Vec<MbArtist>,
}

/// `GET /recording/{mbid}?inc=releases`: a recording and the releases it
/// is on (without their media).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MbRecordingReleases {
    pub id: String,
    pub title: String,
    pub releases: Vec<MbRelease>,
}
