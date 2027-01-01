//! Newznab and Torznab feeds (upstream's `RssParser`, `TorrentRssParser`,
//! `NewznabRssParser`, `TorznabRssParser` and `XmlCleaner`).

use chrono::Utc;
use denkeeper_parser::language::IsoLanguage;
use denkeeper_parser::language::Language;
use denkeeper_parser::movie_language::MovieIsoLanguage;
use reqwest::Url;
use roxmltree::Document;
use roxmltree::Node;

use crate::DownloadProtocol;
use crate::Flavor;
use crate::IndexerError;
use crate::IndexerFlags;
use crate::ReleaseInfo;
use crate::xml_dates::parse_date;

const NEWZNAB_NS: &str = "http://www.newznab.com/DTD/2010/feeds/attributes/";
const TORZNAB_NS: &str = "http://torznab.com/schemas/2015/feed";
const NZB_TYPE: &str = "application/x-nzb";
const TORRENT_TYPE: &str = "application/x-bittorrent";
const MAGNET_TYPE: &str = "application/x-bittorrent;x-scheme-handler/magnet";

/// Named entities HTML has and XML lacks, which feeds use anyway.
const HTML_ENTITIES: &[(&str, u32)] = &[
    ("amp", 38),
    ("lt", 60),
    ("gt", 62),
    ("quot", 34),
    ("apos", 39),
    ("nbsp", 160),
    ("iexcl", 161),
    ("cent", 162),
    ("pound", 163),
    ("yen", 165),
    ("sect", 167),
    ("uml", 168),
    ("copy", 169),
    ("ordf", 170),
    ("laquo", 171),
    ("shy", 173),
    ("reg", 174),
    ("deg", 176),
    ("plusmn", 177),
    ("acute", 180),
    ("micro", 181),
    ("para", 182),
    ("middot", 183),
    ("ordm", 186),
    ("raquo", 187),
    ("frac14", 188),
    ("frac12", 189),
    ("frac34", 190),
    ("iquest", 191),
    ("Agrave", 192),
    ("Aacute", 193),
    ("Auml", 196),
    ("Ccedil", 199),
    ("Egrave", 200),
    ("Eacute", 201),
    ("Ouml", 214),
    ("times", 215),
    ("Uuml", 220),
    ("szlig", 223),
    ("agrave", 224),
    ("aacute", 225),
    ("acirc", 226),
    ("atilde", 227),
    ("auml", 228),
    ("aring", 229),
    ("aelig", 230),
    ("ccedil", 231),
    ("egrave", 232),
    ("eacute", 233),
    ("ecirc", 234),
    ("euml", 235),
    ("igrave", 236),
    ("iacute", 237),
    ("icirc", 238),
    ("iuml", 239),
    ("ntilde", 241),
    ("ograve", 242),
    ("oacute", 243),
    ("ocirc", 244),
    ("otilde", 245),
    ("ouml", 246),
    ("divide", 247),
    ("oslash", 248),
    ("ugrave", 249),
    ("uacute", 250),
    ("ucirc", 251),
    ("uuml", 252),
    ("yacute", 253),
    ("yuml", 255),
    ("ndash", 8211),
    ("mdash", 8212),
    ("lsquo", 8216),
    ("rsquo", 8217),
    ("sbquo", 8218),
    ("ldquo", 8220),
    ("rdquo", 8221),
    ("bdquo", 8222),
    ("bull", 8226),
    ("hellip", 8230),
    ("euro", 8364),
    ("trade", 8482),
];

fn entity(name: &str) -> Option<u32> {
    HTML_ENTITIES
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, code)| *code)
}

/// Upstream's `XmlCleaner`: named entities become numeric references (an
/// unknown one stays as literal text), and characters XML forbids are
/// dropped. As upstream on UTF-16, that includes everything outside the
/// Basic Multilingual Plane.
pub(crate) fn clean_xml(content: &str) -> String {
    let content = content.trim_start_matches('\u{feff}');
    let mut out = String::with_capacity(content.len());
    let mut rest = content;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let name_len = after.bytes().take_while(u8::is_ascii_alphabetic).count();
        if name_len > 0 && after.as_bytes().get(name_len) == Some(&b';') {
            let name = &after[..name_len];
            match entity(name) {
                Some(code) => out.push_str(&format!("&#{code};")),
                None => {
                    out.push_str("&#38;");
                    out.push_str(name);
                    out.push(';');
                }
            }
            rest = &after[name_len + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out.retain(|c| {
        matches!(c, '\t' | '\n' | '\r')
            || ('\u{20}'..='\u{d7ff}').contains(&c)
            || ('\u{e000}'..='\u{fffd}').contains(&c)
    });
    out
}

/// .NET's `WebUtility.HtmlDecode` for the entities feeds use.
fn html_decode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let decoded = after.find(';').and_then(|end| {
            let name = &after[..end];
            let code =
                if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16).ok()
                } else if let Some(decimal) = name.strip_prefix('#') {
                    decimal.parse().ok()
                } else {
                    entity(name)
                };
            code.and_then(char::from_u32).map(|c| (c, end))
        });
        match decoded {
            Some((c, end)) => {
                out.push(c);
                rest = &after[end + 1..];
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// DTDs are read, as some feeds carry a DOCTYPE, but a feed declaring
/// an entity is refused (D263): a few declared entities, each repeating
/// the one before, expand a small feed into gigabytes.
pub(crate) fn load_document(content: &str) -> Result<Document<'_>, IndexerError> {
    if content.contains("<!ENTITY") {
        return Err(IndexerError::Xml(
            "The feed declares XML entities, which aren't read".to_owned(),
        ));
    }
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..roxmltree::ParsingOptions::default()
    };
    Document::parse_with_options(content, options)
        .map_err(|error| IndexerError::Xml(error.to_string()))
}

/// Upstream's `NewznabRssParser.CheckError` (Torznab's is the same with
/// its own wording, `newznab` false).
pub(crate) fn check_error(document: &Document<'_>, newznab: bool) -> Result<(), IndexerError> {
    check_error_for(document, newznab, true)
}

fn check_error_for(
    document: &Document<'_>,
    newznab: bool,
    has_api_key: bool,
) -> Result<(), IndexerError> {
    let Some(error) = document
        .descendants()
        .find(|node| node.has_tag_name("error"))
    else {
        return Ok(());
    };
    let code: i32 = error
        .attribute("code")
        .and_then(|code| code.trim().parse().ok())
        .unwrap_or(0);
    let message = error
        .attribute("description")
        .unwrap_or_default()
        .to_owned();
    if (100..=199).contains(&code) {
        return Err(IndexerError::ApiKey(if newznab {
            message
        } else {
            "Invalid API key".to_owned()
        }));
    }
    let wants_key = message == "Missing parameter" || (newznab && message.contains("apikey"));
    if !has_api_key && wants_key {
        return Err(IndexerError::ApiKey(
            "Indexer requires an API key".to_owned(),
        ));
    }
    if message == "Request limit reached" {
        return Err(IndexerError::RequestLimit("API limit reached".to_owned()));
    }
    Err(IndexerError::Feed(if newznab {
        message
    } else {
        format!("Torznab error detected: {message}")
    }))
}

struct Enclosure<'a> {
    url: Option<&'a str>,
    kind: Option<&'a str>,
    length: i64,
}

/// Parses a feed fetched from `request_url`. Items that fail are skipped
/// and logged, as upstream; a feed-level problem (an `<error>`, an item
/// without a date) fails the whole feed. Releases without a title or a
/// download URL are kept here; [`ReleaseInfo`] users drop them.
pub fn parse_feed(
    xml: &str,
    flavor: Flavor,
    request_url: &str,
) -> Result<Vec<ReleaseInfo>, IndexerError> {
    let content = clean_xml(xml);
    let document = load_document(&content)?;
    check_error_for(
        &document,
        flavor == Flavor::Newznab,
        request_url.contains("apikey="),
    )?;
    let base = Url::parse(request_url).ok();
    let context = Context { flavor, base };
    let Some(channel) = child(document.root_element(), "channel") else {
        return Ok(Vec::new());
    };
    let items: Vec<Node<'_, '_>> = channel
        .children()
        .filter(|node| node.has_tag_name("item"))
        .collect();
    let mut releases = Vec::with_capacity(items.len());
    for item in &items {
        match context.item(*item) {
            Ok(release) => releases.push(release),
            Err(ItemError::Feed(error)) => return Err(error),
            Err(ItemError::Skipped(reason)) => {
                tracing::warn!(title = %text(*item, "title").unwrap_or_default(), %reason, "skipped feed item");
            }
        }
    }
    if !context.enclosure_types_fit(&items) {
        return Ok(Vec::new());
    }
    Ok(releases)
}

enum ItemError {
    Feed(IndexerError),
    Skipped(String),
}

struct Context {
    flavor: Flavor,
    base: Option<Url>,
}

impl Context {
    fn namespace(&self) -> &'static str {
        match self.flavor {
            Flavor::Newznab => NEWZNAB_NS,
            Flavor::Torznab => TORZNAB_NS,
        }
    }

    fn preferred_types(&self) -> &'static [&'static str] {
        match self.flavor {
            Flavor::Newznab => &[NZB_TYPE],
            Flavor::Torznab => &[TORRENT_TYPE, MAGNET_TYPE],
        }
    }

    /// Upstream's `PostProcess`: a feed whose enclosures are all the other
    /// protocol's is the wrong kind of indexer, and yields nothing.
    fn enclosure_types_fit(&self, items: &[Node<'_, '_>]) -> bool {
        let mut types: Vec<&str> = Vec::new();
        for item in items {
            for enclosure in enclosures(*item) {
                if let Some(kind) = enclosure.kind
                    && !types.contains(&kind)
                {
                    types.push(kind);
                }
            }
        }
        let preferred = self.preferred_types();
        if types.is_empty() || types.iter().any(|kind| preferred.contains(kind)) {
            return true;
        }
        let other: &[&str] = match self.flavor {
            Flavor::Newznab => &[TORRENT_TYPE, MAGNET_TYPE],
            Flavor::Torznab => &[NZB_TYPE],
        };
        if types.iter().any(|kind| other.contains(kind)) {
            tracing::warn!(
                found = types[0],
                "feed has the other protocol's enclosures; is this the right kind of indexer?"
            );
            return false;
        }
        tracing::warn!(found = types[0], "feed has unexpected enclosure types");
        true
    }

    fn item(&self, item: Node<'_, '_>) -> Result<ReleaseInfo, ItemError> {
        let title = html_decode(&text(item, "title").unwrap_or_else(|| "Unknown".to_owned()));
        let guid = text(item, "guid").unwrap_or_else(|| format!("{:032x}", random_guid()));
        let publish_date = self.publish_date(item)?;
        let download_url = self.download_url(item)?;
        let comments = text(item, "comments").unwrap_or_default();
        let info_url = self.url(comments.strip_suffix("#comments").unwrap_or(&comments));
        let comment_url = self.url(&comments);
        let size = match self
            .attribute(item, "size")
            .and_then(|size| size.trim().parse::<i64>().ok())
        {
            Some(size) => size,
            None => self.enclosure(item).map_or(0, |enclosure| enclosure.length),
        };
        let language_names = self.language_names(item);
        let mut release = ReleaseInfo {
            guid,
            title,
            size,
            download_url,
            info_url,
            comment_url,
            publish_date,
            languages: self.languages(&language_names),
            movie_languages: Self::movie_languages(&language_names),
            tvdb_id: self.int_attribute(item, "tvdbid").unwrap_or(0),
            tvrage_id: self.int_attribute(item, "rageid").unwrap_or(0),
            tmdb_id: self.int_attribute(item, "tmdbid").unwrap_or(0),
            imdb_id: self
                .int_attribute(item, "imdb")
                .filter(|id| *id > 0)
                .map(|id| format!("tt{id:07}")),
            indexer_flags: self.flags(item),
            protocol: match self.flavor {
                Flavor::Newznab => DownloadProtocol::Usenet,
                Flavor::Torznab => DownloadProtocol::Torrent,
            },
            info_hash: None,
            magnet_url: None,
            seeders: None,
            peers: None,
        };
        if self.flavor == Flavor::Torznab {
            release.info_hash = self
                .attribute(item, "infohash")
                .filter(|hash| !hash.is_empty());
            release.magnet_url = self
                .attribute(item, "magneturl")
                .filter(|url| !url.is_empty());
            let seeders = self.strict_int(item, "seeders")?;
            release.seeders = seeders;
            release.peers = match self.strict_int(item, "peers")? {
                Some(peers) => Some(peers),
                None => match (seeders, self.strict_int(item, "leechers")?) {
                    (Some(seeders), Some(leechers)) => Some(seeders + leechers),
                    _ => None,
                },
            };
        }
        Ok(release)
    }

    fn publish_date(&self, item: Node<'_, '_>) -> Result<chrono::DateTime<Utc>, ItemError> {
        if self.flavor == Flavor::Newznab
            && let Some(date) = self
                .attribute(item, "usenetdate")
                .filter(|date| !date.trim().is_empty())
        {
            return parse_date(&date)
                .ok_or_else(|| ItemError::Skipped(format!("unreadable date {date}")));
        }
        let Some(date) = text(item, "pubDate").filter(|date| !date.trim().is_empty()) else {
            return Err(ItemError::Feed(IndexerError::Feed(
                "Each item in the RSS feed must have a pubDate element with a valid publish date."
                    .to_owned(),
            )));
        };
        parse_date(&date).ok_or_else(|| ItemError::Skipped(format!("unreadable date {date}")))
    }

    fn download_url(&self, item: Node<'_, '_>) -> Result<Option<String>, ItemError> {
        let url = self
            .enclosure(item)
            .and_then(|enclosure| enclosure.url)
            .and_then(|url| self.url(url));
        if self.flavor == Flavor::Torznab && !url.as_deref().is_some_and(is_absolute) {
            // Upstream falls back to the first enclosure's URL, whatever its
            // type; an item without one fails.
            let first = enclosures(item)
                .into_iter()
                .next()
                .ok_or_else(|| ItemError::Skipped("no enclosure".to_owned()))?;
            return Ok(first.url.and_then(|url| self.url(url)));
        }
        Ok(url)
    }

    /// Upstream's `GetEnclosure` with the preferred types enforced.
    fn enclosure<'a>(&self, item: Node<'a, '_>) -> Option<Enclosure<'a>> {
        let all = enclosures(item);
        for preferred in self.preferred_types() {
            if let Some(found) = all
                .iter()
                .position(|enclosure| enclosure.kind == Some(*preferred))
            {
                return all.into_iter().nth(found);
            }
        }
        None
    }

    /// Upstream's `ParseUrl`: relative URLs resolve against the request's.
    fn url(&self, value: &str) -> Option<String> {
        let value = value.trim();
        if value.is_empty() {
            return None;
        }
        let parsed = match &self.base {
            Some(base) => base.join(value),
            None => Url::parse(value),
        };
        match parsed {
            Ok(url) => Some(url.to_string()),
            Err(error) => {
                tracing::debug!(%value, %error, "ignoring unparsable URL");
                None
            }
        }
    }

    fn attributes<'a>(&self, item: Node<'a, '_>, key: &str) -> Vec<&'a str> {
        let namespace = self.namespace();
        item.children()
            .filter(|node| {
                node.tag_name().name() == "attr" && node.tag_name().namespace() == Some(namespace)
            })
            .filter(|node| {
                node.attribute("name")
                    .is_some_and(|name| name.eq_ignore_ascii_case(key))
            })
            .filter_map(|node| node.attribute("value"))
            .collect()
    }

    fn attribute(&self, item: Node<'_, '_>, key: &str) -> Option<String> {
        self.attributes(item, key)
            .first()
            .map(|value| (*value).to_owned())
    }

    fn int_attribute(&self, item: Node<'_, '_>, key: &str) -> Option<i32> {
        self.attribute(item, key)
            .and_then(|value| value.trim().parse().ok())
    }

    /// Upstream's `int.Parse`: present but not a number fails the item.
    fn strict_int(&self, item: Node<'_, '_>, key: &str) -> Result<Option<i32>, ItemError> {
        match self
            .attribute(item, key)
            .filter(|value| !value.trim().is_empty())
        {
            None => Ok(None),
            Some(value) => value
                .trim()
                .parse()
                .map(Some)
                .map_err(|_| ItemError::Skipped(format!("{key} is not a number: {value}"))),
        }
    }

    /// The language names an item gives (Newznab splits comma lists;
    /// Torznab takes each value whole).
    fn language_names(&self, item: Node<'_, '_>) -> Vec<String> {
        let mut values: Vec<String> = self
            .attributes(item, "language")
            .into_iter()
            .map(str::to_owned)
            .collect();
        if values.is_empty() {
            values = item
                .children()
                .filter(|node| node.has_tag_name("language"))
                .map(|node| node.text().unwrap_or_default().to_owned())
                .collect();
        }
        let mut names = Vec::new();
        for value in values {
            match self.flavor {
                Flavor::Newznab => names.extend(
                    value
                        .split(',')
                        .map(str::trim)
                        .filter(|name| !name.is_empty())
                        .map(str::to_owned),
                ),
                Flavor::Torznab => names.push(value),
            }
        }
        names
    }

    fn languages(&self, names: &[String]) -> Vec<Language> {
        names
            .iter()
            .filter_map(|name| IsoLanguage::find_by_name(name))
            .map(|iso| iso.language)
            .collect()
    }

    /// Radarr's reading of the same names: its own ISO table.
    fn movie_languages(names: &[String]) -> Vec<i32> {
        names
            .iter()
            .filter_map(|name| MovieIsoLanguage::find_by_name(name))
            .map(|iso| iso.language.id)
            .collect()
    }

    fn flags(&self, item: Node<'_, '_>) -> IndexerFlags {
        let mut flags = IndexerFlags::default();
        match self.flavor {
            Flavor::Newznab => {
                let is_one = |key: &str| self.attribute(item, key).as_deref() == Some("1");
                if is_one("prematch") || is_one("haspretime") {
                    flags.insert(IndexerFlags::SCENE);
                }
                if is_one("nuked") {
                    flags.insert(IndexerFlags::NUKED);
                }
                if self
                    .attribute(item, "subs")
                    .is_some_and(|subs| !subs.trim().is_empty())
                {
                    flags.insert(IndexerFlags::SUBTITLES);
                }
            }
            Flavor::Torznab => {
                let factor = |key: &str| {
                    self.attribute(item, key)
                        .and_then(|value| value.trim().parse::<f32>().ok())
                        .unwrap_or(1.0)
                };
                let download = factor("downloadvolumefactor");
                if download == 0.5 {
                    flags.insert(IndexerFlags::HALFLEECH);
                }
                if download == 0.75 {
                    flags.insert(IndexerFlags::FREELEECH_25);
                }
                if download == 0.25 {
                    flags.insert(IndexerFlags::FREELEECH_75);
                }
                if download == 0.0 {
                    flags.insert(IndexerFlags::FREELEECH);
                }
                if factor("uploadvolumefactor") == 2.0 {
                    flags.insert(IndexerFlags::DOUBLE_UPLOAD);
                }
                let tags = self.attributes(item, "tag");
                if tags.iter().any(|tag| tag.eq_ignore_ascii_case("internal")) {
                    flags.insert(IndexerFlags::INTERNAL);
                }
                if tags.iter().any(|tag| tag.eq_ignore_ascii_case("scene")) {
                    flags.insert(IndexerFlags::SCENE);
                }
            }
        }
        flags
    }
}

fn enclosures<'a>(item: Node<'a, '_>) -> Vec<Enclosure<'a>> {
    item.children()
        .filter(|node| node.has_tag_name("enclosure"))
        .map(|node| Enclosure {
            url: node.attribute("url"),
            kind: node.attribute("type"),
            length: node
                .attribute("length")
                .and_then(|length| length.trim().parse().ok())
                .unwrap_or(0),
        })
        .collect()
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

/// An element's text (`""` for an empty element), `None` when missing.
fn text(node: Node<'_, '_>, name: &str) -> Option<String> {
    child(node, name).map(|element| element.text().unwrap_or_default().to_owned())
}

fn is_absolute(url: &str) -> bool {
    Url::parse(url).is_ok()
}

/// Upstream's `Guid.NewGuid()` for items without a guid: only needs to be
/// unique among the results kept for grabbing.
fn random_guid() -> u128 {
    use std::sync::atomic::AtomicU64;
    use std::sync::atomic::Ordering;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let count = u128::from(COUNTER.fetch_add(1, Ordering::Relaxed));
    let now = Utc::now()
        .timestamp_nanos_opt()
        .unwrap_or_default()
        .unsigned_abs();
    (u128::from(now) << 64) | count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_declaring_entities_is_refused() {
        let feed = r#"<?xml version="1.0"?><!DOCTYPE rss [<!ENTITY a0 "aaaa"><!ENTITY a1 "&a0;&a0;">]><rss><channel><title>&a1;</title></channel></rss>"#;
        assert!(
            load_document(feed).is_err(),
            "declared entities aren't expanded"
        );
        let plain = r#"<?xml version="1.0"?><!DOCTYPE rss><rss><channel/></rss>"#;
        assert!(load_document(plain).is_ok(), "a DOCTYPE alone is read");
    }

    #[test]
    fn entities_become_numeric_and_unknown_ones_literal() {
        assert_eq!(
            clean_xml("a&nbsp;b&amp;c&bogus;d"),
            "a&#160;b&#38;c&#38;bogus;d",
            "entities"
        );
        assert_eq!(
            clean_xml("x\u{1}y\u{1F600}z"),
            "xyz",
            "control and astral characters dropped"
        );
        assert_eq!(clean_xml("\u{feff}<a/>"), "<a/>", "byte order mark");
    }

    #[test]
    fn titles_are_html_decoded() {
        assert_eq!(
            html_decode("Tom &amp; Jerry&#33; &#x41;&eacute; &x;"),
            "Tom & Jerry! Aé &x;",
            "decoded"
        );
    }
}
