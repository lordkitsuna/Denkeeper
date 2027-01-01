//! Plex Watchlist RSS (upstream's `ImportLists/Rss`: `RssImportBase`,
//! `RssImportBaseParser` and `Rss/Plex`): the watchlist's RSS feed, its
//! shows by the TVDB, TMDB or IMDb id in each `guid`.

use denkeeper_provider::{FieldDefinition, FieldType, SettingsFailure, ValueKind};
use serde_json::{Map, Value};

use crate::list_http;
use crate::{ImportListError, ImportListItem};

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![FieldDefinition::new(
        "url",
        "RSS URL",
        FieldType::Textbox,
        ValueKind::Text,
        Value::Null,
    )]
}

/// `PlexRssImportSettingsValidator`: a URL.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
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

pub(crate) struct PlexRssList {
    url: String,
}

/// The IMDb id in a `imdb://` guid (`tt` and 7 or 8 digits).
fn imdb_id(value: &str) -> Option<String> {
    let lower = value.to_ascii_lowercase();
    let start = lower.find("tt")?;
    let digits: String = value[start + 2..]
        .chars()
        .take_while(char::is_ascii_digit)
        .take(8)
        .collect();
    (digits.len() >= 7).then(|| format!("{}{digits}", &value[start..start + 2]))
}

/// Upstream's `PlexRssImportParser.ProcessItem`: shows only, by their guid.
fn item(node: roxmltree::Node<'_, '_>) -> Option<ImportListItem> {
    let child = |name: &str| {
        node.children()
            .find(|child| child.has_tag_name(name))
            .and_then(|child| child.text())
            .map(str::trim)
    };
    if child("category") != Some("show") {
        return None;
    }
    let mut item = ImportListItem {
        title: child("title").unwrap_or("Unknown").to_owned(),
        ..ImportListItem::default()
    };
    if let Some(guid) = child("guid").filter(|guid| !guid.is_empty()) {
        if let Some(rest) = guid.strip_prefix("imdb://") {
            item.imdb_id = imdb_id(rest);
        }
        if let Ok(id) = guid.replace("tvdb://", "").parse() {
            item.tvdb_id = id;
        }
        if let Ok(id) = guid.replace("tmdb://", "").parse() {
            item.tmdb_id = id;
        }
    }
    if item.imdb_id.is_none() && item.tvdb_id == 0 && item.tmdb_id == 0 {
        tracing::warn!(
            title = %item.title,
            "Each item in the RSS feed must have a guid element with a IMDB ID, TVDB ID or TMDB ID"
        );
        return None;
    }
    Some(item)
}

/// The feed's shows.
pub(crate) fn parse(xml: &str) -> Result<Vec<ImportListItem>, ImportListError> {
    // A feed declaring entities is refused, not expanded (D263).
    if xml.contains("<!ENTITY") {
        return Err(ImportListError::Parse(
            "The feed declares XML entities, which aren't read".to_owned(),
        ));
    }
    let document = roxmltree::Document::parse_with_options(
        xml,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            ..roxmltree::ParsingOptions::default()
        },
    )
    .map_err(|error| ImportListError::Parse(error.to_string()))?;
    let Some(channel) = document
        .root_element()
        .children()
        .find(|node| node.has_tag_name("channel"))
    else {
        return Ok(Vec::new());
    };
    Ok(channel
        .children()
        .filter(|node| node.has_tag_name("item"))
        .filter_map(item)
        .collect())
}

impl PlexRssList {
    pub(crate) fn new(settings: &Map<String, Value>) -> Self {
        Self {
            url: settings
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        }
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<ImportListItem>, ImportListError> {
        let response = list_http::client(true)?
            .get(&self.url)
            .header(
                "Accept",
                "application/rss+xml, text/rss+xml, application/xml, text/xml",
            )
            .send()
            .await?;
        if response.status().as_u16() != 200 {
            return Err(ImportListError::Parse(format!(
                "Request resulted in an unexpected StatusCode [{}]",
                response.status().as_u16()
            )));
        }
        parse(&response.text().await?)
    }

    /// `HttpImportListBase.TestConnection`: the feed must give a show.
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
    fn shows_come_by_their_guid() {
        let feed = r#"<?xml version="1.0"?><rss><channel>
<item><title>Show A</title><category>show</category><guid>tvdb://81189</guid></item>
<item><title>Show B</title><category>show</category><guid>imdb://tt0903747</guid></item>
<item><title>Show C</title><category>show</category><guid>tmdb://1396</guid></item>
<item><title>A Movie</title><category>movie</category><guid>tmdb://5</guid></item>
<item><title>No Id</title><category>show</category><guid>plex://x</guid></item>
</channel></rss>"#;
        let items = parse(feed).unwrap();
        let ids: Vec<(&str, i32, Option<&str>, i32)> = items
            .iter()
            .map(|i| (i.title.as_str(), i.tvdb_id, i.imdb_id.as_deref(), i.tmdb_id))
            .collect();
        assert_eq!(
            ids,
            [
                ("Show A", 81189, None, 0),
                ("Show B", 0, Some("tt0903747"), 0),
                ("Show C", 0, None, 1396),
            ]
        );
    }
}
