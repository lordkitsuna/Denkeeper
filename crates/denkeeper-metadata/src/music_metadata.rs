//! Artists, albums, releases and tracks from MusicBrainz (D177), in the
//! shape upstream Lidarr's `SkyHookProxy` maps its metadata server's
//! answers to (`MapArtistMetadata`, `MapAlbum`, `MapRelease`, `MapTrack`,
//! `FilterAlbums`). Lidarr's server builds those answers from
//! MusicBrainz; here they are built from MusicBrainz's own web service:
//! a release group is an album, a release a release, a track a track
//! (with its recording). Ported from Lidarr (GPLv3, Copyright Team
//! Lidarr).

use chrono::NaiveDate;

use crate::musicbrainz::mb_client::{MusicBrainzClient, MusicBrainzError};
use crate::musicbrainz::mb_models::{MbArtist, MbRelease, MbReleaseGroup};

/// Media Lidarr skips (`NonAudioMedia`): their tracks aren't audio.
const NON_AUDIO_MEDIA: [&str; 8] = [
    "DVD",
    "DVD-Video",
    "Blu-ray",
    "HD-DVD",
    "VCD",
    "SVCD",
    "UMD",
    "VHS",
];
/// Tracks Lidarr skips (`SkippedTracks`).
const SKIPPED_TRACKS: [&str; 1] = ["[data track]"];

/// An artist's metadata (Lidarr's `ArtistMetadata`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicArtist {
    /// The MusicBrainz id.
    pub foreign_artist_id: String,
    pub name: String,
    pub sort_name: String,
    pub disambiguation: String,
    /// MusicBrainz's type: `Person`, `Group`...
    pub artist_type: Option<String>,
    /// Lidarr's `ArtistStatusType`: ended when MusicBrainz says so,
    /// continuing otherwise.
    pub ended: bool,
    pub aliases: Vec<String>,
    /// MusicBrainz's genres, most voted first.
    pub genres: Vec<String>,
    /// MusicBrainz's average, 0 to 5, and its votes.
    pub rating: Option<f64>,
    pub rating_votes: i32,
    /// (MusicBrainz's relationship type, URL).
    pub links: Vec<(String, String)>,
}

/// An album: a release group (Lidarr's `Album`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicAlbum {
    pub foreign_album_id: String,
    pub title: String,
    pub disambiguation: String,
    /// The first release's date; a partial date is its first day.
    pub release_date: Option<NaiveDate>,
    /// Lidarr's `PrimaryAlbumType` name; `Other` when MusicBrainz gives
    /// none.
    pub album_type: String,
    /// Lidarr's `SecondaryAlbumType` names.
    pub secondary_types: Vec<String>,
    /// The releases with tracks; the one with most tracks monitored.
    pub releases: Vec<MusicRelease>,
    /// A release has a front cover in the Cover Art Archive, so the
    /// release group's `front` answers.
    pub has_cover: bool,
}

/// A release of an album (Lidarr's `AlbumRelease`).
#[derive(Debug, Clone, PartialEq)]
pub struct MusicRelease {
    pub foreign_release_id: String,
    pub title: String,
    /// `Official`, `Promotion`, `Bootleg`, `Pseudo-Release`, `Withdrawn`,
    /// `Expunged`, `Cancelled`, or `Unknown` for none (D191).
    pub status: String,
    pub labels: Vec<String>,
    /// ISO 3166-1 codes of its release events.
    pub countries: Vec<String>,
    pub release_date: Option<NaiveDate>,
    pub disambiguation: String,
    /// The media holding its tracks.
    pub media: Vec<MusicMedium>,
    /// Audio tracks only, in order.
    pub tracks: Vec<MusicTrack>,
    /// Milliseconds, the tracks' sum.
    pub duration_ms: i64,
    pub monitored: bool,
    /// The Cover Art Archive has its front cover.
    pub has_front_cover: bool,
}

/// A disc, side or file set (Lidarr's `Medium`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicMedium {
    pub number: i32,
    pub name: String,
    pub format: String,
}

/// A track of a release (Lidarr's `Track`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MusicTrack {
    pub foreign_track_id: String,
    pub foreign_recording_id: String,
    pub title: String,
    /// As printed: `1`, `A1`.
    pub track_number: String,
    /// Its position on the medium.
    pub absolute_track_number: i32,
    pub duration_ms: i64,
    pub medium_number: i32,
    /// The MusicBrainz id of its first credited artist.
    pub artist_id: String,
}

/// An artist with the albums a metadata profile wants, and the other
/// artists their tracks credit.
#[derive(Debug, Clone, PartialEq)]
pub struct ArtistDetails {
    pub artist: MusicArtist,
    pub albums: Vec<MusicAlbum>,
    /// Track artists other than the artist, each once, with what a
    /// credit tells (name, sort name, disambiguation).
    pub credited: Vec<MusicArtist>,
}

/// A metadata profile's allowed names (Lidarr's `FilterAlbums`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AlbumFilter {
    pub primary_types: Vec<String>,
    pub secondary_types: Vec<String>,
    pub release_statuses: Vec<String>,
}

impl AlbumFilter {
    /// Upstream's type rule: an allowed primary type, and either no
    /// secondary type with Studio allowed or an allowed secondary type.
    fn wants_types(&self, album_type: &str, secondary: &[String]) -> bool {
        self.primary_types
            .iter()
            .any(|allowed| allowed == album_type)
            && ((secondary.is_empty() && self.secondary_types.iter().any(|s| s == "Studio"))
                || secondary
                    .iter()
                    .any(|kind| self.secondary_types.contains(kind)))
    }

    /// Upstream's status rule: a release of an allowed status.
    fn wants_releases(&self, releases: &[MusicRelease]) -> bool {
        releases
            .iter()
            .any(|release| self.release_statuses.contains(&release.status))
    }
}

/// Lidarr's `MapArtistMetadata` over MusicBrainz's artist.
#[must_use]
pub fn map_artist(artist: &MbArtist) -> MusicArtist {
    let mut genres = artist.genres.clone();
    genres.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.name.cmp(&b.name)));
    let rating = artist.rating.as_ref();
    MusicArtist {
        foreign_artist_id: artist.id.clone(),
        name: artist.name.clone(),
        sort_name: if artist.sort_name.is_empty() {
            artist.name.clone()
        } else {
            artist.sort_name.clone()
        },
        disambiguation: artist.disambiguation.clone(),
        artist_type: artist.artist_type.clone(),
        ended: artist.life_span.ended == Some(true),
        aliases: artist
            .aliases
            .iter()
            .map(|alias| alias.name.clone())
            .collect(),
        genres: genres.into_iter().map(|genre| genre.name).collect(),
        rating: rating.and_then(|rating| rating.value),
        rating_votes: rating.map_or(0, |rating| rating.votes_count),
        links: artist
            .relations
            .iter()
            .filter_map(|relation| {
                let url = relation.url.as_ref()?;
                Some((relation.relation_type.clone(), url.resource.clone()))
            })
            .collect(),
    }
}

/// MusicBrainz's `YYYY`, `YYYY-MM` or `YYYY-MM-DD`; a partial date is its
/// first day.
#[must_use]
pub fn partial_date(text: &str) -> Option<NaiveDate> {
    let mut parts = text.split('-').map(str::parse::<u32>);
    let year = i32::try_from(parts.next()?.ok()?).ok()?;
    let month = parts.next().map_or(Some(1), Result::ok)?;
    let day = parts.next().map_or(Some(1), Result::ok)?;
    NaiveDate::from_ymd_opt(year, month, day)
}

/// Lidarr's `MapRelease`: media of unknown format named Unknown,
/// non-audio media and data tracks left out, only the media holding the
/// tracks kept, the duration their sum. `None` when no track is left
/// (`MapAlbum` drops such releases).
#[must_use]
pub fn map_release(release: &MbRelease, artist_id: &str) -> Option<MusicRelease> {
    let mut media = Vec::new();
    let mut tracks = Vec::new();
    for medium in &release.media {
        let format = medium
            .format
            .clone()
            .unwrap_or_else(|| "Unknown".to_owned());
        if NON_AUDIO_MEDIA.contains(&format.as_str()) {
            continue;
        }
        let before = tracks.len();
        for track in &medium.tracks {
            if SKIPPED_TRACKS.contains(&track.title.as_str()) {
                continue;
            }
            tracks.push(MusicTrack {
                foreign_track_id: track.id.clone(),
                foreign_recording_id: track.recording.id.clone(),
                title: track.title.clone(),
                track_number: track.number.clone(),
                absolute_track_number: track.position,
                duration_ms: track.length.or(track.recording.length).unwrap_or(0),
                medium_number: medium.position,
                artist_id: track
                    .artist_credit
                    .first()
                    .map_or_else(|| artist_id.to_owned(), |credit| credit.artist.id.clone()),
            });
        }
        if tracks.len() > before {
            media.push(MusicMedium {
                number: medium.position,
                name: medium.title.clone(),
                format,
            });
        }
    }
    if tracks.is_empty() {
        return None;
    }
    let mut countries: Vec<String> = release
        .release_events
        .iter()
        .filter_map(|event| event.area.as_ref())
        .flat_map(|area| area.iso_3166_1_codes.iter().cloned())
        .collect();
    if countries.is_empty() {
        countries.extend(release.country.clone());
    }
    countries.dedup();
    Some(MusicRelease {
        foreign_release_id: release.id.clone(),
        title: release.title.clone(),
        status: release_status(release.status.as_deref()),
        labels: release
            .label_info
            .iter()
            .filter_map(|info| info.label.as_ref().map(|label| label.name.clone()))
            .collect(),
        countries,
        release_date: partial_date(&release.date),
        disambiguation: release.disambiguation.clone(),
        duration_ms: tracks.iter().map(|track| track.duration_ms).sum(),
        media,
        tracks,
        monitored: false,
        has_front_cover: release.cover_art_archive.front,
    })
}

/// MusicBrainz leaves the status out only on incomplete entries: Unknown,
/// which profiles allow as they allow Official unless told otherwise
/// (D191).
fn release_status(status: Option<&str>) -> String {
    status.unwrap_or("Unknown").to_owned()
}

/// Lidarr's `MapAlbum` over a release group and its releases: the release
/// with most tracks (the first of equals) monitored.
#[must_use]
pub fn map_album(group: &MbReleaseGroup, releases: Vec<MusicRelease>) -> MusicAlbum {
    let mut releases = releases;
    let most =
        releases
            .iter()
            .enumerate()
            .fold(
                None,
                |best: Option<(usize, usize)>, (at, release)| match best {
                    Some((_, count)) if count >= release.tracks.len() => best,
                    _ => Some((at, release.tracks.len())),
                },
            );
    if let Some((at, _)) = most {
        releases[at].monitored = true;
    }
    MusicAlbum {
        foreign_album_id: group.id.clone(),
        title: group.title.clone(),
        disambiguation: group.disambiguation.clone(),
        release_date: partial_date(&group.first_release_date),
        album_type: group
            .primary_type
            .clone()
            .unwrap_or_else(|| "Other".to_owned()),
        secondary_types: group.secondary_types.clone(),
        has_cover: releases.iter().any(|release| release.has_front_cover),
        releases,
    }
}

/// An artist with the albums `filter` wants: the artist, its release
/// groups page by page (those it's credited first on), then each wanted group's releases page by page
/// (a page ends at 500 tracks). At one request a second, a large
/// discography takes minutes; only wanted albums' releases are fetched.
///
/// # Errors
/// Any request's failure; nothing partial is returned.
pub async fn artist_details(
    client: &MusicBrainzClient,
    mbid: &str,
    filter: &AlbumFilter,
) -> Result<ArtistDetails, MusicBrainzError> {
    let artist = map_artist(&client.artist(mbid).await?);
    let mut groups = Vec::new();
    loop {
        let page = client
            .release_groups(
                &artist.foreign_artist_id,
                u32::try_from(groups.len()).unwrap_or(u32::MAX),
            )
            .await?;
        let got = page.release_groups.len();
        groups.extend(page.release_groups);
        if got == 0 || groups.len() >= page.release_group_count as usize {
            break;
        }
    }
    let mut albums = Vec::new();
    let mut credited: Vec<MusicArtist> = Vec::new();
    for group in &groups {
        if !credited_first(group, &artist.foreign_artist_id) {
            continue;
        }
        let album_type = group.primary_type.as_deref().unwrap_or("Other");
        if !filter.wants_types(album_type, &group.secondary_types) {
            continue;
        }
        let mut releases = Vec::new();
        let mut offset = 0;
        loop {
            let page = client.releases(&group.id, offset).await?;
            let got = u32::try_from(page.releases.len()).unwrap_or(u32::MAX);
            for release in &page.releases {
                note_credits(release, &artist.foreign_artist_id, &mut credited);
                releases.extend(map_release(release, &artist.foreign_artist_id));
            }
            offset += got;
            if got == 0 || offset >= page.release_count {
                break;
            }
        }
        if filter.wants_releases(&releases) {
            albums.push(map_album(group, releases));
        }
    }
    Ok(ArtistDetails {
        artist,
        albums,
        credited,
    })
}

/// An album as Lidarr's `GetAlbumInfo` gives it: the release group's
/// first credited artist, the album with all its releases, and the
/// track artists other than that one.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumDetails {
    pub artist: MusicArtist,
    pub album: MusicAlbum,
    pub credited: Vec<MusicArtist>,
}

/// One release group with its releases page by page (Lidarr's
/// `GetAlbumInfo`), unfiltered: an album added by hand or kept for its
/// files is whatever its metadata profile says.
///
/// # Errors
/// Any request's failure; a release group without credits is
/// `NotFound`, as it has no artist.
pub async fn album_details(
    client: &MusicBrainzClient,
    mbid: &str,
) -> Result<AlbumDetails, MusicBrainzError> {
    let group = client.release_group(mbid).await?;
    let Some(credit) = group.artist_credit.first() else {
        return Err(MusicBrainzError::NotFound(format!(
            "/release-group/{mbid} artist"
        )));
    };
    let artist = map_artist(&credit.artist);
    let mut releases = Vec::new();
    let mut credited: Vec<MusicArtist> = Vec::new();
    let mut offset = 0;
    loop {
        let page = client.releases(&group.id, offset).await?;
        let got = u32::try_from(page.releases.len()).unwrap_or(u32::MAX);
        for release in &page.releases {
            note_credits(release, &artist.foreign_artist_id, &mut credited);
            releases.extend(map_release(release, &artist.foreign_artist_id));
        }
        offset += got;
        if got == 0 || offset >= page.release_count {
            break;
        }
    }
    Ok(AlbumDetails {
        album: map_album(&group, releases),
        artist,
        credited,
    })
}

/// Whether the artist is a group's first credited artist (or the group
/// has no credits): an album belongs to one artist, its first credited
/// one, so a collaboration is listed once, under that artist.
fn credited_first(group: &MbReleaseGroup, artist_id: &str) -> bool {
    group
        .artist_credit
        .first()
        .is_none_or(|credit| credit.artist.id == artist_id)
}

/// Track artists other than the artist, each once.
fn note_credits(release: &MbRelease, artist_id: &str, credited: &mut Vec<MusicArtist>) {
    let credits = release
        .media
        .iter()
        .flat_map(|medium| &medium.tracks)
        .filter_map(|track| track.artist_credit.first());
    for credit in credits {
        let id = &credit.artist.id;
        if id != artist_id
            && !id.is_empty()
            && !credited.iter().any(|known| &known.foreign_artist_id == id)
        {
            credited.push(map_artist(&credit.artist));
        }
    }
}

/// What a lookup term asks for (Lidarr's `IsMbidQuery`): an id after
/// `lidarr:`, `lidarrid:` or `mbid:`, or in a MusicBrainz artist or
/// release group link (D191; Lidarr #5689), or search text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArtistTerm {
    Id {
        id: String,
        kind: IdKind,
    },
    /// A prefix with no valid id after it: no results, as upstream.
    BadId,
    Text(String),
}

/// What an id names: a pasted link says (D192), a prefix doesn't.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IdKind {
    /// After `lidarr:`, `lidarrid:` or `mbid:`: what the search is for.
    Any,
    /// From a MusicBrainz artist link.
    Artist,
    /// From a MusicBrainz release group link.
    ReleaseGroup,
}

#[must_use]
pub fn parse_artist_term(term: &str) -> ArtistTerm {
    let lower = term.trim().to_lowercase();
    if let Some((_, path)) = lower.split_once("musicbrainz.org/") {
        // `artist/<id>` or `release-group/<id>`, maybe with more after
        // it; any other page (a release's, a recording's) is no id here.
        let mut parts = path.split(['/', '?', '#']);
        let kind = match parts.next().unwrap_or_default() {
            "artist" => IdKind::Artist,
            "release-group" => IdKind::ReleaseGroup,
            _ => return ArtistTerm::BadId,
        };
        let id = parts.next().unwrap_or_default();
        return if is_mbid(id) {
            ArtistTerm::Id {
                id: id.to_owned(),
                kind,
            }
        } else {
            ArtistTerm::BadId
        };
    }
    for prefix in ["lidarr:", "lidarrid:", "mbid:"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let id = rest.trim();
            return if is_mbid(id) {
                ArtistTerm::Id {
                    id: id.to_owned(),
                    kind: IdKind::Any,
                }
            } else {
                ArtistTerm::BadId
            };
        }
    }
    ArtistTerm::Text(lower)
}

/// A UUID's 8-4-4-4-12 hex digits.
fn is_mbid(text: &str) -> bool {
    let parts: Vec<&str> = text.split('-').collect();
    parts.len() == 5
        && parts
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(part, len)| part.len() == len && part.chars().all(|c| c.is_ascii_hexdigit()))
}

/// Lucene's special characters escaped, so search text is only text.
fn escape_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "+-&|!(){}[]^\"~*?:\\/".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Lidarr's `SearchForNewArtist`: an id term looks the artist up, text
/// searches MusicBrainz (best first). A release group's link finds the
/// artist it credits first (D192).
///
/// # Errors
/// The request's failure; an unknown id is no results.
pub async fn search_artists(
    client: &MusicBrainzClient,
    term: &str,
) -> Result<Vec<MusicArtist>, MusicBrainzError> {
    match parse_artist_term(term) {
        ArtistTerm::BadId => Ok(Vec::new()),
        ArtistTerm::Id {
            id,
            kind: IdKind::ReleaseGroup,
        } => {
            let credited = match client.release_group(&id).await {
                Ok(group) => album_hit(&group).artist,
                Err(MusicBrainzError::NotFound(_)) => None,
                Err(error) => return Err(error),
            };
            match credited {
                Some(artist) => artist_by_id(client, &artist.foreign_artist_id).await,
                None => Ok(Vec::new()),
            }
        }
        ArtistTerm::Id { id, .. } => artist_by_id(client, &id).await,
        ArtistTerm::Text(text) if text.is_empty() => Ok(Vec::new()),
        ArtistTerm::Text(text) => Ok(client
            .search_artists(&escape_query(&text))
            .await?
            .artists
            .iter()
            .map(map_artist)
            .collect()),
    }
}

/// The artist with MusicBrainz id `id`, or none when MusicBrainz has no
/// such artist.
async fn artist_by_id(
    client: &MusicBrainzClient,
    id: &str,
) -> Result<Vec<MusicArtist>, MusicBrainzError> {
    match client.artist(id).await {
        Ok(artist) => Ok(vec![map_artist(&artist)]),
        Err(MusicBrainzError::NotFound(_)) => Ok(Vec::new()),
        Err(error) => Err(error),
    }
}

/// An album found by a search, without its releases (fetching them
/// would cost a request each), with its first credited artist.
#[derive(Debug, Clone, PartialEq)]
pub struct AlbumHit {
    pub album: MusicAlbum,
    pub artist: Option<MusicArtist>,
}

fn album_hit(group: &MbReleaseGroup) -> AlbumHit {
    AlbumHit {
        album: map_album(group, Vec::new()),
        artist: group
            .artist_credit
            .first()
            .filter(|credit| !credit.artist.id.is_empty())
            .map(|credit| map_artist(&credit.artist)),
    }
}

/// Lidarr's `SearchForNewAlbum`: an id term looks the release group
/// up, text searches MusicBrainz's release groups (best first). An
/// artist's link is no album: no results, without a request (D192).
///
/// # Errors
/// The request's failure; an unknown id is no results.
pub async fn search_albums(
    client: &MusicBrainzClient,
    term: &str,
) -> Result<Vec<AlbumHit>, MusicBrainzError> {
    match parse_artist_term(term) {
        ArtistTerm::BadId
        | ArtistTerm::Id {
            kind: IdKind::Artist,
            ..
        } => Ok(Vec::new()),
        ArtistTerm::Id { id, .. } => match client.release_group(&id).await {
            Ok(group) => Ok(vec![album_hit(&group)]),
            Err(MusicBrainzError::NotFound(_)) => Ok(Vec::new()),
            Err(error) => Err(error),
        },
        ArtistTerm::Text(text) if text.is_empty() => Ok(Vec::new()),
        ArtistTerm::Text(text) => Ok(client
            .search_release_groups(&escape_query(&text))
            .await?
            .release_groups
            .iter()
            .map(album_hit)
            .collect()),
    }
}

/// Lidarr's `SearchForNewAlbum(title, artist)` as the music list sync
/// maps an album item: an id term looks the release group up; text
/// searches release groups by title, by the artist's name too when the
/// item gives one.
///
/// # Errors
/// The request's failure; an unknown id is no results.
pub async fn search_albums_by(
    client: &MusicBrainzClient,
    term: &str,
    artist: Option<&str>,
) -> Result<Vec<AlbumHit>, MusicBrainzError> {
    let artist = artist.map(str::trim).filter(|name| !name.is_empty());
    match (parse_artist_term(term), artist) {
        (ArtistTerm::Text(text), Some(artist)) if !text.is_empty() => Ok(client
            .search_release_groups(&format!(
                "releasegroup:({}) AND artist:({})",
                escape_query(&text),
                escape_query(&artist.to_lowercase())
            ))
            .await?
            .release_groups
            .iter()
            .map(album_hit)
            .collect()),
        _ => search_albums(client, term).await,
    }
}

/// A release group in a MusicBrainz series: what a MusicBrainz Series
/// list gives (Lidarr's metadata server answers with the artists too;
/// MusicBrainz's series doesn't, so the sync looks each album up).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeriesAlbum {
    pub foreign_album_id: String,
    pub title: String,
}

/// The release groups of a MusicBrainz series, in its order.
///
/// # Errors
/// The request's failure, an unknown series included.
pub async fn series_albums(
    client: &MusicBrainzClient,
    series_id: &str,
) -> Result<Vec<SeriesAlbum>, MusicBrainzError> {
    Ok(client
        .series(series_id)
        .await?
        .relations
        .into_iter()
        .filter_map(|relation| relation.release_group)
        .filter(|group| !group.id.is_empty())
        .map(|group| SeriesAlbum {
            foreign_album_id: group.id,
            title: group.title,
        })
        .collect())
}

/// One of `/api/v1/search`'s results.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchHit {
    Artist(MusicArtist),
    Album(AlbumHit),
}

/// Lidarr's `SearchForNewEntity`: an id is an artist's, else an
/// album's (a pasted link's kind says which, D192); text searches
/// artists and albums, merged by MusicBrainz's score (an artist first
/// on a tie), where Lidarr's metadata server answers one mixed search.
///
/// # Errors
/// A request's failure; an unknown id is no results.
pub async fn search_all(
    client: &MusicBrainzClient,
    term: &str,
) -> Result<Vec<SearchHit>, MusicBrainzError> {
    match parse_artist_term(term) {
        ArtistTerm::BadId => Ok(Vec::new()),
        ArtistTerm::Id {
            id,
            kind: IdKind::Artist,
        } => Ok(artist_by_id(client, &id)
            .await?
            .into_iter()
            .map(SearchHit::Artist)
            .collect()),
        ArtistTerm::Id {
            kind: IdKind::ReleaseGroup,
            ..
        } => Ok(search_albums(client, term)
            .await?
            .into_iter()
            .map(SearchHit::Album)
            .collect()),
        ArtistTerm::Id { id, .. } => match client.artist(&id).await {
            Ok(artist) => Ok(vec![SearchHit::Artist(map_artist(&artist))]),
            Err(MusicBrainzError::NotFound(_)) => Ok(search_albums(client, &format!("mbid:{id}"))
                .await?
                .into_iter()
                .map(SearchHit::Album)
                .collect()),
            Err(error) => Err(error),
        },
        ArtistTerm::Text(text) if text.is_empty() => Ok(Vec::new()),
        ArtistTerm::Text(text) => {
            let query = escape_query(&text);
            let artists = client.search_artists(&query).await?.artists;
            let groups = client.search_release_groups(&query).await?.release_groups;
            let mut hits: Vec<(u32, usize, SearchHit)> = artists
                .iter()
                .map(|artist| {
                    (
                        artist.score.unwrap_or(0),
                        0,
                        SearchHit::Artist(map_artist(artist)),
                    )
                })
                .chain(groups.iter().map(|group| {
                    (
                        group.score.unwrap_or(0),
                        1,
                        SearchHit::Album(album_hit(group)),
                    )
                }))
                .collect();
            // Stable: each source keeps its own order within a score.
            hits.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
            Ok(hits.into_iter().map(|(_, _, hit)| hit).collect())
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn release(value: serde_json::Value) -> MbRelease {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn partial_dates_are_their_first_day() {
        assert_eq!(partial_date("1969"), NaiveDate::from_ymd_opt(1969, 1, 1));
        assert_eq!(partial_date("1969-09"), NaiveDate::from_ymd_opt(1969, 9, 1));
        assert_eq!(
            partial_date("1969-09-26"),
            NaiveDate::from_ymd_opt(1969, 9, 26)
        );
        assert_eq!(partial_date(""), None);
        assert_eq!(partial_date("1969-13"), None);
    }

    #[test]
    fn a_release_keeps_audio_media_and_real_tracks() {
        let mapped = map_release(
            &release(json!({
                "id": "r1", "title": "Possible Songs", "status": "Official", "date": "2001-05",
                "release-events": [{"area": {"name": "United Kingdom", "iso-3166-1-codes": ["GB"]}}],
                "label-info": [{"label": {"name": "Made Up"}}, {"label": null}],
                "media": [
                    {"position": 1, "format": "CD", "title": "", "tracks": [
                        {"id": "t1", "number": "1", "title": "First", "position": 1, "length": 200000,
                         "recording": {"id": "rec1"}, "artist-credit": [{"artist": {"id": "a1", "name": "Artist"}}]},
                        {"id": "t2", "number": "2", "title": "[data track]", "position": 2,
                         "recording": {"id": "rec2"}},
                        {"id": "t3", "number": "3", "title": "Duet", "position": 3,
                         "recording": {"id": "rec3", "length": 100000},
                         "artist-credit": [{"artist": {"id": "a2", "name": "Guest"}}]}
                    ]},
                    {"position": 2, "format": "DVD-Video", "tracks": [
                        {"id": "t4", "number": "1", "title": "Video", "position": 1, "recording": {"id": "rec4"}}
                    ]},
                    {"position": 3, "tracks": [
                        {"id": "t5", "number": "1", "title": "Bonus", "position": 1, "length": 1000,
                         "recording": {"id": "rec5"}}
                    ]}
                ]
            })),
            "a1",
        )
        .unwrap();
        assert_eq!(
            mapped
                .tracks
                .iter()
                .map(|t| (
                    t.foreign_track_id.as_str(),
                    t.medium_number,
                    t.artist_id.as_str()
                ))
                .collect::<Vec<_>>(),
            [("t1", 1, "a1"), ("t3", 1, "a2"), ("t5", 3, "a1")]
        );
        assert_eq!(
            mapped.tracks[1].duration_ms, 100_000,
            "the recording's length"
        );
        assert_eq!(
            mapped.media,
            [
                MusicMedium {
                    number: 1,
                    name: String::new(),
                    format: "CD".to_owned()
                },
                MusicMedium {
                    number: 3,
                    name: String::new(),
                    format: "Unknown".to_owned()
                },
            ]
        );
        assert_eq!(mapped.duration_ms, 301_000);
        assert_eq!(mapped.countries, ["GB"]);
        assert_eq!(mapped.labels, ["Made Up"]);
        assert_eq!(mapped.release_date, NaiveDate::from_ymd_opt(2001, 5, 1));
        assert!(
            map_release(&release(json!({"id": "r2", "media": []})), "a1").is_none(),
            "a release without audio media is left out"
        );
    }

    #[test]
    fn the_release_with_most_tracks_is_monitored() {
        let make = |id: &str, tracks: usize| MusicRelease {
            foreign_release_id: id.to_owned(),
            title: String::new(),
            status: "Official".to_owned(),
            labels: Vec::new(),
            countries: Vec::new(),
            release_date: None,
            disambiguation: String::new(),
            media: Vec::new(),
            tracks: vec![
                MusicTrack {
                    foreign_track_id: String::new(),
                    foreign_recording_id: String::new(),
                    title: String::new(),
                    track_number: String::new(),
                    absolute_track_number: 1,
                    duration_ms: 0,
                    medium_number: 1,
                    artist_id: String::new(),
                };
                tracks
            ],
            duration_ms: 0,
            monitored: false,
            has_front_cover: false,
        };
        let group: MbReleaseGroup = serde_json::from_value(
            json!({"id": "g", "title": "Album", "first-release-date": "1999"}),
        )
        .unwrap();
        let album = map_album(&group, vec![make("a", 10), make("b", 12), make("c", 12)]);
        assert_eq!(
            album
                .releases
                .iter()
                .map(|r| r.monitored)
                .collect::<Vec<_>>(),
            [false, true, false]
        );
        assert_eq!(album.album_type, "Other");
    }

    #[test]
    fn the_filter_follows_lidarrs_rules() {
        let filter = AlbumFilter {
            primary_types: vec!["Album".to_owned()],
            secondary_types: vec!["Studio".to_owned()],
            release_statuses: vec!["Official".to_owned()],
        };
        assert!(
            filter.wants_types("Album", &[]),
            "a studio album without secondary types passes the filter"
        );
        assert!(
            !filter.wants_types("Album", &["Live".to_owned()]),
            "a secondary type the profile lacks fails the filter"
        );
        assert!(
            !filter.wants_types("Single", &[]),
            "a primary type the profile lacks fails the filter"
        );
        let live = AlbumFilter {
            secondary_types: vec!["Live".to_owned()],
            ..filter
        };
        assert!(
            !live.wants_types("Album", &[]),
            "no secondary type needs Studio"
        );
        assert!(
            live.wants_types("Album", &["Live".to_owned(), "Remix".to_owned()]),
            "one wanted secondary type is enough"
        );
    }

    #[test]
    fn a_release_without_a_status_is_unknown() {
        assert_eq!(release_status(None), "Unknown");
        assert_eq!(release_status(Some("Withdrawn")), "Withdrawn");
    }

    #[test]
    fn terms_are_ids_or_text() {
        let id = |kind| ArtistTerm::Id {
            id: "b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d".to_owned(),
            kind,
        };
        assert_eq!(
            parse_artist_term("lidarr:B10BBBFC-CF9E-42E0-BE17-E2C3E1D2600D"),
            id(IdKind::Any)
        );
        assert_eq!(parse_artist_term("mbid: nope"), ArtistTerm::BadId);
        // Links pasted from MusicBrainz (D191), with what they name
        // (D192).
        for (link, kind) in [
            (
                "https://musicbrainz.org/artist/b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d",
                IdKind::Artist,
            ),
            (
                " https://beta.musicbrainz.org/artist/B10BBBFC-CF9E-42E0-BE17-E2C3E1D2600D/releases ",
                IdKind::Artist,
            ),
            (
                "musicbrainz.org/release-group/b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d?tab=1",
                IdKind::ReleaseGroup,
            ),
            (
                "http://www.musicbrainz.org/release-group/b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d#x",
                IdKind::ReleaseGroup,
            ),
        ] {
            assert_eq!(parse_artist_term(link), id(kind), "{link}");
        }
        for link in [
            "https://musicbrainz.org/release/b10bbbfc-cf9e-42e0-be17-e2c3e1d2600d",
            "https://musicbrainz.org/artist/nope",
            "https://musicbrainz.org/",
        ] {
            assert_eq!(parse_artist_term(link), ArtistTerm::BadId, "{link}");
        }
        assert_eq!(
            parse_artist_term(" The Band "),
            ArtistTerm::Text("the band".to_owned())
        );
        assert_eq!(escape_query("AC/DC (live)"), "AC\\/DC \\(live\\)");
    }

    /// A release looked up by its id (D198) carries its release group and
    /// credits, which a browse leaves out.
    #[test]
    fn a_looked_up_release_carries_its_release_group() {
        let looked_up = release(json!({
            "id": "r1", "title": "Possible Songs", "status": "Official", "date": "2001",
            "artist-credit": [{"artist": {"id": "a1", "name": "Artist"}}],
            "release-group": {
                "id": "g1", "title": "Possible Songs", "primary-type": "Album",
                "first-release-date": "2000-03",
                "artist-credit": [{"artist": {"id": "a1", "name": "Artist"}}]
            },
            "media": [{"position": 1, "format": "CD", "tracks": [
                {"id": "t1", "number": "1", "title": "First", "position": 1, "length": 1000,
                 "recording": {"id": "rec1"}}
            ]}]
        }));
        let group = looked_up.release_group.clone().unwrap_or_default();
        assert_eq!(
            (group.id.as_str(), group.artist_credit.len()),
            ("g1", 1),
            "the release group with its credits"
        );
        assert_eq!(
            looked_up
                .artist_credit
                .first()
                .map(|credit| credit.artist.name.as_str()),
            Some("Artist"),
            "the release's own credits"
        );
        let album = map_album(&group, map_release(&looked_up, "a1").into_iter().collect());
        assert_eq!(
            (album.releases.len(), album.release_date),
            (1, NaiveDate::from_ymd_opt(2000, 3, 1)),
            "mapped as an album of that one release"
        );
        let browsed = release(json!({"id": "r2", "title": "x"}));
        assert!(
            browsed.release_group.is_none() && browsed.artist_credit.is_empty(),
            "a browse's release has neither"
        );
    }
}
