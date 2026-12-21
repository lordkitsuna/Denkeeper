//! [`Capabilities`]: what an indexer's `t=caps` says it can do (upstream's
//! `NewznabCapabilities` and `NewznabCapabilitiesProvider.ParseCapabilities`).

use crate::IndexerError;
use crate::rss_parser::check_error;
use crate::rss_parser::load_document;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub default_page_size: i32,
    pub max_page_size: i32,
    /// `None` when plain search isn't available.
    pub search_parameters: Option<Vec<String>>,
    /// `None` when TV search isn't available.
    pub tv_search_parameters: Option<Vec<String>>,
    /// The indexer listed its TV search parameters, so several ids can go in
    /// one request.
    pub supports_aggregate_id_search: bool,
    pub text_search_engine: String,
    pub tv_text_search_engine: String,
    /// Radarr's: `None` when movie search isn't available.
    pub movie_search_parameters: Option<Vec<String>>,
    /// Radarr's `SupportsAggregateIdSearch`: the indexer listed its movie
    /// search parameters.
    pub supports_aggregate_movie_id_search: bool,
    pub movie_text_search_engine: String,
    /// Lidarr's: `None` when audio search isn't available.
    pub audio_search_parameters: Option<Vec<String>>,
    pub audio_text_search_engine: String,
    pub categories: Vec<Category>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Category {
    pub id: i32,
    pub name: String,
    pub description: String,
    pub subcategories: Vec<Category>,
}

/// Upstream's defaults, used when caps are missing or unreadable: they
/// describe an old Newznab server.
impl Default for Capabilities {
    fn default() -> Self {
        Self {
            default_page_size: 100,
            max_page_size: 100,
            search_parameters: Some(vec!["q".to_owned()]),
            tv_search_parameters: Some(["q", "rid", "season", "ep"].map(str::to_owned).to_vec()),
            supports_aggregate_id_search: false,
            text_search_engine: "sphinx".to_owned(),
            tv_text_search_engine: "sphinx".to_owned(),
            movie_search_parameters: Some(
                ["q", "imdbid", "imdbtitle", "imdbyear"]
                    .map(str::to_owned)
                    .to_vec(),
            ),
            supports_aggregate_movie_id_search: false,
            movie_text_search_engine: "sphinx".to_owned(),
            audio_search_parameters: Some(["q", "artist", "album"].map(str::to_owned).to_vec()),
            audio_text_search_engine: "sphinx".to_owned(),
            categories: Vec::new(),
        }
    }
}

impl Capabilities {
    pub(crate) fn supports_search(&self, parameter: &str) -> bool {
        self.search_parameters
            .as_ref()
            .is_some_and(|parameters| parameters.iter().any(|known| known == parameter))
    }

    pub(crate) fn supports_movie_search(&self, parameter: &str) -> bool {
        self.movie_search_parameters
            .as_ref()
            .is_some_and(|parameters| parameters.iter().any(|known| known == parameter))
    }

    pub(crate) fn supports_audio_search(&self, parameter: &str) -> bool {
        self.audio_search_parameters
            .as_ref()
            .is_some_and(|parameters| parameters.iter().any(|known| known == parameter))
    }

    pub(crate) fn supports_tv_search(&self, parameter: &str) -> bool {
        self.tv_search_parameters
            .as_ref()
            .is_some_and(|parameters| parameters.iter().any(|known| known == parameter))
    }
}

/// Reads a caps document. An `<error>` element is reported as upstream's
/// `CheckError` does; malformed XML or a missing `<caps>` is an error;
/// unexpected values inside are an error the caller may fall back from
/// (upstream logs it and uses the defaults).
pub fn parse_capabilities(xml: &str) -> Result<Capabilities, IndexerError> {
    let content = crate::rss_parser::clean_xml(xml);
    let document = load_document(&content)?;
    check_error(&document, true)?;
    let root = document.root_element();
    if root.tag_name().name() != "caps" {
        return Err(IndexerError::Xml("Unexpected XML".to_owned()));
    }
    let mut capabilities = Capabilities::default();
    if let Some(limits) = child(root, "limits") {
        capabilities.default_page_size = int_attribute(limits, "default")?;
        capabilities.max_page_size = int_attribute(limits, "max")?;
    }
    if let Some(searching) = child(root, "searching") {
        match child(searching, "search")
            .filter(|search| search.attribute("available") == Some("yes"))
        {
            None => capabilities.search_parameters = None,
            Some(search) => {
                if let Some(parameters) = search.attribute("supportedParams") {
                    capabilities.search_parameters = Some(split(parameters));
                }
                if let Some(engine) = search.attribute("searchEngine") {
                    capabilities.text_search_engine = engine.to_owned();
                }
            }
        }
        match child(searching, "tv-search")
            .filter(|search| search.attribute("available") == Some("yes"))
        {
            None => capabilities.tv_search_parameters = None,
            Some(search) => {
                if let Some(parameters) = search.attribute("supportedParams") {
                    capabilities.tv_search_parameters = Some(split(parameters));
                    capabilities.supports_aggregate_id_search = true;
                }
                if let Some(engine) = search.attribute("searchEngine") {
                    capabilities.tv_text_search_engine = engine.to_owned();
                }
            }
        }
        // Radarr's.
        match child(searching, "movie-search")
            .filter(|search| search.attribute("available") == Some("yes"))
        {
            None => capabilities.movie_search_parameters = None,
            Some(search) => {
                if let Some(parameters) = search.attribute("supportedParams") {
                    capabilities.movie_search_parameters = Some(split(parameters));
                    capabilities.supports_aggregate_movie_id_search = true;
                }
                if let Some(engine) = search.attribute("searchEngine") {
                    capabilities.movie_text_search_engine = engine.to_owned();
                }
            }
        }
        // Lidarr's (its aggregate flag only matters to the shows' ids).
        match child(searching, "audio-search")
            .filter(|search| search.attribute("available") == Some("yes"))
        {
            None => capabilities.audio_search_parameters = None,
            Some(search) => {
                if let Some(parameters) = search.attribute("supportedParams") {
                    capabilities.audio_search_parameters = Some(split(parameters));
                }
                if let Some(engine) = search.attribute("searchEngine") {
                    capabilities.audio_text_search_engine = engine.to_owned();
                }
            }
        }
    }
    if let Some(categories) = child(root, "categories") {
        for element in categories
            .children()
            .filter(|node| node.has_tag_name("category"))
        {
            let mut category = category(element)?;
            for sub in element
                .children()
                .filter(|node| node.has_tag_name("subcat"))
            {
                category.subcategories.push(self::category(sub)?);
            }
            capabilities.categories.push(category);
        }
    }
    Ok(capabilities)
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    name: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.has_tag_name(name))
}

fn split(parameters: &str) -> Vec<String> {
    parameters.split(',').map(str::to_owned).collect()
}

fn int_attribute(node: roxmltree::Node<'_, '_>, name: &str) -> Result<i32, IndexerError> {
    node.attribute(name)
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| {
            IndexerError::Feed(format!(
                "caps: <{}> has no number in {name}",
                node.tag_name().name()
            ))
        })
}

fn category(node: roxmltree::Node<'_, '_>) -> Result<Category, IndexerError> {
    Ok(Category {
        id: int_attribute(node, "id")?,
        name: node.attribute("name").unwrap_or_default().to_owned(),
        description: node.attribute("description").unwrap_or_default().to_owned(),
        subcategories: Vec::new(),
    })
}
