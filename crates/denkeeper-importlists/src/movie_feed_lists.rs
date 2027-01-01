//! Radarr's lists read from a URL (D160): Custom Lists
//! (`RadarrListImport`: a JSON array of TMDB movies), StevenLu Custom
//! (`StevenLuImport`: `{title, imdb_id}`), RSS List (`RSSImport`: an RSS
//! feed, IMDb's for one) and Plex Watchlist RSS (`Rss/Plex`).

use denkeeper_parser::movie_title_parser::{parse_imdb_id, parse_movie_title};
use denkeeper_provider::{FieldDefinition, FieldType, SettingsFailure, ValueKind};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::list_http;
use crate::{ImportListError, MovieListItem};

/// Which of the URL lists.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FeedKind {
    Custom,
    StevenLu,
    Rss,
    PlexRss,
}

impl FeedKind {
    /// The setting holding the URL.
    fn setting(self) -> &'static str {
        match self {
            Self::Custom | Self::PlexRss => "url",
            Self::StevenLu | Self::Rss => "link",
        }
    }
}

const STEVENLU: &str = "https://popular-movies-data.stevenlu.com/movies.json";

pub(crate) fn custom_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "url",
            "List URL",
            FieldType::Textbox,
            ValueKind::Text,
            Value::Null,
        )
        .with_help_text("The URL for the movie list"),
    ]
}

pub(crate) fn stevenlu_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "link",
            "URL",
            FieldType::Textbox,
            ValueKind::Text,
            json!(STEVENLU),
        )
        .with_help_text("Don't change this unless you know what you are doing."),
    ]
}

pub(crate) fn rss_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "link",
            "RSS Link",
            FieldType::Textbox,
            ValueKind::Text,
            json!("https://rss.yoursite.com"),
        )
        .with_help_text("Link to the rss feed of movies."),
    ]
}

pub(crate) fn plex_rss_fields() -> Vec<FieldDefinition> {
    vec![FieldDefinition::new(
        "url",
        "Url",
        FieldType::Textbox,
        ValueKind::Text,
        Value::Null,
    )]
}

/// `RadarrSettingsValidator` (Custom Lists): a root URL.
pub(crate) fn validate_custom(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("url").cloned().unwrap_or(Value::Null);
    list_http::root_url_failures("Url", "Url", &url)
}

/// `StevenLuSettingsValidator` and `RSSImportSettingsValidator`: a root
/// URL.
pub(crate) fn validate_link(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let link = settings.get("link").cloned().unwrap_or(Value::Null);
    list_http::root_url_failures("Link", "Link", &link)
}

/// `PlexRssImportSettingsValidator`: a URL.
pub(crate) fn validate_plex(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("url").cloned().unwrap_or(Value::Null);
    if url.as_str().is_none_or(|url| url.trim().is_empty()) {
        return vec![SettingsFailure::new(
            "Url",
            "'Url' must not be empty.".to_owned(),
            url,
            "NotEmptyValidator",
        )];
    }
    Vec::new()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CustomMovie {
    id: i32,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct CustomErrors {
    errors: Vec<Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct StevenLuMovie {
    title: Option<String>,
    imdb_id: Option<String>,
}

/// Upstream's `RadarrListParser`: the movies with a TMDB id; a body of
/// `{"errors": [...]}` is the list's error.
pub(crate) fn parse_custom(body: &str) -> Result<Vec<MovieListItem>, ImportListError> {
    if let Ok(errors) = serde_json::from_str::<CustomErrors>(body)
        && !errors.errors.is_empty()
    {
        return Err(ImportListError::Parse(format!(
            "Radarr list errors: {}",
            Value::Array(errors.errors)
        )));
    }
    let movies: Option<Vec<CustomMovie>> =
        serde_json::from_str(body).map_err(|error| ImportListError::Parse(error.to_string()))?;
    Ok(movies
        .unwrap_or_default()
        .into_iter()
        .filter(|movie| movie.id > 0)
        .map(|movie| MovieListItem {
            tmdb_id: movie.id,
            ..MovieListItem::default()
        })
        .collect())
}

/// Upstream's `StevenLuParser`: each title and IMDb id.
pub(crate) fn parse_stevenlu(body: &str) -> Result<Vec<MovieListItem>, ImportListError> {
    let movies: Option<Vec<StevenLuMovie>> =
        serde_json::from_str(body).map_err(|error| ImportListError::Parse(error.to_string()))?;
    Ok(movies
        .unwrap_or_default()
        .into_iter()
        .map(|movie| MovieListItem {
            title: movie.title.unwrap_or_default(),
            imdb_id: movie.imdb_id.filter(|id| !id.trim().is_empty()),
            ..MovieListItem::default()
        })
        .collect())
}

/// The `item` elements of an RSS document's channel.
fn feed_items<'a>(
    document: &'a roxmltree::Document<'a>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'a>> {
    document
        .root_element()
        .children()
        .find(|node| node.has_tag_name("channel"))
        .into_iter()
        .flat_map(|channel| channel.children().filter(|node| node.has_tag_name("item")))
}

fn child<'a>(node: roxmltree::Node<'a, '_>, name: &str) -> Option<&'a str> {
    node.children()
        .find(|child| child.has_tag_name(name))
        .and_then(|child| child.text())
        .map(str::trim)
}

fn document(xml: &str) -> Result<roxmltree::Document<'_>, ImportListError> {
    // A feed declaring entities is refused, not expanded (D263).
    if xml.contains("<!ENTITY") {
        return Err(ImportListError::Parse(
            "The feed declares XML entities, which aren't read".to_owned(),
        ));
    }
    roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|error| ImportListError::Parse(error.to_string()))
}

/// Upstream's `RSSImportParser`: each item but TV ones, its title read as
/// a release title (the movie title, year and IMDb id), else the IMDb id
/// in its link.
pub(crate) fn parse_rss(xml: &str) -> Result<Vec<MovieListItem>, ImportListError> {
    let document = document(xml)?;
    Ok(feed_items(&document)
        .filter_map(|node| {
            let title = child(node, "title").unwrap_or("Unknown");
            let lower = title.to_lowercase();
            if ["tv series", "mini-series", "tv episode"]
                .iter()
                .any(|tv| lower.contains(tv))
            {
                return None;
            }
            let mut item = MovieListItem {
                title: title.to_owned(),
                ..MovieListItem::default()
            };
            if let Some(parsed) = parse_movie_title(title, false) {
                if let Some(primary) = parsed.movie_titles.first() {
                    item.title.clone_from(primary);
                }
                item.year = parsed.year;
                item.imdb_id = Some(parsed.imdb_id).filter(|id| !id.is_empty());
            }
            if item.imdb_id.is_none() {
                let link = child(node, "link").unwrap_or_default();
                item.imdb_id = Some(parse_imdb_id(link)).filter(|id| !id.is_empty());
            }
            Some(item)
        })
        .collect())
}

/// Upstream's `PlexRssImportParser`: movies only, by the IMDb or TMDB id
/// in their guid.
pub(crate) fn parse_plex_rss(xml: &str) -> Result<Vec<MovieListItem>, ImportListError> {
    let document = document(xml)?;
    Ok(feed_items(&document)
        .filter_map(|node| {
            if child(node, "category") != Some("movie") {
                return None;
            }
            let mut item = MovieListItem {
                title: child(node, "title").unwrap_or("Unknown").to_owned(),
                ..MovieListItem::default()
            };
            if let Some(guid) = child(node, "guid").filter(|guid| !guid.is_empty()) {
                if let Some(rest) = guid.strip_prefix("imdb://") {
                    item.imdb_id = Some(parse_imdb_id(rest)).filter(|id| !id.is_empty());
                }
                if let Ok(id) = guid.replace("tmdb://", "").parse() {
                    item.tmdb_id = id;
                }
            }
            if item.imdb_id.is_none() && item.tmdb_id == 0 {
                tracing::warn!(
                    title = %item.title,
                    "Each item in the RSS feed must have a guid element with a IMDB ID or TMDB ID"
                );
                return None;
            }
            Some(item)
        })
        .collect())
}

/// One of the URL lists, with its URL.
pub(crate) struct FeedList {
    kind: FeedKind,
    url: String,
}

impl FeedList {
    pub(crate) fn new(kind: FeedKind, settings: &Map<String, Value>) -> Self {
        Self {
            kind,
            url: settings
                .get(kind.setting())
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<MovieListItem>, ImportListError> {
        let accept = match self.kind {
            FeedKind::Custom | FeedKind::StevenLu => "application/json",
            FeedKind::Rss | FeedKind::PlexRss => {
                "application/rss+xml, text/rss+xml, application/xml, text/xml"
            }
        };
        let response = list_http::client(true)?
            .get(self.url.trim())
            .header("Accept", accept)
            .send()
            .await?;
        if response.status().as_u16() != 200 {
            return Err(ImportListError::Parse(format!(
                "List API call resulted in an unexpected StatusCode [{}]",
                response.status().as_u16()
            )));
        }
        let html = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .is_some_and(|value| value.contains("text/html"));
        if html && matches!(self.kind, FeedKind::Rss | FeedKind::PlexRss) {
            return Err(ImportListError::Parse(
                "List responded with html content. Site is likely blocked or unavailable."
                    .to_owned(),
            ));
        }
        let body = response.text().await?;
        match self.kind {
            FeedKind::Custom => parse_custom(&body),
            FeedKind::StevenLu => parse_stevenlu(&body),
            FeedKind::Rss => parse_rss(&body),
            FeedKind::PlexRss => parse_plex_rss(&body),
        }
    }

    /// `HttpImportListBase.TestConnection`: the list must give a movie.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.fetch().await {
            Ok(items) if items.is_empty() => vec![
                SettingsFailure::new(
                    "",
                    "No results were returned from your import list, please check your settings and the log for details."
                        .to_owned(),
                    Value::Null,
                    "",
                )
                .warning(),
            ],
            Ok(_) => Vec::new(),
            Err(error) => vec![SettingsFailure::new(
                "",
                format!(
                    "Unable to connect to import list: {error}. Check the log surrounding this error for details."
                ),
                Value::Null,
                "",
            )],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_lists_give_tmdb_ids() {
        let items = parse_custom(r#"[{"id": 603, "title": "The Matrix"}, {"id": 0}]"#).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].tmdb_id, 603);
        assert!(
            parse_custom(r#"{"errors": ["bad list"]}"#).is_err(),
            "a list's error object is a failure"
        );
        assert!(
            parse_custom("null").unwrap().is_empty(),
            "a null list is an empty one"
        );
    }

    #[test]
    fn stevenlu_gives_imdb_ids() {
        let items =
            parse_stevenlu(r#"[{"title": "Heat", "imdb_id": "tt0113277", "poster_url": "x"}]"#)
                .unwrap();
        assert_eq!(items[0].title, "Heat");
        assert_eq!(items[0].imdb_id.as_deref(), Some("tt0113277"));
    }

    #[test]
    fn rss_items_are_read_as_release_titles() {
        let feed = r#"<?xml version="1.0"?><rss><channel>
<item><title>Heat (1995)</title><link>https://www.imdb.com/title/tt0113277/</link></item>
<item><title>Some Show (TV Series 2010)</title><link>https://www.imdb.com/title/tt1234567/</link></item>
</channel></rss>"#;
        let items = parse_rss(feed).unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].title, "Heat");
        assert_eq!(items[0].year, 1995);
        assert_eq!(items[0].imdb_id.as_deref(), Some("tt0113277"));
    }

    #[test]
    fn plex_watchlists_give_movies_by_guid() {
        let feed = r#"<?xml version="1.0"?><rss><channel>
<item><title>Heat</title><category>movie</category><guid>imdb://tt0113277</guid></item>
<item><title>Alien</title><category>movie</category><guid>tmdb://348</guid></item>
<item><title>A Show</title><category>show</category><guid>tvdb://1</guid></item>
<item><title>No Id</title><category>movie</category><guid>plex://x</guid></item>
</channel></rss>"#;
        let items = parse_plex_rss(feed).unwrap();
        let ids: Vec<(&str, Option<&str>, i32)> = items
            .iter()
            .map(|i| (i.title.as_str(), i.imdb_id.as_deref(), i.tmdb_id))
            .collect();
        assert_eq!(ids, [("Heat", Some("tt0113277"), 0), ("Alien", None, 348)]);
    }
}
