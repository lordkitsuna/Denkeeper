//! The Kodi (XBMC) / Emby consumer's movie files (Radarr's `XbmcMetadata`;
//! D149): what goes in a movie's `.nfo`, its name, and the images beside
//! it. Pure: [`super::movie_writer`] reads the library and writes them.

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};

use super::nfo_xml::NfoXml;

/// Radarr's `XmlWriter` declaration (`Encoding.UTF8`, standalone).
const DECLARATION: &str = r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>"#;
/// Radarr's language id for `Original`: the movie's own language.
const ORIGINAL_LANGUAGE: i32 = -2;

/// Radarr's `XbmcMetadataSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MovieKodiSettings {
    pub movie_metadata: bool,
    pub use_movie_nfo: bool,
    /// A Radarr language id; `-2` (Original) is the movie's own.
    pub movie_metadata_language: i32,
    pub movie_metadata_url: bool,
    pub add_collection_name: bool,
    pub movie_images: bool,
}

impl MovieKodiSettings {
    /// The stored settings over Radarr's defaults.
    #[must_use]
    pub fn from_settings(settings: &Map<String, Value>) -> Self {
        let flag = |name: &str, default: bool| {
            settings
                .get(name)
                .and_then(Value::as_bool)
                .unwrap_or(default)
        };
        Self {
            movie_metadata: flag("movieMetadata", true),
            use_movie_nfo: flag("useMovieNfo", false),
            movie_metadata_language: settings
                .get("movieMetadataLanguage")
                .and_then(Value::as_i64)
                .and_then(|id| i32::try_from(id).ok())
                .unwrap_or(1),
            movie_metadata_url: flag("movieMetadataURL", false),
            add_collection_name: flag("addCollectionName", true),
            movie_images: flag("movieImages", true),
        }
    }

    /// The language the NFO's title and plot come in: the setting, or
    /// the movie's own for Original.
    #[must_use]
    pub fn language(&self, original_language: i32) -> i32 {
        if self.movie_metadata_language == ORIGINAL_LANGUAGE {
            original_language
        } else {
            self.movie_metadata_language
        }
    }
}

/// A role as the NFO needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfoCredit {
    pub name: String,
    pub character: Option<String>,
    pub job: Option<String>,
    pub order: i32,
    pub headshot_url: Option<String>,
}

/// What a movie's metadata files are written from.
#[derive(Debug, Clone, PartialEq)]
pub struct NfoMovie {
    pub movie_id: i32,
    /// The movie's own title and overview, which Emby (Legacy), Roksbox
    /// and WDTV write.
    pub movie_title: String,
    pub overview: Option<String>,
    pub added: DateTime<Utc>,
    /// The translation's title in the settings' language, or the title.
    pub title: String,
    pub original_title: Option<String>,
    /// The translation's overview, or the movie's.
    pub plot: Option<String>,
    pub ratings: Value,
    pub runtime: i32,
    pub images: Value,
    pub certification: Option<String>,
    pub tmdb_id: i32,
    pub imdb_id: Option<String>,
    pub genres: Vec<String>,
    pub collection_tmdb_id: Option<i32>,
    pub collection_title: Option<String>,
    pub tag_labels: Vec<String>,
    /// As stored (`released`, `inCinemas`).
    pub status: String,
    pub credits: Vec<NfoCredit>,
    pub in_cinemas: Option<DateTime<Utc>>,
    pub year: i32,
    pub studio: Option<String>,
    pub youtube_trailer_id: Option<String>,
}

/// Radarr's `MovieStatusType` names: the stored camel case in Pascal case.
pub(super) fn status_name(status: &str) -> &str {
    match status {
        "tba" => "TBA",
        "announced" => "Announced",
        "inCinemas" => "InCinemas",
        "released" => "Released",
        "deleted" => "Deleted",
        other => other,
    }
}

/// Radarr's `GetMovieMetadataFilename`: `movie.nfo` beside the file, or the
/// file's name with `.nfo`.
#[must_use]
pub fn nfo_name(movie_file_relative_path: &str, settings: &MovieKodiSettings) -> String {
    let path = std::path::Path::new(movie_file_relative_path);
    let name = if settings.use_movie_nfo {
        path.with_file_name("movie.nfo")
    } else {
        path.with_extension("nfo")
    };
    name.to_string_lossy().into_owned()
}

/// A rating's value and votes from the stored ratings (`tmdb`, `imdb`,
/// `rottenTomatoes`), when it has votes (or, for Rotten Tomatoes, a value).
fn rating(ratings: &Value, source: &str) -> Option<(f64, i64)> {
    let rating = ratings.get(source)?;
    let value = rating.get("value").and_then(Value::as_f64).unwrap_or(0.0);
    let votes = rating.get("votes").and_then(Value::as_i64).unwrap_or(0);
    Some((value, votes))
}

fn number(value: f64) -> String {
    value.to_string()
}

/// The image URLs of one cover type.
fn image_urls<'a>(images: &'a Value, cover_type: &str) -> Vec<&'a str> {
    images
        .as_array()
        .into_iter()
        .flatten()
        .filter(|image| image["coverType"] == cover_type)
        .filter_map(|image| image["remoteUrl"].as_str())
        .collect()
}

/// Radarr's `XbmcMetadata.MovieMetadata`: the NFO's text, or `None` when
/// the settings want neither the metadata nor the URLs. `watched` is the
/// existing NFO's `<watched>`.
///
/// Radarr writes `<fileinfo>` and, inside the same check, the actors only
/// for a file with media info. Denkeeper reads no media info yet, so
/// there is no `<fileinfo>`, and the actors are written anyway (D149).
#[must_use]
pub fn movie_nfo(movie: &NfoMovie, watched: bool, settings: &MovieKodiSettings) -> Option<String> {
    let mut text = String::new();
    if settings.movie_metadata {
        text.push_str(&details(movie, watched, settings));
        text.push('\n');
    }
    if settings.movie_metadata_url {
        text.push_str(&format!(
            "https://www.themoviedb.org/movie/{}\n",
            movie.tmdb_id
        ));
        text.push_str(&format!(
            "https://www.imdb.com/title/{}\n",
            movie.imdb_id.as_deref().unwrap_or_default()
        ));
    }
    let text = text.trim_matches(['\r', '\n']);
    (!text.is_empty()).then(|| text.to_owned())
}

fn details(movie: &NfoMovie, watched: bool, settings: &MovieKodiSettings) -> String {
    let mut xml = NfoXml::new(DECLARATION);
    xml.open("movie");
    xml.element("title", Some(&movie.title));
    xml.element("originaltitle", movie.original_title.as_deref());
    xml.element(
        "sorttitle",
        Some(&denkeeper_parser::title_parser::normalize_title(
            &movie.title,
        )),
    );

    let tmdb = rating(&movie.ratings, "tmdb").filter(|(_, votes)| *votes > 0);
    let imdb = rating(&movie.ratings, "imdb").filter(|(_, votes)| *votes > 0);
    let tomatoes = rating(&movie.ratings, "rottenTomatoes").filter(|(value, _)| *value > 0.0);
    if tmdb.is_some() || imdb.is_some() || tomatoes.is_some() {
        xml.open("ratings");
        let mut default_set = false;
        if let Some((value, votes)) = imdb {
            xml.open_with(
                "rating",
                &[("name", "imdb"), ("max", "10"), ("default", "true")],
            );
            xml.element("value", Some(&number(value)));
            xml.element("votes", Some(&votes.to_string()));
            xml.close("rating");
            default_set = true;
        }
        if let Some((value, votes)) = tmdb {
            let mut attributes = vec![("name", "themoviedb"), ("max", "10")];
            if !default_set {
                attributes.push(("default", "true"));
                default_set = true;
            }
            xml.open_with("rating", &attributes);
            xml.element("value", Some(&number(value)));
            xml.element("votes", Some(&votes.to_string()));
            xml.close("rating");
        }
        if let Some((value, _)) = tomatoes {
            let mut attributes = vec![("name", "tomatometerallcritics"), ("max", "100")];
            if !default_set {
                attributes.push(("default", "true"));
            }
            xml.open_with("rating", &attributes);
            xml.element("value", Some(&number(value)));
            xml.close("rating");
        }
        xml.close("ratings");
    }
    if let Some((value, _)) = tmdb {
        xml.element("rating", Some(&number(value)));
    }
    if let Some((value, _)) = tomatoes {
        xml.element("criticrating", Some(&number(value)));
    }
    xml.element("userrating", None);
    xml.element("top250", None);
    xml.element("outline", None);
    xml.element("plot", movie.plot.as_deref());
    xml.element("tagline", None);
    xml.element("runtime", Some(&movie.runtime.to_string()));
    if let Some(thumbnail) = image_urls(&movie.images, "screenshot").first() {
        xml.element("thumb", Some(thumbnail));
    }
    for poster in image_urls(&movie.images, "poster") {
        xml.element_with(
            "thumb",
            &[("aspect", "poster"), ("preview", poster)],
            Some(poster),
        );
    }
    let fanarts = image_urls(&movie.images, "fanart");
    if !fanarts.is_empty() {
        xml.open("fanart");
        for fanart in fanarts {
            xml.element_with("thumb", &[("preview", fanart)], Some(fanart));
        }
        xml.close("fanart");
    }
    if let Some(certification) = movie
        .certification
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        xml.element("mpaa", Some(certification));
    }
    xml.element("playcount", None);
    xml.element("lastplayed", None);
    let tmdb_id = movie.tmdb_id.to_string();
    xml.element("id", Some(&tmdb_id));
    xml.element_with(
        "uniqueid",
        &[("type", "tmdb"), ("default", "true")],
        Some(&tmdb_id),
    );
    if let Some(imdb_id) = movie
        .imdb_id
        .as_deref()
        .filter(|text| !text.trim().is_empty())
    {
        xml.element_with("uniqueid", &[("type", "imdb")], Some(imdb_id));
    }
    for genre in &movie.genres {
        xml.element("genre", Some(genre));
    }
    xml.element("country", None);
    if settings.add_collection_name
        && let Some(collection) = movie
            .collection_title
            .as_deref()
            .filter(|text| !text.trim().is_empty())
    {
        // Radarr's `SetAttributeValue` with no id writes no attribute.
        let id = movie.collection_tmdb_id.map(|id| id.to_string());
        let attributes: Vec<(&str, &str)> = id
            .as_deref()
            .map(|id| ("tmdbcolid", id))
            .into_iter()
            .collect();
        xml.open_with("set", &attributes);
        xml.element("name", Some(collection));
        xml.element("overview", None);
        xml.close("set");
    }
    for tag in &movie.tag_labels {
        xml.element("tag", Some(tag));
    }
    xml.element("status", Some(status_name(&movie.status)));
    for credit in &movie.credits {
        if credit.job.as_deref() == Some("Screenplay") {
            xml.element("credits", Some(&credit.name));
        }
    }
    for credit in &movie.credits {
        if credit.job.as_deref() == Some("Director") {
            xml.element("director", Some(&credit.name));
        }
    }
    if let Some(in_cinemas) = movie.in_cinemas {
        xml.element(
            "premiered",
            Some(&in_cinemas.format("%Y-%m-%d").to_string()),
        );
    }
    xml.element("year", Some(&movie.year.to_string()));
    xml.element("studio", movie.studio.as_deref());
    xml.element(
        "trailer",
        Some(&format!(
            "plugin://plugin.video.youtube/play/?video_id={}",
            movie.youtube_trailer_id.as_deref().unwrap_or_default()
        )),
    );
    xml.element("watched", Some(if watched { "true" } else { "false" }));
    for credit in &movie.credits {
        let Some(character) = credit.character.as_deref() else {
            continue;
        };
        xml.open("actor");
        xml.element("name", Some(&credit.name));
        xml.element("role", Some(character));
        xml.element("order", Some(&credit.order.to_string()));
        if let Some(headshot) = credit.headshot_url.as_deref() {
            xml.element("thumb", Some(headshot));
        }
        xml.close("actor");
    }
    xml.close("movie");
    xml.finish()
}

/// Radarr's `GetExistingWatchedStatus`: the NFO says it was watched.
#[must_use]
pub fn was_watched(existing_nfo: &str) -> bool {
    existing_nfo.contains("<watched>true</watched>")
}

/// Radarr's `XbmcMetadata.MovieImages`: each kept cover as
/// `{coverType}.jpg` in the movie's folder.
#[must_use]
pub fn movie_image_names(images: &Value, settings: &MovieKodiSettings) -> Vec<&'static str> {
    if !settings.movie_images {
        return Vec::new();
    }
    ["poster", "fanart"]
        .into_iter()
        .filter(|kind| !image_urls(images, kind).is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;
    use serde_json::json;

    use super::*;

    fn settings() -> MovieKodiSettings {
        MovieKodiSettings::from_settings(&Map::new())
    }

    fn movie() -> NfoMovie {
        NfoMovie {
            movie_id: 1,
            movie_title: "The Possible Heist".to_owned(),
            overview: None,
            added: Utc.with_ymd_and_hms(2026, 12, 1, 0, 0, 0).unwrap(),
            title: "The Possible Heist".to_owned(),
            original_title: Some("The Possible Heist".to_owned()),
            plot: Some("A crew & one last job.".to_owned()),
            ratings: json!({"tmdb": {"votes": 210, "value": 6.8, "type": "user"}}),
            runtime: 118,
            images: json!([
                {"coverType": "poster", "remoteUrl": "https://image.tmdb.org/t/p/original/p.jpg"},
                {"coverType": "fanart", "remoteUrl": "https://image.tmdb.org/t/p/original/f.jpg"}
            ]),
            certification: Some("PG-13".to_owned()),
            tmdb_id: 910_001,
            imdb_id: Some("tt9100010".to_owned()),
            genres: vec!["Crime".to_owned()],
            collection_tmdb_id: Some(920_001),
            collection_title: Some("Possible Heist Collection".to_owned()),
            tag_labels: vec!["kids".to_owned()],
            status: "released".to_owned(),
            credits: vec![
                NfoCredit {
                    name: "Ada Example".to_owned(),
                    character: Some("The Planner".to_owned()),
                    job: None,
                    order: 0,
                    headshot_url: Some("https://image.tmdb.org/t/p/original/a.jpg".to_owned()),
                },
                NfoCredit {
                    name: "Cy Example".to_owned(),
                    character: None,
                    job: Some("Director".to_owned()),
                    order: 0,
                    headshot_url: None,
                },
                NfoCredit {
                    name: "Di Example".to_owned(),
                    character: None,
                    job: Some("Screenplay".to_owned()),
                    order: 1,
                    headshot_url: None,
                },
            ],
            in_cinemas: Some(Utc.with_ymd_and_hms(2021, 3, 5, 0, 0, 0).unwrap()),
            year: 2021,
            studio: None,
            youtube_trailer_id: Some("abc".to_owned()),
        }
    }

    #[test]
    fn the_nfo_is_radarrs() {
        let nfo = movie_nfo(&movie(), true, &settings()).unwrap();
        assert_eq!(
            nfo,
            r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>
<movie>
  <title>The Possible Heist</title>
  <originaltitle>The Possible Heist</originaltitle>
  <sorttitle>possible heist</sorttitle>
  <ratings>
    <rating name="themoviedb" max="10" default="true">
      <value>6.8</value>
      <votes>210</votes>
    </rating>
  </ratings>
  <rating>6.8</rating>
  <userrating />
  <top250 />
  <outline />
  <plot>A crew &amp; one last job.</plot>
  <tagline />
  <runtime>118</runtime>
  <thumb aspect="poster" preview="https://image.tmdb.org/t/p/original/p.jpg">https://image.tmdb.org/t/p/original/p.jpg</thumb>
  <fanart>
    <thumb preview="https://image.tmdb.org/t/p/original/f.jpg">https://image.tmdb.org/t/p/original/f.jpg</thumb>
  </fanart>
  <mpaa>PG-13</mpaa>
  <playcount />
  <lastplayed />
  <id>910001</id>
  <uniqueid type="tmdb" default="true">910001</uniqueid>
  <uniqueid type="imdb">tt9100010</uniqueid>
  <genre>Crime</genre>
  <country />
  <set tmdbcolid="920001">
    <name>Possible Heist Collection</name>
    <overview />
  </set>
  <tag>kids</tag>
  <status>Released</status>
  <credits>Di Example</credits>
  <director>Cy Example</director>
  <premiered>2021-03-05</premiered>
  <year>2021</year>
  <studio />
  <trailer>plugin://plugin.video.youtube/play/?video_id=abc</trailer>
  <watched>true</watched>
  <actor>
    <name>Ada Example</name>
    <role>The Planner</role>
    <order>0</order>
    <thumb>https://image.tmdb.org/t/p/original/a.jpg</thumb>
  </actor>
</movie>"#
        );
    }

    #[test]
    fn urls_alone_and_nothing_at_all() {
        let mut only_urls = settings();
        only_urls.movie_metadata = false;
        only_urls.movie_metadata_url = true;
        assert_eq!(
            movie_nfo(&movie(), false, &only_urls).as_deref(),
            Some("https://www.themoviedb.org/movie/910001\nhttps://www.imdb.com/title/tt9100010")
        );
        only_urls.movie_metadata_url = false;
        assert_eq!(movie_nfo(&movie(), false, &only_urls), None);
    }

    #[test]
    fn names_and_images() {
        let mut kodi = settings();
        assert_eq!(
            nfo_name("Sub/Movie (2021).mkv", &kodi),
            "Sub/Movie (2021).nfo"
        );
        kodi.use_movie_nfo = true;
        assert_eq!(nfo_name("Sub/Movie (2021).mkv", &kodi), "Sub/movie.nfo");
        assert_eq!(nfo_name("Movie (2021).mkv", &kodi), "movie.nfo");
        assert_eq!(
            movie_image_names(&movie().images, &kodi),
            ["poster", "fanart"]
        );
        kodi.movie_images = false;
        assert!(
            movie_image_names(&movie().images, &kodi).is_empty(),
            "images turned off name no images"
        );
        assert_eq!(kodi.language(7), 1, "English by default");
        kodi.movie_metadata_language = ORIGINAL_LANGUAGE;
        assert_eq!(kodi.language(7), 7);
        assert!(
            was_watched("<movie>\n  <watched>true</watched>\n</movie>"),
            "a watched mark in the file is read"
        );
        assert!(
            !was_watched("<watched>false</watched>"),
            "watched false is not watched"
        );
    }
}
