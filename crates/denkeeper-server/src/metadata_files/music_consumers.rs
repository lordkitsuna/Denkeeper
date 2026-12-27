//! Lidarr's metadata consumers side by side (D177): Kodi (XBMC) / Emby's
//! `artist.nfo`, `album.nfo` and images, Roksbox's track `.xml` and
//! artist image, WDTV's track `.xml`: their names, what they say, the
//! images they want, and which consumer's an existing file is. Pure.

use std::path::Path;

use chrono::NaiveDate;
use serde_json::{Map, Value};

use super::nfo_xml::NfoXml;

/// Lidarr's consumer class names, the files' `consumer`.
pub const KODI: &str = "XbmcMetadata";
pub const ROKSBOX: &str = "RoksboxMetadata";
pub const WDTV: &str = "WdtvMetadata";
/// Lidarr's `MetadataType` names, as stored.
pub const ARTIST_METADATA: &str = "ArtistMetadata";
pub const ALBUM_METADATA: &str = "AlbumMetadata";
pub const TRACK_METADATA: &str = "TrackMetadata";
pub const ARTIST_IMAGE: &str = "ArtistImage";
pub const ALBUM_IMAGE: &str = "AlbumImage";

/// A consumer with its settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MusicConsumer {
    Kodi {
        artist_metadata: bool,
        album_metadata: bool,
        artist_images: bool,
        album_images: bool,
    },
    Roksbox {
        track_metadata: bool,
        artist_images: bool,
    },
    Wdtv {
        track_metadata: bool,
    },
}

/// What the files say of an artist. Lidarr's overview comes from its own
/// metadata service; MusicBrainz has none, so `biography`, `outline` and
/// `artistdesc` stay empty, and so does WDTV's `member`.
#[derive(Debug, Clone, PartialEq)]
pub struct NfoArtist {
    pub id: i32,
    pub name: String,
    pub foreign_artist_id: String,
    /// MusicBrainz's average, written when it has votes.
    pub rating: Option<f32>,
    pub rating_votes: i32,
}

/// What Kodi's `album.nfo` says of an album and its monitored release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfoAlbum {
    pub title: String,
    pub foreign_album_id: String,
    pub foreign_release_id: String,
    pub release_date: Option<NaiveDate>,
    pub labels: Vec<String>,
}

/// A track of a track file, for the track `.xml`s.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfoTrack {
    pub title: String,
    /// MusicBrainz's number as written (`1`, `A1`).
    pub track_number: String,
    pub absolute_track_number: i32,
}

/// An `XDocument` as `doc.ToString()` writes it: indented, no declaration.
fn document(write: impl FnOnce(&mut NfoXml)) -> String {
    let mut xml = NfoXml::new("");
    write(&mut xml);
    xml.finish().trim_start_matches('\n').to_owned()
}

/// `path` with its extension made `extension` (`Path.ChangeExtension`).
fn with_extension(path: &str, extension: &str) -> String {
    Path::new(path)
        .with_extension(extension)
        .to_string_lossy()
        .into_owned()
}

impl MusicConsumer {
    /// The consumer a stored row is, over Lidarr's defaults (all on);
    /// `None` for an implementation that isn't one of the three.
    #[must_use]
    pub fn from_settings(implementation: &str, settings: &Map<String, Value>) -> Option<Self> {
        let flag = |name: &str| settings.get(name).and_then(Value::as_bool).unwrap_or(true);
        Some(match implementation {
            KODI => Self::Kodi {
                artist_metadata: flag("artistMetadata"),
                album_metadata: flag("albumMetadata"),
                artist_images: flag("artistImages"),
                album_images: flag("albumImages"),
            },
            ROKSBOX => Self::Roksbox {
                track_metadata: flag("trackMetadata"),
                artist_images: flag("artistImages"),
            },
            WDTV => Self::Wdtv {
                track_metadata: flag("trackMetadata"),
            },
            _ => return None,
        })
    }

    #[must_use]
    pub fn class(self) -> &'static str {
        match self {
            Self::Kodi { .. } => KODI,
            Self::Roksbox { .. } => ROKSBOX,
            Self::Wdtv { .. } => WDTV,
        }
    }

    /// Kodi's `artist.nfo`, from the artist's folder, with its text.
    #[must_use]
    pub fn artist_metadata(self, artist: &NfoArtist) -> Option<(String, String)> {
        let Self::Kodi {
            artist_metadata: true,
            ..
        } = self
        else {
            return None;
        };
        let rating = artist
            .rating
            .filter(|_| artist.rating_votes > 0)
            .map(|rating| rating.to_string());
        let text = document(|xml| {
            xml.open("artist");
            xml.element("name", Some(&artist.name));
            if let Some(rating) = &rating {
                xml.element("rating", Some(rating));
            }
            // A local artist's id is Denkeeper's own (D198).
            if !denkeeper_db::music::is_local_id(&artist.foreign_artist_id) {
                xml.element("musicbrainzartistid", Some(&artist.foreign_artist_id));
            }
            xml.element("biography", None);
            xml.element("outline", None);
            xml.close("artist");
        });
        Some(("artist.nfo".to_owned(), text))
    }

    /// Kodi's `album.nfo` in the album's folder (relative to the artist's),
    /// with its text.
    #[must_use]
    pub fn album_metadata(self, album: &NfoAlbum, album_folder: &str) -> Option<(String, String)> {
        let Self::Kodi {
            album_metadata: true,
            ..
        } = self
        else {
            return None;
        };
        let mut labels: Vec<&str> = Vec::new();
        for label in &album.labels {
            if !labels
                .iter()
                .any(|kept| kept.to_lowercase() == label.to_lowercase())
            {
                labels.push(label);
            }
        }
        let text = document(|xml| {
            xml.open("album");
            xml.element("title", Some(&album.title));
            // A local album's ids are Denkeeper's own (D198).
            if !denkeeper_db::music::is_local_id(&album.foreign_album_id) {
                xml.element("musicbrainzreleasegroupid", Some(&album.foreign_album_id));
                xml.element("musicbrainzalbumid", Some(&album.foreign_release_id));
            }
            xml.element("artistdesc", None);
            if let Some(date) = album.release_date {
                xml.element("releasedate", Some(&date.format("%Y-%m-%d").to_string()));
            }
            xml.text_element("label", &labels.join(" / "));
            xml.close("album");
        });
        Some((
            Path::new(album_folder)
                .join("album.nfo")
                .to_string_lossy()
                .into_owned(),
            text,
        ))
    }

    /// Roksbox's or WDTV's `.xml` beside the track file (relative to the
    /// artist's folder), one document per track, with its text.
    #[must_use]
    pub fn track_metadata(
        self,
        artist: &NfoArtist,
        tracks: &[NfoTrack],
        track_file: &str,
    ) -> Option<(String, String)> {
        let documents: Vec<String> = match self {
            Self::Roksbox {
                track_metadata: true,
                ..
            } => tracks
                .iter()
                .map(|track| {
                    document(|xml| {
                        xml.open("song");
                        xml.element("title", Some(&track.title));
                        xml.element("performingartist", Some(&artist.name));
                        xml.close("song");
                    })
                })
                .collect(),
            Self::Wdtv {
                track_metadata: true,
            } => tracks
                .iter()
                .map(|track| {
                    document(|xml| {
                        xml.open("details");
                        xml.element("id", Some(&artist.id.to_string()));
                        xml.element(
                            "title",
                            Some(&format!(
                                "{} - {} - {}",
                                artist.name, track.track_number, track.title
                            )),
                        );
                        xml.element("artist_name", Some(&artist.name));
                        xml.element("track_name", Some(&track.title));
                        xml.element(
                            "track_number",
                            Some(&format!("{:02}", track.absolute_track_number)),
                        );
                        xml.text_element("member", "");
                        xml.close("details");
                    })
                })
                .collect(),
            _ => return None,
        };
        Some((with_extension(track_file, "xml"), documents.join("\n")))
    }

    /// The artist images wanted in its folder, from the kept ones given
    /// as `(cover type, extension)`: each one's name there and the cover
    /// type it is copied from. Kodi takes each (the poster as `folder`);
    /// Roksbox the poster, else the first, named after the folder.
    #[must_use]
    pub fn artist_images(
        self,
        images: &[(String, String)],
        artist_folder_name: &str,
    ) -> Vec<(String, String)> {
        match self {
            Self::Kodi {
                artist_images: true,
                ..
            } => images
                .iter()
                .map(|(cover_type, extension)| {
                    let name = if cover_type == "poster" {
                        "folder".to_owned()
                    } else {
                        cover_type.to_lowercase()
                    };
                    (format!("{name}{extension}"), cover_type.clone())
                })
                .collect(),
            Self::Roksbox {
                artist_images: true,
                ..
            } => images
                .iter()
                .find(|(cover_type, _)| cover_type == "poster")
                .or_else(|| images.first())
                .map(|(cover_type, extension)| {
                    vec![(
                        format!("{artist_folder_name}{extension}"),
                        cover_type.clone(),
                    )]
                })
                .unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// The album images wanted in its folder (relative to the artist's),
    /// from the kept ones given as `(cover type, extension)`: Kodi's
    /// cover as `folder`, disc as `discart`. Roksbox's setting writes none,
    /// as in Lidarr.
    #[must_use]
    pub fn album_images(
        self,
        images: &[(String, String)],
        album_folder: &str,
    ) -> Vec<(String, String)> {
        let Self::Kodi {
            album_images: true, ..
        } = self
        else {
            return Vec::new();
        };
        images
            .iter()
            .filter_map(|(cover_type, extension)| {
                let name = match cover_type.as_str() {
                    "cover" => "folder",
                    "disc" => "discart",
                    _ => return None,
                };
                Some((
                    Path::new(album_folder)
                        .join(format!("{name}{extension}"))
                        .to_string_lossy()
                        .into_owned(),
                    cover_type.clone(),
                ))
            })
            .collect()
    }
}

/// `name` starts with one of `stems` and `.png`, `.jpg` or `.jpeg`, case
/// ignored (Lidarr's image regexes, anchored at the start only).
fn image_named(lower_name: &str, stems: &[&str]) -> bool {
    stems.iter().any(|stem| {
        lower_name
            .strip_prefix(stem)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|rest| {
                ["png", "jpg", "jpeg"]
                    .iter()
                    .any(|extension| rest.starts_with(extension))
            })
    })
}

/// Lidarr's consumers' `FindMetadataFile`, Kodi first: which consumer's
/// file the one at `path` is, as `(consumer, metadata type)`; the first
/// that claims it, as a path is recorded once. `kodi_nfo` reads whether
/// an `.nfo` holds Kodi's tags.
pub fn find_music_metadata_file(
    path: &Path,
    kodi_nfo: impl Fn() -> bool,
) -> Option<(&'static str, &'static str)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let lower = name.to_lowercase();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let is_xml_track = || {
        lower.ends_with(".xml")
            && denkeeper_parser::music_title_parser::parse_music_title(&name).is_some()
    };

    if image_named(
        &lower,
        &[
            "folder",
            "banner",
            "fanart",
            "logo",
            "landscape",
            "clearart",
            "clearlogo",
        ],
    ) {
        return Some((KODI, ARTIST_IMAGE));
    }
    if image_named(&lower, &["cover", "disc", "discart", "back", "spine"]) {
        return Some((KODI, ALBUM_IMAGE));
    }
    if lower == "artist.nfo" && kodi_nfo() {
        return Some((KODI, ARTIST_METADATA));
    }
    if lower == "album.nfo" && kodi_nfo() {
        return Some((KODI, ALBUM_METADATA));
    }
    // Roksbox: an image named after its folder; Sonarr's season folders
    // (`Season 1`, `Specials`) are still told apart as album images.
    if stem.to_lowercase() == parent.to_lowercase() {
        let parent_lower = parent.to_lowercase();
        let season = parent_lower
            .strip_prefix("season ")
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        let kind = if season || parent_lower.contains("specials") {
            ALBUM_IMAGE
        } else {
            ARTIST_IMAGE
        };
        return Some((ROKSBOX, kind));
    }
    if is_xml_track() {
        return Some((ROKSBOX, TRACK_METADATA));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kodi() -> MusicConsumer {
        MusicConsumer::from_settings(KODI, &Map::new()).unwrap()
    }

    fn artist() -> NfoArtist {
        NfoArtist {
            id: 4,
            name: "Made Up & Band".to_owned(),
            foreign_artist_id: "mbid-1".to_owned(),
            rating: Some(4.5),
            rating_votes: 2,
        }
    }

    #[test]
    fn kodi_writes_the_artist_and_album_nfos() {
        let (name, text) = kodi().artist_metadata(&artist()).unwrap();
        assert_eq!(name, "artist.nfo");
        assert_eq!(
            text,
            "<artist>\n  <name>Made Up &amp; Band</name>\n  <rating>4.5</rating>\n  <musicbrainzartistid>mbid-1</musicbrainzartistid>\n  <biography />\n  <outline />\n</artist>"
        );
        let album = NfoAlbum {
            title: "First".to_owned(),
            foreign_album_id: "rg-1".to_owned(),
            foreign_release_id: "r-1".to_owned(),
            release_date: NaiveDate::from_ymd_opt(2001, 2, 3),
            labels: vec!["Label".to_owned(), "LABEL".to_owned(), "Other".to_owned()],
        };
        let (name, text) = kodi().album_metadata(&album, "First (2001)").unwrap();
        assert_eq!(name, "First (2001)/album.nfo");
        assert_eq!(
            text,
            "<album>\n  <title>First</title>\n  <musicbrainzreleasegroupid>rg-1</musicbrainzreleasegroupid>\n  <musicbrainzalbumid>r-1</musicbrainzalbumid>\n  <artistdesc />\n  <releasedate>2001-02-03</releasedate>\n  <label>Label / Other</label>\n</album>"
        );
        let unlabelled = NfoAlbum {
            labels: Vec::new(),
            release_date: None,
            ..album
        };
        assert!(
            kodi()
                .album_metadata(&unlabelled, "First")
                .unwrap()
                .1
                .ends_with("<artistdesc />\n  <label></label>\n</album>"),
            "an album without labels or a date keeps an empty label"
        );
        let off = MusicConsumer::from_settings(
            KODI,
            serde_json::json!({"albumMetadata": false})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert!(
            off.album_metadata(&unlabelled, "First").is_none(),
            "album metadata turned off writes no album.nfo"
        );
        assert!(
            off.artist_metadata(&artist()).is_some(),
            "album metadata turned off still writes the artist's"
        );
        assert!(
            kodi().track_metadata(&artist(), &[], "a.flac").is_none(),
            "Kodi writes no file per track"
        );
    }

    #[test]
    fn roksbox_and_wdtv_write_a_document_per_track() {
        let tracks = [
            NfoTrack {
                title: "One".to_owned(),
                track_number: "A1".to_owned(),
                absolute_track_number: 1,
            },
            NfoTrack {
                title: "Two".to_owned(),
                track_number: "A2".to_owned(),
                absolute_track_number: 2,
            },
        ];
        let roksbox = MusicConsumer::from_settings(ROKSBOX, &Map::new()).unwrap();
        let (name, text) = roksbox
            .track_metadata(&artist(), &tracks[..1], "First/01 One.flac")
            .unwrap();
        assert_eq!(name, "First/01 One.xml");
        assert_eq!(
            text,
            "<song>\n  <title>One</title>\n  <performingartist>Made Up &amp; Band</performingartist>\n</song>"
        );
        let wdtv = MusicConsumer::from_settings(WDTV, &Map::new()).unwrap();
        let (_, text) = wdtv
            .track_metadata(&artist(), &tracks, "First/01 One.flac")
            .unwrap();
        assert_eq!(
            text,
            "<details>\n  <id>4</id>\n  <title>Made Up &amp; Band - A1 - One</title>\n  <artist_name>Made Up &amp; Band</artist_name>\n  <track_name>One</track_name>\n  <track_number>01</track_number>\n  <member></member>\n</details>\n<details>\n  <id>4</id>\n  <title>Made Up &amp; Band - A2 - Two</title>\n  <artist_name>Made Up &amp; Band</artist_name>\n  <track_name>Two</track_name>\n  <track_number>02</track_number>\n  <member></member>\n</details>"
        );
    }

    #[test]
    fn images_are_named_as_each_consumer_wants() {
        let images = [
            ("fanart".to_owned(), ".jpg".to_owned()),
            ("poster".to_owned(), ".jpg".to_owned()),
            ("clearlogo".to_owned(), ".png".to_owned()),
        ];
        assert_eq!(
            kodi().artist_images(&images, "Made Up Band"),
            [
                ("fanart.jpg".to_owned(), "fanart".to_owned()),
                ("folder.jpg".to_owned(), "poster".to_owned()),
                ("clearlogo.png".to_owned(), "clearlogo".to_owned()),
            ]
        );
        let roksbox = MusicConsumer::from_settings(ROKSBOX, &Map::new()).unwrap();
        assert_eq!(
            roksbox.artist_images(&images, "Made Up Band"),
            [("Made Up Band.jpg".to_owned(), "poster".to_owned())]
        );
        assert!(
            roksbox.album_images(&images, "First").is_empty(),
            "Roksbox writes no album images"
        );
        let covers = [("cover".to_owned(), ".jpg".to_owned())];
        assert_eq!(
            kodi().album_images(&covers, "First (2001)"),
            [("First (2001)/folder.jpg".to_owned(), "cover".to_owned())]
        );
    }

    #[test]
    fn existing_files_are_claimed_by_the_first_consumer() {
        let find = |path: &str, nfo: bool| find_music_metadata_file(Path::new(path), || nfo);
        assert_eq!(
            find("/m/Band/fanart.jpg", false),
            Some((KODI, ARTIST_IMAGE))
        );
        assert_eq!(
            find("/m/Band/First/folder.JPG", false),
            Some((KODI, ARTIST_IMAGE)),
            "Lidarr's artist pattern comes first"
        );
        assert_eq!(
            find("/m/Band/First/cover.png", false),
            Some((KODI, ALBUM_IMAGE))
        );
        assert_eq!(
            find("/m/Band/artist.nfo", true),
            Some((KODI, ARTIST_METADATA))
        );
        assert_eq!(
            find("/m/Band/First/album.nfo", true),
            Some((KODI, ALBUM_METADATA))
        );
        assert_eq!(find("/m/Band/First/album.nfo", false), None);
        assert_eq!(
            find("/m/Band/Band.jpg", false),
            Some((ROKSBOX, ARTIST_IMAGE))
        );
        assert_eq!(find("/m/Band/notes.pdf", false), None);
    }
}
