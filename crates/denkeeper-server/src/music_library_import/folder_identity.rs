//! Who a music folder is by (D196, 22h), from a few of its files' tags
//! and its name: the MusicBrainz artist id most of the files carry
//! (Picard's tags), else the album artist or artist most of them name,
//! else the folder's name. A folder of various artists isn't guessed at.
//! MusicBrainz's artists are ranked against the name searched for, and
//! the best proposed for the user to confirm.

use std::collections::HashSet;

use denkeeper_metadata::MusicArtist;
use denkeeper_parser::music_title;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::music_import::audio_tag::AudioTag;

/// MusicBrainz's artist for compilations.
pub const VARIOUS_ARTISTS_ID: &str = "89ad4ac3-39f7-470e-963a-56509c546377";

/// Files whose tags are read per folder, spread over it.
pub const SAMPLE_FILES: usize = 8;

/// Candidates kept per folder: the best and a few others.
pub const CANDIDATES: usize = 5;

/// Names (of a folder or an album artist) that mean many artists.
const VARIOUS_NAMES: &[&str] = &[
    "various artists",
    "various",
    "va",
    "v.a.",
    "v/a",
    "compilation",
    "compilations",
    "soundtrack",
    "soundtracks",
];

/// What a folder's candidates were found by, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Basis {
    /// The MusicBrainz artist id in the tags.
    TagId,
    /// The album artist or artist in the tags.
    Tags,
    /// The folder's name.
    Folder,
    /// The user's search.
    Search,
}

impl Basis {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::TagId => "tag-id",
            Self::Tags => "tags",
            Self::Folder => "folder",
            Self::Search => "search",
        }
    }
}

/// What a folder's files and name say about its artist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderIdentity {
    /// The MusicBrainz artist id most tagged files carry, with the name
    /// the tags give it (searched for when MusicBrainz no longer knows
    /// the id).
    Id { id: String, name: Option<String> },
    /// A name to search MusicBrainz for.
    Name { name: String, basis: Basis },
    /// Various artists: the user picks. `basis` says what showed it.
    Various { basis: Basis },
}

/// Who the folder `folder_name` is by, from its files' `tags` (those
/// that couldn't be read are passed over). In order: the album artist id
/// most files carry (MusicBrainz's Various Artists meaning a
/// compilation), an album artist most name that means various artists,
/// the artist id most carry, the album artist or else artist most name;
/// files naming artists without most sharing one are a compilation;
/// failing all that, the folder's name.
#[must_use]
pub fn folder_identity(folder_name: &str, tags: &[AudioTag]) -> FolderIdentity {
    let tagged: Vec<&AudioTag> = tags.iter().filter(|tag| tag.is_valid).collect();
    let out_of = tagged.len();
    let album_artist_id = majority(
        tagged
            .iter()
            .filter_map(|tag| first_mbid(tag.musicbrainz_release_artist_id.as_deref())),
        out_of,
    );
    let album_artist = majority(
        tagged
            .iter()
            .filter_map(|tag| first_name(&tag.album_artists)),
        out_of,
    );
    let artist = majority(
        tagged.iter().filter_map(|tag| first_name(&tag.performers)),
        out_of,
    );
    let name = album_artist.clone().or(artist);
    if let Some(id) = album_artist_id {
        if id == VARIOUS_ARTISTS_ID {
            return FolderIdentity::Various {
                basis: Basis::TagId,
            };
        }
        return FolderIdentity::Id { id, name };
    }
    if album_artist.as_deref().is_some_and(is_various) {
        return FolderIdentity::Various { basis: Basis::Tags };
    }
    let artist_id = majority(
        tagged
            .iter()
            .filter_map(|tag| first_mbid(tag.musicbrainz_artist_id.as_deref())),
        out_of,
    );
    if let Some(id) = artist_id.filter(|id| id != VARIOUS_ARTISTS_ID) {
        return FolderIdentity::Id { id, name };
    }
    if let Some(name) = name {
        if is_various(&name) {
            return FolderIdentity::Various { basis: Basis::Tags };
        }
        return FolderIdentity::Name {
            name,
            basis: Basis::Tags,
        };
    }
    let naming = tagged
        .iter()
        .filter(|tag| {
            first_name(&tag.album_artists).is_some() || first_name(&tag.performers).is_some()
        })
        .count();
    if naming * 2 > out_of {
        return FolderIdentity::Various { basis: Basis::Tags };
    }
    if is_various(folder_name) {
        return FolderIdentity::Various {
            basis: Basis::Folder,
        };
    }
    FolderIdentity::Name {
        name: folder_search_name(folder_name),
        basis: Basis::Folder,
    }
}

/// Whether a name means various artists (`Various Artists`, `VA`,
/// `Compilations`, `Soundtracks`).
#[must_use]
pub fn is_various(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    VARIOUS_NAMES.contains(&lower.as_str())
}

/// The artist's name in a folder's name: an `Artist - Album` folder's
/// first part, without trailing notes in brackets (`Artist (2001)`,
/// `Artist [FLAC]`). The whole name when nothing is left.
#[must_use]
pub fn folder_search_name(name: &str) -> String {
    let mut text = name.trim();
    if let Some((artist, _)) = text.split_once(" - ")
        && !artist.trim().is_empty()
    {
        text = artist.trim();
    }
    loop {
        let open = match text.chars().next_back() {
            Some(')') => '(',
            Some(']') => '[',
            _ => break,
        };
        match text.rfind(open).map(|at| text[..at].trim_end()) {
            Some(rest) if !rest.is_empty() => text = rest,
            _ => break,
        }
    }
    text.to_owned()
}

/// The value more than half of `out_of` files carry, compared ignoring
/// case; its first spelling.
fn majority(values: impl Iterator<Item = String>, out_of: usize) -> Option<String> {
    let mut counts: Vec<(String, usize)> = Vec::new();
    for value in values {
        match counts
            .iter_mut()
            .find(|(seen, _)| seen.to_lowercase() == value.to_lowercase())
        {
            Some((_, count)) => *count += 1,
            None => counts.push((value, 1)),
        }
    }
    let (value, count) = counts.into_iter().max_by_key(|(_, count)| *count)?;
    (count * 2 > out_of).then_some(value)
}

fn first_name(names: &[String]) -> Option<String> {
    names
        .iter()
        .map(|name| name.trim())
        .find(|name| !name.is_empty())
        .map(str::to_owned)
}

/// The first MusicBrainz id in a tag, which Picard writes several of
/// apart (`id1; id2`, `id1/id2`), lowercase.
fn first_mbid(text: Option<&str>) -> Option<String> {
    text?
        .split([';', '/', ',', ' '])
        .map(str::trim)
        .find(|part| is_mbid(part))
        .map(str::to_lowercase)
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

/// Up to `count` of `len` items, spread evenly from the first: which of
/// a folder's files have their tags read.
#[must_use]
pub fn sample_indices(len: usize, count: usize) -> Vec<usize> {
    if len <= count {
        return (0..len).collect();
    }
    (0..count).map(|step| step * len / count).collect()
}

/// An artist as MusicBrainz's search or lookup gave it: what ranking
/// reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ArtistHit {
    pub foreign_artist_id: String,
    pub name: String,
    /// MusicBrainz's sort name (`Beatles, The`).
    pub sort_name: String,
    pub disambiguation: String,
    pub artist_type: Option<String>,
    pub aliases: Vec<String>,
}

impl ArtistHit {
    #[must_use]
    pub fn from_artist(artist: &MusicArtist) -> Self {
        Self {
            foreign_artist_id: artist.foreign_artist_id.clone(),
            name: artist.name.clone(),
            sort_name: artist.sort_name.clone(),
            disambiguation: artist.disambiguation.clone(),
            artist_type: artist.artist_type.clone(),
            aliases: artist.aliases.clone(),
        }
    }
}

/// An artist offered for a folder, as its candidates keep it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCandidate {
    pub foreign_artist_id: String,
    pub name: String,
    #[serde(default)]
    pub disambiguation: String,
    #[serde(default)]
    pub artist_type: Option<String>,
    /// Already in the library, under another folder: not to be added.
    #[serde(default)]
    pub existing: bool,
    /// Found by the tags' id, or its name, sort name or an alias is the
    /// name searched for.
    #[serde(default)]
    pub exact: bool,
}

impl FolderCandidate {
    /// `Name (disambiguation), Type`, as the page offers it.
    #[must_use]
    pub fn label(&self) -> String {
        let mut label = self.name.clone();
        if !self.disambiguation.trim().is_empty() {
            label = format!("{label} ({})", self.disambiguation.trim());
        }
        if let Some(kind) = self.artist_type.as_deref().filter(|kind| !kind.is_empty()) {
            label = format!("{label}, {kind}");
        }
        label
    }
}

/// A folder's stored candidates; none when they can't be read.
#[must_use]
pub fn candidates_of(value: &Value) -> Vec<FolderCandidate> {
    serde_json::from_value(value.clone()).unwrap_or_default()
}

/// Candidates as stored.
#[must_use]
pub fn candidates_value(candidates: &[FolderCandidate]) -> Value {
    serde_json::to_value(candidates).unwrap_or_else(|_| Value::Array(Vec::new()))
}

/// Ranks MusicBrainz's artists for `term`: those whose name, sort name
/// or an alias is `term` (both cleaned as Lidarr cleans artist names)
/// first, then the others, each in MusicBrainz's order (its best first).
/// The first [`CANDIDATES`], marked when `library` (MusicBrainz ids) has
/// them.
#[must_use]
pub fn rank_candidates(
    term: &str,
    hits: &[ArtistHit],
    library: &HashSet<String>,
) -> Vec<FolderCandidate> {
    let wanted = music_title::clean_artist_name(term);
    let mut ranked: Vec<FolderCandidate> = hits
        .iter()
        .filter(|hit| !hit.foreign_artist_id.is_empty())
        .map(|hit| FolderCandidate {
            foreign_artist_id: hit.foreign_artist_id.clone(),
            name: hit.name.clone(),
            disambiguation: hit.disambiguation.clone(),
            artist_type: hit.artist_type.clone(),
            existing: library.contains(&hit.foreign_artist_id),
            exact: !wanted.is_empty() && names_match(&wanted, hit),
        })
        .collect();
    // Stable: MusicBrainz's order stays within each group.
    ranked.sort_by_key(|candidate| !candidate.exact);
    ranked.truncate(CANDIDATES);
    ranked
}

fn names_match(wanted: &str, hit: &ArtistHit) -> bool {
    std::iter::once(&hit.name)
        .chain(std::iter::once(&hit.sort_name))
        .chain(&hit.aliases)
        .any(|name| music_title::clean_artist_name(name) == wanted)
}

/// Where identifying leaves a folder, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// One artist fits: proposed, confirmed with the others or alone.
    Proposed,
    /// The best offered, chosen but not certain: confirmed alone.
    Guessed,
    /// None chosen: the user picks, searches or leaves the folder out.
    Unmatched,
}

impl Verdict {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Proposed => "proposed",
            Self::Guessed => "guessed",
            Self::Unmatched => "unmatched",
        }
    }
}

/// The verdict on ranked candidates: the chosen one's id, and why the
/// user is needed when they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub verdict: Verdict,
    pub chosen: Option<String>,
    pub message: Option<String>,
}

/// What to propose from `candidates` (ranked) found by `basis`: the
/// best, proposed when found by the tags' id or as the only artist of
/// that name, guessed otherwise; none when there is none, or the best is
/// in the library already (under another folder).
#[must_use]
pub fn propose(basis: Basis, candidates: &[FolderCandidate]) -> Proposal {
    let Some(best) = candidates.first() else {
        return Proposal {
            verdict: Verdict::Unmatched,
            chosen: None,
            message: Some("MusicBrainz found no artist by that name".to_owned()),
        };
    };
    if best.existing {
        return Proposal {
            verdict: Verdict::Unmatched,
            chosen: None,
            message: Some(format!(
                "Taken for {}, who is already in the library under another folder",
                best.name
            )),
        };
    }
    let namesakes = candidates
        .iter()
        .filter(|candidate| candidate.exact)
        .count();
    let (verdict, message) = if basis == Basis::TagId || (best.exact && namesakes == 1) {
        (Verdict::Proposed, None)
    } else if best.exact {
        (
            Verdict::Guessed,
            Some("Several artists have this name: check it's the right one".to_owned()),
        )
    } else {
        (
            Verdict::Guessed,
            Some("MusicBrainz's best match has another name: check it".to_owned()),
        )
    };
    Proposal {
        verdict,
        chosen: Some(best.foreign_artist_id.clone()),
        message,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "11111111-2222-3333-4444-555555555555";

    fn tag(album_artist: &str, artist: &str) -> AudioTag {
        AudioTag {
            album_artists: vec![album_artist.to_owned()],
            performers: vec![artist.to_owned()],
            is_valid: true,
            ..AudioTag::default()
        }
    }

    fn hit(id: &str, name: &str) -> ArtistHit {
        ArtistHit {
            foreign_artist_id: id.to_owned(),
            name: name.to_owned(),
            ..ArtistHit::default()
        }
    }

    #[test]
    fn the_tags_id_comes_first() {
        let mut tagged = tag("Made Up Band", "Made Up Band");
        tagged.musicbrainz_release_artist_id = Some(format!("{}; {ID}", ID.to_uppercase()));
        let tags = vec![tagged.clone(), tagged, tag("Made Up Band", "Someone")];
        assert_eq!(
            folder_identity("Whatever", &tags),
            FolderIdentity::Id {
                id: ID.to_owned(),
                name: Some("Made Up Band".to_owned())
            },
            "most files carry the id; the first of several, lowercase"
        );
        let mut by_artist = tag("", "Made Up Band");
        by_artist.album_artists.clear();
        by_artist.musicbrainz_artist_id = Some(ID.to_owned());
        assert_eq!(
            folder_identity("Whatever", &[by_artist]),
            FolderIdentity::Id {
                id: ID.to_owned(),
                name: Some("Made Up Band".to_owned())
            },
            "the artist id without an album artist id"
        );
    }

    #[test]
    fn names_come_from_the_tags_then_the_folder() {
        let tags = vec![
            tag("Made Up Band", "Made Up Band feat. Someone"),
            tag("made up band", "Made Up Band"),
            tag("Other", "Other"),
        ];
        assert_eq!(
            folder_identity("Folder", &tags),
            FolderIdentity::Name {
                name: "Made Up Band".to_owned(),
                basis: Basis::Tags
            },
            "the album artist most files name, ignoring case"
        );
        let unreadable = AudioTag::default();
        assert_eq!(
            folder_identity("Made Up Band (2004) [FLAC]", &[unreadable]),
            FolderIdentity::Name {
                name: "Made Up Band".to_owned(),
                basis: Basis::Folder
            },
            "unreadable files leave the folder's name"
        );
        assert_eq!(
            folder_identity("Made Up Band - First Album (2001)", &[]),
            FolderIdentity::Name {
                name: "Made Up Band".to_owned(),
                basis: Basis::Folder
            },
            "an album folder's artist part"
        );
    }

    #[test]
    fn various_artists_are_left_for_the_user() {
        let mut compilation = tag("Various Artists", "Someone");
        compilation.musicbrainz_release_artist_id = Some(VARIOUS_ARTISTS_ID.to_owned());
        assert_eq!(
            folder_identity("Hits", &[compilation]),
            FolderIdentity::Various {
                basis: Basis::TagId
            },
            "MusicBrainz's Various Artists id"
        );
        assert_eq!(
            folder_identity("Hits", &[tag("VA", "Someone"), tag("VA", "Other")]),
            FolderIdentity::Various { basis: Basis::Tags },
            "an album artist meaning various artists"
        );
        assert_eq!(
            folder_identity("Mixed", &[tag("A", "A"), tag("B", "B"), tag("C", "C")]),
            FolderIdentity::Various { basis: Basis::Tags },
            "files naming artists, none most of them"
        );
        assert_eq!(
            folder_identity("Various Artists", &[]),
            FolderIdentity::Various {
                basis: Basis::Folder
            },
            "a folder named so"
        );
    }

    #[test]
    fn folder_names_lose_their_notes() {
        assert_eq!(
            folder_search_name("  Made Up Band  "),
            "Made Up Band",
            "trimmed"
        );
        assert_eq!(
            folder_search_name("Made Up Band (UK) [FLAC]"),
            "Made Up Band",
            "notes"
        );
        assert_eq!(
            folder_search_name("(hed) p.e."),
            "(hed) p.e.",
            "a name in brackets stays"
        );
        assert_eq!(
            folder_search_name("[Unknown]"),
            "[Unknown]",
            "nothing left keeps all"
        );
        assert_eq!(folder_search_name("A - B - C"), "A", "the first part");
    }

    #[test]
    fn samples_spread_over_the_files() {
        assert_eq!(sample_indices(3, 8), vec![0, 1, 2], "all of a few");
        assert_eq!(sample_indices(16, 4), vec![0, 4, 8, 12], "spread");
        assert!(sample_indices(0, 8).is_empty(), "none of none");
    }

    #[test]
    fn candidates_with_the_name_rank_first() {
        let mut aliased = hit("c", "Made-Up Band Tribute");
        aliased.aliases = vec!["MADE-UP BAND".to_owned()];
        let hits = vec![
            hit("a", "Made Up Band Tribute"),
            hit("b", "Made Up Band"),
            aliased,
            hit("", "No id"),
        ];
        let library = HashSet::from(["b".to_owned()]);
        let ranked = rank_candidates("made up band", &hits, &library);
        let order: Vec<(&str, bool, bool)> = ranked
            .iter()
            .map(|candidate| {
                (
                    candidate.foreign_artist_id.as_str(),
                    candidate.exact,
                    candidate.existing,
                )
            })
            .collect();
        assert_eq!(
            order,
            [("b", true, true), ("c", true, false), ("a", false, false)],
            "exact names first (an alias counts, punctuation and case aside), then MusicBrainz's order"
        );
        let many: Vec<ArtistHit> = (0..9).map(|n| hit(&n.to_string(), "Someone")).collect();
        assert_eq!(
            rank_candidates("x", &many, &HashSet::new()).len(),
            CANDIDATES,
            "a few kept"
        );
    }

    #[test]
    fn proposals_need_a_sure_match() {
        let candidate = |id: &str, exact: bool, existing: bool| FolderCandidate {
            foreign_artist_id: id.to_owned(),
            name: id.to_owned(),
            disambiguation: String::new(),
            artist_type: None,
            existing,
            exact,
        };
        let sure = propose(
            Basis::Tags,
            &[candidate("a", true, false), candidate("b", false, false)],
        );
        assert_eq!(
            (sure.verdict, sure.chosen.as_deref()),
            (Verdict::Proposed, Some("a")),
            "the only artist of the name"
        );
        let namesakes = propose(
            Basis::Folder,
            &[candidate("a", true, false), candidate("b", true, false)],
        );
        assert_eq!(namesakes.verdict, Verdict::Guessed, "two of the name");
        let other = propose(Basis::Tags, &[candidate("a", false, false)]);
        assert_eq!(
            (other.verdict, other.chosen.as_deref()),
            (Verdict::Guessed, Some("a")),
            "another name: chosen, to check"
        );
        let by_id = propose(Basis::TagId, &[candidate("a", false, false)]);
        assert_eq!(by_id.verdict, Verdict::Proposed, "the tags' id is sure");
        let taken = propose(Basis::TagId, &[candidate("a", true, true)]);
        assert_eq!(
            (taken.verdict, taken.chosen),
            (Verdict::Unmatched, None),
            "already in the library"
        );
        assert_eq!(
            propose(Basis::Tags, &[]).verdict,
            Verdict::Unmatched,
            "nothing found"
        );
    }

    #[test]
    fn candidates_read_back_as_stored() {
        let stored = FolderCandidate {
            foreign_artist_id: ID.to_owned(),
            name: "Made Up Band".to_owned(),
            disambiguation: "UK".to_owned(),
            artist_type: Some("Group".to_owned()),
            existing: false,
            exact: true,
        };
        let value = candidates_value(std::slice::from_ref(&stored));
        assert_eq!(
            value[0]["foreignArtistId"], ID,
            "camelCase as the page reads it"
        );
        assert_eq!(candidates_of(&value), vec![stored.clone()], "round trip");
        assert_eq!(stored.label(), "Made Up Band (UK), Group", "label");
        assert!(
            candidates_of(&serde_json::json!({"not": "a list"})).is_empty(),
            "unreadable as none"
        );
    }
}
