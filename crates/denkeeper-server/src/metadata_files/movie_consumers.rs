//! Radarr's movie metadata consumers side by side (D149, D150): the Kodi
//! (XBMC) / Emby consumer ([`super::movie_kodi`]), Emby (Legacy)'s
//! `movie.xml`, Roksbox's and WDTV's files: their names, what they say,
//! the images they want, and which consumer's an existing file is. Pure.

use std::path::Path;

use serde_json::{Map, Value};

use super::movie_kodi::{self, MovieKodiSettings, NfoMovie};
use super::nfo_xml::NfoXml;

/// Radarr's consumer class names, the files' `consumer`.
pub const KODI: &str = "XbmcMetadata";
pub const EMBY: &str = "MediaBrowserMetadata";
pub const ROKSBOX: &str = "RoksboxMetadata";
pub const WDTV: &str = "WdtvMetadata";
/// Radarr's `MetadataType` names, as stored.
pub const MOVIE_METADATA: &str = "MovieMetadata";
pub const MOVIE_IMAGE: &str = "MovieImage";

/// Kodi's `MovieImagesRegex` names, before `.png`, `.jpg` or `.jpeg`.
const KODI_IMAGES: [&str; 10] = [
    "poster",
    "banner",
    "fanart",
    "clearart",
    "discart",
    "keyart",
    "landscape",
    "logo",
    "backdrop",
    "clearlogo",
];

/// A consumer with its settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MovieConsumer {
    Kodi(MovieKodiSettings),
    Emby {
        movie_metadata: bool,
    },
    Roksbox {
        movie_metadata: bool,
        movie_images: bool,
    },
    Wdtv {
        movie_metadata: bool,
        movie_images: bool,
    },
}

impl MovieConsumer {
    /// The consumer a stored row is, over Radarr's defaults; `None` for an
    /// implementation that isn't one of the four.
    #[must_use]
    pub fn from_settings(implementation: &str, settings: &Map<String, Value>) -> Option<Self> {
        let flag = |name: &str| settings.get(name).and_then(Value::as_bool).unwrap_or(true);
        Some(match implementation {
            KODI => Self::Kodi(MovieKodiSettings::from_settings(settings)),
            EMBY => Self::Emby {
                movie_metadata: flag("movieMetadata"),
            },
            ROKSBOX => Self::Roksbox {
                movie_metadata: flag("movieMetadata"),
                movie_images: flag("movieImages"),
            },
            WDTV => Self::Wdtv {
                movie_metadata: flag("movieMetadata"),
                movie_images: flag("movieImages"),
            },
            _ => return None,
        })
    }

    #[must_use]
    pub fn class(self) -> &'static str {
        match self {
            Self::Kodi(_) => KODI,
            Self::Emby { .. } => EMBY,
            Self::Roksbox { .. } => ROKSBOX,
            Self::Wdtv { .. } => WDTV,
        }
    }

    /// Where the metadata of the movie file at `movie_file_relative_path`
    /// goes, from the movie folder. Emby (Legacy)'s `movie.xml` is the
    /// folder's whatever the file is called: Radarr's base
    /// `GetFilenameAfterMove` would rename it after the file, and the next
    /// scan would move it back, so here it stays (D150).
    #[must_use]
    pub fn metadata_name(self, movie_file_relative_path: &str) -> String {
        match self {
            Self::Kodi(settings) => movie_kodi::nfo_name(movie_file_relative_path, &settings),
            Self::Emby { .. } => "movie.xml".to_owned(),
            Self::Roksbox { .. } | Self::Wdtv { .. } => Path::new(movie_file_relative_path)
                .with_extension("xml")
                .to_string_lossy()
                .into_owned(),
        }
    }

    /// The metadata file's text, or `None` when the settings want none.
    /// `watched` is the existing Kodi NFO's mark.
    #[must_use]
    pub fn metadata(self, movie: &NfoMovie, watched: bool) -> Option<String> {
        match self {
            Self::Kodi(settings) => movie_kodi::movie_nfo(movie, watched, &settings),
            Self::Emby { movie_metadata } => movie_metadata.then(|| emby_xml(movie)),
            Self::Roksbox { movie_metadata, .. } => movie_metadata.then(|| roksbox_xml(movie)),
            Self::Wdtv { movie_metadata, .. } => movie_metadata.then(|| wdtv_xml(movie)),
        }
    }

    /// The images wanted in the movie folder: each one's name there and
    /// the kept cover (D147) it is copied from. Roksbox and WDTV take one:
    /// the poster, else the first image.
    #[must_use]
    pub fn images(self, images: &Value, folder_name: &str) -> Vec<(String, String)> {
        let single = |name: String| {
            first_cover(images)
                .map(|cover| vec![(name, format!("{cover}.jpg"))])
                .unwrap_or_default()
        };
        match self {
            Self::Kodi(settings) => movie_kodi::movie_image_names(images, &settings)
                .into_iter()
                .map(|kind| (format!("{kind}.jpg"), format!("{kind}.jpg")))
                .collect(),
            Self::Emby { .. }
            | Self::Roksbox {
                movie_images: false,
                ..
            }
            | Self::Wdtv {
                movie_images: false,
                ..
            } => Vec::new(),
            Self::Roksbox { .. } => single(format!("{folder_name}.jpg")),
            Self::Wdtv { .. } => single("folder.jpg".to_owned()),
        }
    }
}

/// The poster's cover type, else the first image's.
fn first_cover(images: &Value) -> Option<String> {
    let images = images.as_array()?;
    images
        .iter()
        .find(|image| image["coverType"] == "poster")
        .or_else(|| images.first())
        .and_then(|image| image["coverType"].as_str())
        .map(str::to_owned)
}

/// An `XDocument` as `doc.ToString()` writes it: indented, no declaration.
fn document(write: impl FnOnce(&mut NfoXml)) -> String {
    let mut xml = NfoXml::new("");
    write(&mut xml);
    xml.finish().trim_start_matches('\n').to_owned()
}

/// Radarr's Emby (Legacy) `MovieMetadata`: `<Movie>` with the movie's own
/// title and overview.
fn emby_xml(movie: &NfoMovie) -> String {
    document(|xml| {
        xml.open("Movie");
        xml.element("id", movie.imdb_id.as_deref());
        xml.element("Status", Some(movie_kodi::status_name(&movie.status)));
        xml.element(
            "Added",
            Some(&movie.added.format("%m/%d/%Y %H:%M:%S %p").to_string()),
        );
        xml.element("LockData", Some("false"));
        xml.element("Overview", movie.overview.as_deref());
        xml.element("LocalTitle", Some(&movie.movie_title));
        let rating = movie
            .ratings
            .get("tmdb")
            .and_then(|tmdb| tmdb.get("value"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        xml.element("Rating", Some(&rating.to_string()));
        xml.element("ProductionYear", Some(&movie.year.to_string()));
        xml.element("RunningTime", Some(&movie.runtime.to_string()));
        xml.element("IMDB", movie.imdb_id.as_deref());
        if movie.genres.is_empty() {
            xml.element("Genres", None);
        } else {
            xml.open("Genres");
            for genre in &movie.genres {
                xml.element("Genre", Some(genre));
            }
            xml.close("Genres");
        }
        xml.close("Movie");
    })
}

/// Radarr's Roksbox `MovieMetadata`: `<video>`.
fn roksbox_xml(movie: &NfoMovie) -> String {
    document(|xml| {
        xml.open("video");
        xml.element("title", Some(&movie.movie_title));
        xml.element("genre", Some(&movie.genres.join(" / ")));
        xml.element("description", movie.overview.as_deref());
        xml.element("length", Some(&movie.runtime.to_string()));
        xml.close("video");
    })
}

/// Radarr's WDTV `MovieMetadata`: `<details>` with Radarr's movie id.
fn wdtv_xml(movie: &NfoMovie) -> String {
    document(|xml| {
        xml.open("details");
        xml.element("id", Some(&movie.movie_id.to_string()));
        xml.element("title", Some(&movie.movie_title));
        xml.element("genre", Some(&movie.genres.join(" / ")));
        xml.element("overview", movie.overview.as_deref());
        xml.close("details");
    })
}

/// `.png`, `.jpg` or `.jpeg` starts `rest`, as the regexes' unanchored
/// ends allow.
fn image_extension_starts(rest: &str) -> bool {
    ["png", "jpg", "jpeg"]
        .iter()
        .any(|extension| rest.starts_with(extension))
}

/// Kodi's `MovieImagesRegex` or `MovieFileImageRegex`.
fn is_kodi_image(lower_name: &str) -> bool {
    let folder_image = KODI_IMAGES.iter().any(|kind| {
        lower_name
            .strip_prefix(kind)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(image_extension_starts)
    });
    let file_image = KODI_IMAGES.iter().chain(&["thumb"]).any(|kind| {
        let marker = format!("-{kind}.");
        lower_name
            .match_indices(&marker)
            .any(|(at, _)| image_extension_starts(&lower_name[at + marker.len()..]))
    });
    folder_image || file_image
}

/// Radarr's consumers' `FindMetadataFile`, Kodi first: which consumer's
/// file the one at `path` is, as `(consumer, metadata type)`. `kodi_nfo`
/// reads whether an `.nfo` holds Kodi's tags; `xml_root` an `.xml`'s root
/// element, which tells Roksbox's `<video>` from WDTV's `<details>` where
/// Radarr would claim the file for both (D150).
pub fn find_movie_metadata_file(
    path: &Path,
    kodi_nfo: impl Fn() -> bool,
    xml_root: impl FnOnce() -> Option<String>,
) -> Option<(&'static str, &'static str)> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let lower = name.to_lowercase();
    let stem = path.file_stem()?.to_string_lossy().into_owned();
    let parent = path
        .parent()
        .and_then(Path::file_name)
        .map(|parent| parent.to_string_lossy().into_owned())
        .unwrap_or_default();
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let parses = || denkeeper_parser::movie_title_parser::parse_movie_title(&name, false).is_some();

    if is_kodi_image(&lower) {
        return Some((KODI, MOVIE_IMAGE));
    }
    if lower == "movie.nfo" && kodi_nfo() {
        return Some((KODI, MOVIE_METADATA));
    }
    if extension == "nfo" && parses() && kodi_nfo() {
        return Some((KODI, MOVIE_METADATA));
    }
    if lower == "movie.xml" {
        return Some((EMBY, MOVIE_METADATA));
    }
    if lower == "folder.jpg" {
        return Some((WDTV, MOVIE_IMAGE));
    }
    if !parses() {
        return None;
    }
    match extension.as_str() {
        "xml" => match xml_root().as_deref() {
            Some("video") => Some((ROKSBOX, MOVIE_METADATA)),
            Some("details") => Some((WDTV, MOVIE_METADATA)),
            _ => None,
        },
        "jpg" if stem.eq_ignore_ascii_case(&parent) && !parent.eq_ignore_ascii_case("metadata") => {
            Some((ROKSBOX, MOVIE_IMAGE))
        }
        "metathumb" => Some((WDTV, MOVIE_IMAGE)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use chrono::{TimeZone, Utc};
    use serde_json::json;

    use super::*;

    fn movie() -> NfoMovie {
        NfoMovie {
            movie_id: 12,
            movie_title: "Possible Heist".to_owned(),
            overview: Some("One last job.".to_owned()),
            added: Utc.with_ymd_and_hms(2026, 12, 1, 15, 4, 5).unwrap(),
            title: "Possible Heist".to_owned(),
            original_title: None,
            plot: None,
            ratings: json!({"tmdb": {"votes": 3, "value": 6.5}}),
            runtime: 118,
            images: json!([
                {"coverType": "fanart", "remoteUrl": "https://x/f.jpg"},
                {"coverType": "poster", "remoteUrl": "https://x/p.jpg"}
            ]),
            certification: None,
            tmdb_id: 1,
            imdb_id: Some("tt0000001".to_owned()),
            genres: vec!["Crime".to_owned(), "Drama".to_owned()],
            collection_tmdb_id: None,
            collection_title: None,
            tag_labels: Vec::new(),
            status: "released".to_owned(),
            credits: Vec::new(),
            in_cinemas: None,
            year: 2021,
            studio: None,
            youtube_trailer_id: None,
        }
    }

    fn consumer(implementation: &str) -> MovieConsumer {
        MovieConsumer::from_settings(implementation, &Map::new()).unwrap()
    }

    #[test]
    fn the_players_files_are_radarrs() {
        assert_eq!(
            consumer(EMBY).metadata(&movie(), false).unwrap(),
            "<Movie>\n  <id>tt0000001</id>\n  <Status>Released</Status>\n  <Added>12/01/2026 15:04:05 PM</Added>\n  <LockData>false</LockData>\n  <Overview>One last job.</Overview>\n  <LocalTitle>Possible Heist</LocalTitle>\n  <Rating>6.5</Rating>\n  <ProductionYear>2021</ProductionYear>\n  <RunningTime>118</RunningTime>\n  <IMDB>tt0000001</IMDB>\n  <Genres>\n    <Genre>Crime</Genre>\n    <Genre>Drama</Genre>\n  </Genres>\n</Movie>"
        );
        assert_eq!(
            consumer(ROKSBOX).metadata(&movie(), false).unwrap(),
            "<video>\n  <title>Possible Heist</title>\n  <genre>Crime / Drama</genre>\n  <description>One last job.</description>\n  <length>118</length>\n</video>"
        );
        assert_eq!(
            consumer(WDTV).metadata(&movie(), false).unwrap(),
            "<details>\n  <id>12</id>\n  <title>Possible Heist</title>\n  <genre>Crime / Drama</genre>\n  <overview>One last job.</overview>\n</details>"
        );
        let off = MovieConsumer::from_settings(
            WDTV,
            json!({"movieMetadata": false, "movieImages": false})
                .as_object()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(off.metadata(&movie(), false), None);
        assert!(
            off.images(&movie().images, "Possible Heist (2021)")
                .is_empty(),
            "WDTV with images turned off writes no images"
        );
        assert_eq!(
            MovieConsumer::from_settings("PlexMetadata", &Map::new()),
            None
        );
    }

    #[test]
    fn names_and_images() {
        let file = "Possible Heist (2021).mkv";
        assert_eq!(
            consumer(KODI).metadata_name(file),
            "Possible Heist (2021).nfo"
        );
        assert_eq!(consumer(EMBY).metadata_name(file), "movie.xml");
        assert_eq!(
            consumer(ROKSBOX).metadata_name(file),
            "Possible Heist (2021).xml"
        );
        assert_eq!(
            consumer(WDTV).metadata_name(file),
            "Possible Heist (2021).xml"
        );
        let images = movie().images;
        let pairs = |consumer: MovieConsumer| consumer.images(&images, "Possible Heist (2021)");
        assert_eq!(
            pairs(consumer(KODI)),
            [
                ("poster.jpg".to_owned(), "poster.jpg".to_owned()),
                ("fanart.jpg".to_owned(), "fanart.jpg".to_owned())
            ]
        );
        assert!(
            pairs(consumer(EMBY)).is_empty(),
            "Emby writes no movie images"
        );
        assert_eq!(
            pairs(consumer(ROKSBOX)),
            [(
                "Possible Heist (2021).jpg".to_owned(),
                "poster.jpg".to_owned()
            )]
        );
        assert_eq!(
            consumer(WDTV).images(&json!([{"coverType": "fanart"}]), "x"),
            [("folder.jpg".to_owned(), "fanart.jpg".to_owned())],
            "no poster: the first image"
        );
    }

    #[test]
    fn existing_files_are_found() {
        let folder = Path::new("/movies/Possible Heist (2021)");
        let find = |name: &str, kodi: bool, root: Option<&str>| {
            find_movie_metadata_file(&folder.join(name), || kodi, || root.map(str::to_owned))
        };
        assert_eq!(find("poster.jpg", false, None), Some((KODI, MOVIE_IMAGE)));
        assert_eq!(
            find("ClearLogo.png", false, None),
            Some((KODI, MOVIE_IMAGE))
        );
        assert_eq!(
            find("Possible Heist (2021)-thumb.jpg", false, None),
            Some((KODI, MOVIE_IMAGE))
        );
        assert_eq!(find("movie.nfo", true, None), Some((KODI, MOVIE_METADATA)));
        assert_eq!(find("movie.nfo", false, None), None, "not Kodi's");
        assert_eq!(
            find("Possible Heist (2021).nfo", true, None),
            Some((KODI, MOVIE_METADATA))
        );
        assert_eq!(find("Movie.XML", false, None), Some((EMBY, MOVIE_METADATA)));
        assert_eq!(find("folder.jpg", false, None), Some((WDTV, MOVIE_IMAGE)));
        assert_eq!(
            find("Possible Heist (2021).xml", false, Some("video")),
            Some((ROKSBOX, MOVIE_METADATA))
        );
        assert_eq!(
            find("Possible Heist (2021).xml", false, Some("details")),
            Some((WDTV, MOVIE_METADATA))
        );
        assert_eq!(
            find("Possible Heist (2021).xml", false, Some("other")),
            None
        );
        assert_eq!(
            find("Possible Heist (2021).jpg", false, None),
            Some((ROKSBOX, MOVIE_IMAGE))
        );
        assert_eq!(
            find("Possible Heist (2021).metathumb", false, None),
            Some((WDTV, MOVIE_IMAGE))
        );
        assert_eq!(
            find("random.xml", false, Some("video")),
            None,
            "no movie name"
        );
    }
}
