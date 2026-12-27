//! The Kodi (XBMC) / Emby consumer's files (upstream's `XbmcMetadata`; D71):
//! what goes in `tvshow.nfo` and an episode's `.nfo`, and their names.
//! Pure: [`super::writer`] reads the library and writes the files.

use chrono::NaiveDate;
use serde_json::{Map, Value};

use super::nfo_xml::NfoXml;

/// Upstream's consumer class name, the files' `consumer`.
pub const CONSUMER: &str = "XbmcMetadata";
/// The series' NFO, in its folder.
pub const SERIES_NFO: &str = "tvshow.nfo";

/// Upstream's `XmlWriter` declaration for a whole document.
const DOCUMENT_DECLARATION: &str = r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>"#;
/// The one upstream writes by hand before episode elements.
const FRAGMENT_DECLARATION: &str = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#;

/// Upstream's `XbmcMetadataSettings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KodiSettings {
    pub series_metadata: bool,
    pub series_metadata_episode_guide: bool,
    pub series_metadata_url: bool,
    pub episode_metadata: bool,
    pub episode_image_thumb: bool,
    pub series_images: bool,
    pub season_images: bool,
    pub episode_images: bool,
}

impl KodiSettings {
    /// From a definition's stored settings; a missing or odd value takes
    /// upstream's default.
    #[must_use]
    pub fn from_settings(settings: &Map<String, Value>) -> Self {
        let flag = |name: &str, default: bool| {
            settings
                .get(name)
                .and_then(Value::as_bool)
                .unwrap_or(default)
        };
        Self {
            series_metadata: flag("seriesMetadata", true),
            series_metadata_episode_guide: flag("seriesMetadataEpisodeGuide", false),
            series_metadata_url: flag("seriesMetadataUrl", false),
            episode_metadata: flag("episodeMetadata", true),
            episode_image_thumb: flag("episodeImageThumb", false),
            series_images: flag("seriesImages", true),
            season_images: flag("seasonImages", true),
            episode_images: flag("episodeImages", true),
        }
    }
}

/// A series' external ids, as stored.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ShowIds {
    pub tvdb: Option<String>,
    pub imdb: Option<String>,
    pub tmdb: Option<String>,
    pub tvmaze: Option<String>,
    pub tvrage: Option<String>,
}

impl ShowIds {
    /// The id Kodi's `<id>` and the default `<uniqueid>` carry: TVDB's, as
    /// upstream, or TMDB's when there is none (series added from TMDB).
    fn default_id(&self) -> Option<(&'static str, &str)> {
        self.tvdb
            .as_deref()
            .map(|id| ("tvdb", id))
            .or_else(|| self.tmdb.as_deref().map(|id| ("tmdb", id)))
    }
}

/// What `tvshow.nfo` says about a series.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Show {
    pub title: String,
    pub original_title: Option<String>,
    pub sort_title: String,
    pub year: Option<i32>,
    pub runtime: Option<i32>,
    /// Only when it has votes, as upstream.
    pub rating: Option<f64>,
    pub plot: Option<String>,
    pub certification: Option<String>,
    pub ids: ShowIds,
    pub genres: Vec<String>,
    /// Tag labels.
    pub tags: Vec<String>,
    /// Upstream's `SeriesStatusType` name (`Continuing`, `Ended`).
    pub status: &'static str,
    pub first_aired: Option<NaiveDate>,
    pub last_aired: Option<NaiveDate>,
    pub network: Option<String>,
    /// Seasons with a name of their own: number and name.
    pub named_seasons: Vec<(i32, String)>,
    pub actors: Vec<Actor>,
}

/// One of the cast (D73).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Actor {
    pub name: String,
    pub role: String,
    /// The headshot's URL.
    pub thumb: Option<String>,
}

/// One episode in an episode file's NFO.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EpisodeDetails {
    pub id: i32,
    pub title: Option<String>,
    pub season_number: i32,
    pub episode_number: i32,
    pub aired: Option<NaiveDate>,
    pub plot: Option<String>,
    pub tvdb_id: Option<String>,
    pub tmdb_id: Option<String>,
    pub runtime: Option<i32>,
    /// Only when it has votes, as upstream.
    pub rating: Option<f64>,
    /// The still's URL.
    pub thumb: Option<String>,
}

fn date(value: Option<NaiveDate>) -> Option<String> {
    value.map(|date| date.format("%Y-%m-%d").to_string())
}

/// `tvshow.nfo`: upstream's `SeriesMetadata`, `None` when neither the
/// metadata nor the URL is wanted. Beyond upstream (D71), for players that
/// read nothing else: `originaltitle` when it differs, `sorttitle`,
/// `year` and `runtime`; TMDB's id stands in where TVDB's is missing.
#[must_use]
pub fn series_nfo(show: &Show, settings: &KodiSettings) -> Option<String> {
    let mut result = String::new();
    if settings.series_metadata {
        let mut xml = NfoXml::new(DOCUMENT_DECLARATION);
        xml.open("tvshow");
        xml.element("title", Some(&show.title));
        if let Some(original) = show
            .original_title
            .as_deref()
            .filter(|original| *original != show.title)
        {
            xml.element("originaltitle", Some(original));
        }
        xml.element("sorttitle", Some(&show.sort_title));
        if let Some(rating) = show.rating {
            xml.element("rating", Some(&rating.to_string()));
        }
        if let Some(year) = show.year {
            xml.element("year", Some(&year.to_string()));
        }
        xml.element("plot", show.plot.as_deref());
        if let Some(runtime) = show.runtime {
            xml.element("runtime", Some(&runtime.to_string()));
        }
        xml.element("mpaa", show.certification.as_deref());
        let default = show.ids.default_id();
        xml.element("id", default.map(|(_, id)| id));
        let unique = [
            ("tvdb", &show.ids.tvdb),
            ("imdb", &show.ids.imdb),
            ("tmdb", &show.ids.tmdb),
            ("tvmaze", &show.ids.tvmaze),
        ];
        for (kind, id) in unique {
            let Some(id) = id else { continue };
            if default.is_some_and(|(default, _)| default == kind) {
                xml.element_with("uniqueid", &[("type", kind), ("default", "true")], Some(id));
            } else {
                xml.element_with("uniqueid", &[("type", kind)], Some(id));
            }
        }
        for genre in &show.genres {
            xml.element("genre", Some(genre));
        }
        for tag in &show.tags {
            xml.element("tag", Some(tag));
        }
        xml.element("status", Some(show.status));
        if let Some(premiered) = date(show.first_aired) {
            xml.element("premiered", Some(&premiered));
        }
        if show.status == "Ended"
            && let Some(ended) = date(show.last_aired)
        {
            xml.element("enddate", Some(&ended));
        }
        xml.element("studio", show.network.as_deref());
        for actor in &show.actors {
            xml.open("actor");
            xml.element("name", Some(&actor.name));
            xml.element("role", Some(&actor.role));
            if let Some(thumb) = &actor.thumb {
                xml.element("thumb", Some(thumb));
            }
            xml.close("actor");
        }
        for (number, name) in &show.named_seasons {
            xml.element_with(
                "namedseason",
                &[("number", &number.to_string())],
                Some(name),
            );
        }
        if settings.series_metadata_episode_guide {
            xml.element("episodeguide", Some(&episode_guide(&show.ids)));
        }
        xml.close("tvshow");
        result.push_str(&xml.finish());
    }
    if settings.series_metadata_url
        && let Some(url) = show_url(&show.ids)
    {
        if settings.series_metadata {
            result.push('\n');
        }
        result.push_str(&url);
    }
    (!result.trim().is_empty()).then_some(result)
}

/// Upstream's `KodiEpisodeGuide`: compact JSON in its property order,
/// without missing ids.
fn episode_guide(ids: &ShowIds) -> String {
    let mut members = Vec::new();
    for (key, id) in [
        ("tvdb", &ids.tvdb),
        ("tvmaze", &ids.tvmaze),
        ("tvrage", &ids.tvrage),
        ("tmdb", &ids.tmdb),
        ("imdb", &ids.imdb),
    ] {
        if let Some(id) = id {
            members.push(format!("\"{key}\":{}", Value::from(id.as_str())));
        }
    }
    format!("{{{}}}", members.join(","))
}

/// TheTVDB's page, as upstream; TMDB's when there's no TVDB id.
fn show_url(ids: &ShowIds) -> Option<String> {
    match ids.default_id()? {
        ("tvdb", id) => Some(format!("https://www.thetvdb.com/?tab=series&id={id}")),
        (_, id) => Some(format!("https://www.themoviedb.org/tv/{id}")),
    }
}

/// An episode file's NFO: upstream's `EpisodeMetadata`, one
/// `episodedetails` per episode. No media info, so no `fileinfo`. Beyond
/// upstream: `runtime` (D71) and TMDB's episode id, the default when
/// there's no TVDB id (D74).
#[must_use]
pub fn episode_nfo(
    episodes: &[EpisodeDetails],
    watched: bool,
    settings: &KodiSettings,
) -> Option<String> {
    if !settings.episode_metadata || episodes.is_empty() {
        return None;
    }
    let mut xml = NfoXml::new(FRAGMENT_DECLARATION);
    for episode in episodes {
        xml.open("episodedetails");
        xml.element("title", episode.title.as_deref());
        xml.element("season", Some(&episode.season_number.to_string()));
        xml.element("episode", Some(&episode.episode_number.to_string()));
        xml.element("aired", date(episode.aired).as_deref());
        xml.element("plot", episode.plot.as_deref());
        if let Some(runtime) = episode.runtime {
            xml.element("runtime", Some(&runtime.to_string()));
        }
        if let Some(tvdb) = &episode.tvdb_id {
            xml.element_with(
                "uniqueid",
                &[("type", "tvdb"), ("default", "true")],
                Some(tvdb),
            );
        }
        if let Some(tmdb) = &episode.tmdb_id {
            if episode.tvdb_id.is_some() {
                xml.element_with("uniqueid", &[("type", "tmdb")], Some(tmdb));
            } else {
                xml.element_with(
                    "uniqueid",
                    &[("type", "tmdb"), ("default", "true")],
                    Some(tmdb),
                );
            }
        }
        xml.element_with(
            "uniqueid",
            &[("type", "sonarr")],
            Some(&episode.id.to_string()),
        );
        // Upstream: an empty `thumb` without an image, its URL when asked.
        match &episode.thumb {
            None => xml.element("thumb", None),
            Some(url) if settings.episode_image_thumb => xml.element("thumb", Some(url)),
            Some(_) => {}
        }
        xml.element("watched", Some(if watched { "true" } else { "false" }));
        if let Some(rating) = episode.rating {
            xml.element("rating", Some(&rating.to_string()));
        }
        xml.close("episodedetails");
    }
    Some(xml.finish())
}

/// Whether an episode NFO already there says it was watched (upstream's
/// `GetExistingWatchedStatus`), so writing it again keeps that.
#[must_use]
pub fn is_watched(existing: &str) -> bool {
    existing.contains("<watched>true</watched>")
}

/// The episode file's path with `.nfo` for its extension.
#[must_use]
pub fn episode_nfo_path(episode_relative_path: &str) -> String {
    format!("{}.nfo", without_extension(episode_relative_path))
}

/// `<name>-thumb.jpg` beside the episode file.
#[must_use]
pub fn episode_thumb_path(episode_relative_path: &str) -> String {
    format!("{}-thumb.jpg", without_extension(episode_relative_path))
}

pub(crate) fn without_extension(path: &str) -> &str {
    let name_start = path.rfind('/').map_or(0, |slash| slash + 1);
    match path[name_start..].rfind('.') {
        Some(dot) if dot > 0 => &path[..name_start + dot],
        _ => path,
    }
}

/// A season's poster in the series folder: `season01-poster.jpg`, or
/// `season-specials-poster.jpg` for season 0 (upstream's names).
#[must_use]
pub fn season_poster_path(season_number: i32) -> String {
    if season_number == 0 {
        "season-specials-poster.jpg".to_owned()
    } else {
        format!("season{season_number:02}-poster.jpg")
    }
}

/// A Kodi file found in a series folder (upstream's `FindMetadataFile`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoundMetadata {
    SeriesImage,
    SeasonImage(i32),
    EpisodeImage,
    SeriesMetadata,
    EpisodeMetadata,
}

fn image_after(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|rest| rest.starts_with(".png") || rest.starts_with(".jpg"))
}

/// Upstream's `FindMetadataFile`, by the file's name; an `.nfo` that could
/// be an episode's counts only when `is_kodi_nfo` says it holds Kodi's
/// tags.
pub fn find_metadata_file(
    file_name: &str,
    is_kodi_nfo: impl FnOnce() -> bool,
) -> Option<FoundMetadata> {
    let name = file_name.to_lowercase();
    if ["poster", "banner", "fanart"]
        .iter()
        .any(|kind| image_after(&name, kind))
    {
        return Some(FoundMetadata::SeriesImage);
    }
    if let Some(rest) = name.strip_prefix("season") {
        let (season, rest) = if let Some(rest) = rest.strip_prefix("-specials") {
            (Some(0), rest)
        } else {
            let digits = rest.chars().take_while(char::is_ascii_digit).count();
            (
                (digits >= 2).then(|| rest[..digits].parse().ok()).flatten(),
                &rest[digits..],
            )
        };
        let image = rest.strip_prefix('-').is_some_and(|rest| {
            ["poster", "banner", "fanart"]
                .iter()
                .any(|kind| image_after(rest, kind))
        });
        if image {
            return season.map(FoundMetadata::SeasonImage);
        }
    }
    if name.contains("-thumb.png") || name.contains("-thumb.jpg") {
        return Some(FoundMetadata::EpisodeImage);
    }
    if name == SERIES_NFO {
        return Some(FoundMetadata::SeriesMetadata);
    }
    let episode_like = denkeeper_parser::title_parser::parse_title(file_name)
        .is_some_and(|parsed| !parsed.full_season);
    (episode_like && name.ends_with(".nfo") && is_kodi_nfo())
        .then_some(FoundMetadata::EpisodeMetadata)
}

/// Upstream's `XbmcNfoDetector`: the text holds one of Kodi's root tags.
#[must_use]
pub fn holds_kodi_tags(text: &str) -> bool {
    [
        "movie",
        "tvshow",
        "episodedetails",
        "artist",
        "album",
        "musicvideo",
    ]
    .iter()
    .any(|tag| text.contains(&format!("<{tag}>")))
}

/// A season's name worth a `namedseason`: not TMDB's generic one.
#[must_use]
pub fn own_season_name(season_number: i32, name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name != format!("Season {season_number}") && name != "Specials"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kodi_files_are_recognized_by_name() {
        let never = || false;
        assert_eq!(
            find_metadata_file("Poster.JPG", never),
            Some(FoundMetadata::SeriesImage)
        );
        assert_eq!(
            find_metadata_file("season02-fanart.png", never),
            Some(FoundMetadata::SeasonImage(2))
        );
        assert_eq!(
            find_metadata_file("season-specials-poster.jpg", never),
            Some(FoundMetadata::SeasonImage(0))
        );
        assert_eq!(find_metadata_file("season-all-poster.jpg", never), None);
        assert_eq!(find_metadata_file("season2-poster.jpg", never), None);
        assert_eq!(
            find_metadata_file("Show - S01E02-thumb.jpg", never),
            Some(FoundMetadata::EpisodeImage)
        );
        assert_eq!(
            find_metadata_file("tvshow.nfo", never),
            Some(FoundMetadata::SeriesMetadata)
        );
        assert_eq!(
            find_metadata_file("Show - S01E02.nfo", || true),
            Some(FoundMetadata::EpisodeMetadata)
        );
        assert_eq!(
            find_metadata_file("Show - S01E02.nfo", never),
            None,
            "not Kodi's"
        );
        assert!(
            holds_kodi_tags("<?xml?><episodedetails><title>x</title></episodedetails>"),
            "an .nfo holding Kodi's tags is Kodi's"
        );
        assert!(
            !holds_kodi_tags("Release notes"),
            "plain text is not Kodi's"
        );
    }

    fn settings() -> KodiSettings {
        KodiSettings::from_settings(&Map::new())
    }

    fn show() -> Show {
        Show {
            title: "Possible Agents".to_owned(),
            sort_title: "possible agents".to_owned(),
            year: Some(2021),
            rating: Some(8.3),
            plot: Some("Spies & lies.".to_owned()),
            ids: ShowIds {
                tmdb: Some("900001".to_owned()),
                imdb: Some("tt123".to_owned()),
                ..ShowIds::default()
            },
            genres: vec!["Drama".to_owned()],
            tags: vec!["kids".to_owned()],
            status: "Ended",
            first_aired: NaiveDate::from_ymd_opt(2021, 1, 2),
            last_aired: NaiveDate::from_ymd_opt(2022, 3, 4),
            network: Some("Net".to_owned()),
            named_seasons: vec![(2, "The Return".to_owned())],
            actors: vec![Actor {
                name: "Lead Actor".to_owned(),
                role: "Hero".to_owned(),
                thumb: Some("https://img/lead.jpg".to_owned()),
            }],
            ..Show::default()
        }
    }

    #[test]
    fn series_nfo_follows_upstream_with_tmdb_as_the_default_id() {
        let nfo = series_nfo(&show(), &settings()).unwrap();
        assert_eq!(
            nfo,
            r#"<?xml version="1.0" encoding="utf-8" standalone="yes"?>
<tvshow>
  <title>Possible Agents</title>
  <sorttitle>possible agents</sorttitle>
  <rating>8.3</rating>
  <year>2021</year>
  <plot>Spies &amp; lies.</plot>
  <mpaa />
  <id>900001</id>
  <uniqueid type="imdb">tt123</uniqueid>
  <uniqueid type="tmdb" default="true">900001</uniqueid>
  <genre>Drama</genre>
  <tag>kids</tag>
  <status>Ended</status>
  <premiered>2021-01-02</premiered>
  <enddate>2022-03-04</enddate>
  <studio>Net</studio>
  <actor>
    <name>Lead Actor</name>
    <role>Hero</role>
    <thumb>https://img/lead.jpg</thumb>
  </actor>
  <namedseason number="2">The Return</namedseason>
</tvshow>"#
        );
    }

    #[test]
    fn series_nfo_can_carry_the_guide_and_url_or_nothing() {
        let mut with_tvdb = show();
        with_tvdb.ids.tvdb = Some("81189".to_owned());
        let all = KodiSettings {
            series_metadata_episode_guide: true,
            series_metadata_url: true,
            ..settings()
        };
        let nfo = series_nfo(&with_tvdb, &all).unwrap();
        assert!(
            nfo.contains(r#"<uniqueid type="tvdb" default="true">81189</uniqueid>"#),
            "the TVDB id is the default unique id: {nfo}"
        );
        assert!(
            nfo.contains(
                r#"<episodeguide>{"tvdb":"81189","tmdb":"900001","imdb":"tt123"}</episodeguide>"#
            ),
            "{nfo}"
        );
        assert!(
            nfo.ends_with("</tvshow>\nhttps://www.thetvdb.com/?tab=series&id=81189"),
            "the series URL follows the closing tag: {nfo}"
        );
        let url_only = KodiSettings {
            series_metadata: false,
            series_metadata_url: true,
            ..settings()
        };
        assert_eq!(
            series_nfo(&show(), &url_only).unwrap(),
            "https://www.themoviedb.org/tv/900001"
        );
        let none = KodiSettings {
            series_metadata: false,
            ..settings()
        };
        assert_eq!(series_nfo(&show(), &none), None);
    }

    #[test]
    fn episode_nfo_has_one_entry_per_episode_and_keeps_watched() {
        let episodes = [
            EpisodeDetails {
                id: 7,
                title: Some("Pilot".to_owned()),
                season_number: 1,
                episode_number: 1,
                aired: NaiveDate::from_ymd_opt(2021, 1, 2),
                tvdb_id: Some("55".to_owned()),
                tmdb_id: Some("1101".to_owned()),
                runtime: Some(42),
                rating: Some(8.1),
                thumb: Some("https://img/still.jpg".to_owned()),
                ..EpisodeDetails::default()
            },
            EpisodeDetails {
                id: 8,
                season_number: 1,
                episode_number: 2,
                tmdb_id: Some("1102".to_owned()),
                ..EpisodeDetails::default()
            },
        ];
        let nfo = episode_nfo(&episodes, true, &settings()).unwrap();
        assert_eq!(
            nfo,
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<episodedetails>
  <title>Pilot</title>
  <season>1</season>
  <episode>1</episode>
  <aired>2021-01-02</aired>
  <plot />
  <runtime>42</runtime>
  <uniqueid type="tvdb" default="true">55</uniqueid>
  <uniqueid type="tmdb">1101</uniqueid>
  <uniqueid type="sonarr">7</uniqueid>
  <watched>true</watched>
  <rating>8.1</rating>
</episodedetails>
<episodedetails>
  <title />
  <season>1</season>
  <episode>2</episode>
  <aired />
  <plot />
  <uniqueid type="tmdb" default="true">1102</uniqueid>
  <uniqueid type="sonarr">8</uniqueid>
  <thumb />
  <watched>true</watched>
</episodedetails>"#
        );
        assert!(
            is_watched(&nfo),
            "a watched mark in the file is read back: {nfo}"
        );
        let with_thumbs = KodiSettings {
            episode_image_thumb: true,
            ..settings()
        };
        let nfo = episode_nfo(&episodes[..1], false, &with_thumbs).unwrap();
        assert!(
            nfo.contains("<thumb>https://img/still.jpg</thumb>"),
            "{nfo}"
        );
        let off = KodiSettings {
            episode_metadata: false,
            ..settings()
        };
        assert_eq!(episode_nfo(&episodes, false, &off), None);
    }

    #[test]
    fn names_follow_the_episode_file() {
        assert_eq!(
            episode_nfo_path("Season 1/Show - S01E01.mkv"),
            "Season 1/Show - S01E01.nfo"
        );
        assert_eq!(
            episode_thumb_path("Season 1.5/Show - S01E01.mkv"),
            "Season 1.5/Show - S01E01-thumb.jpg"
        );
        assert_eq!(episode_nfo_path("Season 1.5/noext"), "Season 1.5/noext.nfo");
        assert_eq!(season_poster_path(1), "season01-poster.jpg");
        assert_eq!(season_poster_path(112), "season112-poster.jpg");
        assert_eq!(season_poster_path(0), "season-specials-poster.jpg");
        assert!(
            own_season_name(2, "The Return"),
            "a season titled otherwise has its own name"
        );
        assert!(
            !own_season_name(2, "Season 2"),
            "\"Season 2\" is season 2's default name"
        );
        assert!(
            !own_season_name(0, "Specials"),
            "\"Specials\" is season 0's default name"
        );
    }
}
