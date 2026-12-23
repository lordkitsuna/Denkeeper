//! Feed and search URLs (upstream's `NewznabRequestGenerator` and
//! `IndexerPageableRequestChain`).

use crate::Capabilities;
use crate::NewznabSettings;
use crate::SearchCriteria;
use crate::SearchKind;
use crate::search_criteria::{MovieSearchCriteria, MusicSearchCriteria};

/// How many pages one paged request may fetch (upstream's `MaxPages`).
const MAX_PAGES: i32 = 30;

/// Requests in tiers: a later tier runs only when every earlier one found
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestChain {
    pub tiers: Vec<Vec<PagedRequest>>,
}

impl RequestChain {
    fn new() -> Self {
        Self {
            tiers: vec![Vec::new()],
        }
    }

    fn add(&mut self, request: PagedRequest) {
        if let Some(tier) = self.tiers.last_mut() {
            tier.push(request);
        }
    }

    /// Starts a new tier, unless the current one is still empty.
    fn add_tier(&mut self) {
        if self.tiers.last().is_some_and(|tier| !tier.is_empty()) {
            self.tiers.push(Vec::new());
        }
    }

    /// Every paged request, tier after tier.
    pub fn all(&self) -> impl Iterator<Item = &PagedRequest> {
        self.tiers.iter().flatten()
    }
}

/// One query, fetched page by page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PagedRequest {
    /// Up to and including the API key; empty when there are no categories
    /// to search (the request then fetches nothing, as upstream).
    base: Option<String>,
    parameters: String,
    page_size: i32,
}

impl PagedRequest {
    /// The page URLs in order: `offset` and `limit` per page, or one URL
    /// when the indexer doesn't page.
    #[must_use]
    pub fn urls(&self) -> Vec<String> {
        let Some(base) = &self.base else {
            return Vec::new();
        };
        if self.page_size == 0 {
            return vec![format!("{base}{}", self.parameters)];
        }
        let mut urls = Vec::new();
        for page in 0..MAX_PAGES {
            urls.push(format!(
                "{base}&offset={}&limit={}{}",
                page * self.page_size,
                self.page_size,
                self.parameters
            ));
        }
        urls
    }

    #[must_use]
    pub fn page_size(&self) -> i32 {
        self.page_size
    }
}

struct Generator<'a> {
    settings: &'a NewznabSettings,
    capabilities: &'a Capabilities,
    page_size: i32,
}

/// The RSS feed: every category, standard and anime.
#[must_use]
pub fn recent_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    let mut chain = RequestChain::new();
    if capabilities.tv_search_parameters.is_some() {
        let mut categories = settings.categories.clone();
        categories.extend_from_slice(&settings.anime_categories);
        chain.add(generator.paged(&categories, "tvsearch", ""));
    } else if capabilities.search_parameters.is_some() {
        chain.add(generator.paged(&settings.anime_categories, "search", ""));
    }
    chain
}

/// The requests for a search, as upstream builds them for each criteria
/// kind.
#[must_use]
pub fn search_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
    criteria: &SearchCriteria,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    match &criteria.kind {
        SearchKind::SingleEpisode { season, episode } => {
            if !generator.supports_episode_search() {
                return RequestChain::new();
            }
            let categories = generator.search_categories(criteria);
            generator.standard(
                criteria,
                &categories,
                &format!("&season={}&ep={episode}", season_number(*season)),
            )
        }
        SearchKind::Season { season } => {
            if !capabilities.supports_tv_search("season") {
                return RequestChain::new();
            }
            generator.standard(
                criteria,
                &settings.categories,
                &format!("&season={}", season_number(*season)),
            )
        }
        SearchKind::DailyEpisode { air_date } => {
            if !generator.supports_episode_search() {
                return RequestChain::new();
            }
            let parameters = format!(
                "&season={}&ep={}",
                air_date.format("%Y"),
                air_date.format("%m/%d")
            );
            generator.standard(criteria, &settings.categories, &parameters)
        }
        SearchKind::DailySeason { year } => {
            if !generator.supports_episode_search() {
                return RequestChain::new();
            }
            generator.standard(criteria, &settings.categories, &format!("&season={year}"))
        }
        SearchKind::AnimeEpisode {
            absolute,
            season,
            episode,
        } => generator.anime_episode(criteria, *absolute, *season, *episode),
        SearchKind::AnimeSeason {
            season,
            packs_first,
        } => generator.anime_season(criteria, *season, *packs_first),
        SearchKind::Special {
            episode_query_titles,
        } => {
            let mut chain = RequestChain::new();
            if capabilities.supports_search("q") {
                let categories = generator.search_categories(criteria);
                for title in episode_query_titles {
                    let query = form_encode(&title.replace('+', " "));
                    chain.add(generator.paged(&categories, "search", &format!("&q={query}")));
                }
            }
            chain
        }
        SearchKind::Text { query } => {
            let mut chain = RequestChain::new();
            if capabilities.supports_search("q") && !query.trim().is_empty() {
                let categories = generator.search_categories(criteria);
                let query = form_encode(&query.trim().replace('+', " "));
                chain.add(generator.paged(&categories, "search", &format!("&q={query}")));
            }
            chain
        }
    }
}

impl Generator<'_> {
    fn supports_episode_search(&self) -> bool {
        self.capabilities.supports_tv_search("season") && self.capabilities.supports_tv_search("ep")
    }

    fn supports_tv_text_search(&self) -> bool {
        self.capabilities.supports_tv_search("q") || self.capabilities.supports_tv_search("title")
    }

    fn supports_tv_id_search(&self) -> bool {
        ["tvdbid", "imdbid", "rid", "tvmazeid", "tmdbid"]
            .iter()
            .any(|id| self.capabilities.supports_tv_search(id))
    }

    fn search_categories(&self, criteria: &SearchCriteria) -> Vec<i32> {
        if criteria.is_anime {
            self.settings.anime_categories.clone()
        } else {
            self.settings.categories.clone()
        }
    }

    /// Ids first; titles in a second tier, tried only when ids found
    /// nothing (upstream's default search mode).
    fn standard(
        &self,
        criteria: &SearchCriteria,
        categories: &[i32],
        parameters: &str,
    ) -> RequestChain {
        let mut chain = RequestChain::new();
        if !self.supports_tv_text_search() && !self.supports_tv_id_search() {
            return chain;
        }
        self.add_id_requests(&mut chain, categories, criteria, parameters);
        chain.add_tier();
        self.add_title_requests(&mut chain, criteria, parameters);
        chain
    }

    fn anime_episode(
        &self,
        criteria: &SearchCriteria,
        absolute: i32,
        season: i32,
        episode: i32,
    ) -> RequestChain {
        let mut chain = RequestChain::new();
        if !self.capabilities.supports_search("q") {
            return chain;
        }
        let categories = &self.settings.anime_categories;
        self.add_id_requests(
            &mut chain,
            categories,
            criteria,
            &format!("&q={absolute:02}"),
        );
        let standard = self.settings.anime_standard_format_search
            && season > 0
            && episode > 0
            && self.supports_episode_search();
        let standard_parameters = format!("&season={}&ep={episode}", season_number(season));
        if standard {
            self.add_id_requests(&mut chain, categories, criteria, &standard_parameters);
        }
        let titles = if self.capabilities.text_search_engine == "raw" {
            criteria.all_scene_titles()
        } else {
            criteria.clean_scene_titles()
        };
        for title in titles {
            let title = newznabify_title(&title);
            chain.add(self.paged(categories, "search", &format!("&q={title}+{absolute:02}")));
            if standard {
                chain.add(self.paged(
                    categories,
                    "tvsearch",
                    &format!("&q={title}{standard_parameters}"),
                ));
            }
        }
        chain
    }

    fn anime_season(
        &self,
        criteria: &SearchCriteria,
        season: i32,
        packs_first: bool,
    ) -> RequestChain {
        let standard_format = packs_first || self.settings.anime_standard_format_search;
        let mut chain = RequestChain::new();
        if !self.capabilities.supports_search("q") || season <= 0 {
            return chain;
        }
        let raw = self.capabilities.text_search_engine == "raw";
        let (titles, season_titles) = if raw {
            (
                criteria.all_scene_titles(),
                criteria.all_season_scene_titles(),
            )
        } else {
            (
                criteria.clean_scene_titles(),
                criteria.clean_season_scene_titles(),
            )
        };
        let categories = &self.settings.anime_categories;
        let parameters = format!("&season={}", season_number(season));
        if standard_format {
            self.add_id_requests(&mut chain, categories, criteria, &parameters);
        }
        for title in titles {
            let is_season_title = season_titles
                .iter()
                .any(|known| known.to_lowercase() == title.to_lowercase());
            if is_season_title {
                // A season alias already names the season.
                chain.add(self.paged(
                    categories,
                    "search",
                    &format!("&q={}", newznabify_title(&title)),
                ));
            } else if standard_format {
                chain.add(self.paged(
                    categories,
                    "tvsearch",
                    &format!("&q={}{parameters}", newznabify_title(&title)),
                ));
            }
        }
        chain
    }

    /// Upstream's `AddTvIdPageableRequests`: all known ids in one request
    /// when the indexer takes several, else the first it supports, in the
    /// order tvdb, imdb, tvrage, tvmaze, tmdb.
    fn add_id_requests(
        &self,
        chain: &mut RequestChain,
        categories: &[i32],
        criteria: &SearchCriteria,
        parameters: &str,
    ) {
        let series = &criteria.series;
        let caps = self.capabilities;
        let tvdb = caps.supports_tv_search("tvdbid") && series.tvdb_id > 0;
        let imdb = caps.supports_tv_search("imdbid")
            && series
                .imdb_id
                .as_deref()
                .is_some_and(|id| !id.trim().is_empty());
        let tvrage = caps.supports_tv_search("rid") && series.tvrage_id > 0;
        let tvmaze = caps.supports_tv_search("tvmazeid") && series.tvmaze_id > 0;
        let tmdb = caps.supports_tv_search("tmdbid") && series.tmdb_id > 0;
        let imdb_id = series.imdb_id.as_deref().unwrap_or_default();
        if caps.supports_aggregate_id_search && (tvdb || tvrage || tvmaze || tmdb) {
            let mut ids = String::new();
            if tvdb {
                ids.push_str(&format!("&tvdbid={}", series.tvdb_id));
            }
            if imdb {
                ids.push_str(&format!("&imdbid={imdb_id}"));
            }
            if tvrage {
                ids.push_str(&format!("&rid={}", series.tvrage_id));
            }
            if tvmaze {
                ids.push_str(&format!("&tvmazeid={}", series.tvmaze_id));
            }
            if tmdb {
                ids.push_str(&format!("&tmdbid={}", series.tmdb_id));
            }
            chain.add(self.paged(categories, "tvsearch", &format!("{ids}{parameters}")));
            return;
        }
        let id = if tvdb {
            format!("&tvdbid={}", series.tvdb_id)
        } else if imdb {
            format!("&imdbid={imdb_id}")
        } else if tvrage {
            format!("&rid={}", series.tvrage_id)
        } else if tvmaze {
            format!("&tvmazeid={}", series.tvmaze_id)
        } else if tmdb {
            format!("&tmdbid={}", series.tmdb_id)
        } else {
            return;
        };
        chain.add(self.paged(categories, "tvsearch", &format!("{id}{parameters}")));
    }

    /// Upstream's `AddTitlePageableRequests`: `title=` when the indexer has
    /// it, else `q=`; always in the standard categories.
    fn add_title_requests(
        &self,
        chain: &mut RequestChain,
        criteria: &SearchCriteria,
        parameters: &str,
    ) {
        let categories = &self.settings.categories;
        if self.capabilities.supports_tv_search("title") {
            for title in &criteria.scene_titles {
                chain.add(self.paged(
                    categories,
                    "tvsearch",
                    &format!("&title={}{parameters}", escape(title)),
                ));
            }
        } else if self.capabilities.supports_tv_search("q") {
            let titles = if self.capabilities.tv_text_search_engine == "raw" {
                criteria.all_scene_titles()
            } else {
                criteria.clean_scene_titles()
            };
            for title in titles {
                chain.add(self.paged(
                    categories,
                    "tvsearch",
                    &format!("&q={}{parameters}", newznabify_title(&title)),
                ));
            }
        }
    }

    /// Upstream's `GetPagedRequests`.
    fn paged(&self, categories: &[i32], search_type: &str, parameters: &str) -> PagedRequest {
        let base = if categories.is_empty() {
            None
        } else {
            let mut unique: Vec<String> = Vec::new();
            for category in categories {
                let category = category.to_string();
                if !unique.contains(&category) {
                    unique.push(category);
                }
            }
            let settings = self.settings;
            let mut base = format!(
                "{}{}?t={search_type}&cat={}&extended=1{}",
                settings.base_url.trim_end_matches('/'),
                settings.api_path.trim_end_matches('/'),
                unique.join(","),
                settings
                    .additional_parameters
                    .as_deref()
                    .unwrap_or_default(),
            );
            if let Some(key) = settings
                .api_key
                .as_deref()
                .filter(|key| !key.trim().is_empty())
            {
                base.push_str(&format!("&apikey={key}"));
            }
            Some(base)
        };
        PagedRequest {
            base,
            parameters: parameters.to_owned(),
            page_size: self.page_size,
        }
    }
}

/// Radarr's RSS feed: movie search when the indexer has it, else plain
/// search, over the movie categories.
#[must_use]
pub fn movie_recent_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    let mut chain = RequestChain::new();
    if capabilities.movie_search_parameters.is_some() {
        chain.add(generator.paged(&settings.categories, "movie", ""));
    } else if capabilities.search_parameters.is_some() {
        chain.add(generator.paged(&settings.categories, "search", ""));
    }
    chain
}

/// Radarr's `GetSearchRequests(MovieSearchCriteria)`: the TMDB and IMDb ids
/// (together when the indexer takes several, else TMDB first), then a tier
/// of title searches with the year (unless the indexer removes it).
#[must_use]
pub fn movie_search_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
    criteria: &MovieSearchCriteria,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    let mut chain = RequestChain::new();
    let categories = &settings.categories;
    let tmdb = (capabilities.supports_movie_search("tmdbid") && criteria.tmdb_id > 0)
        .then(|| format!("&tmdbid={}", criteria.tmdb_id));
    let imdb = criteria
        .imdb_id
        .as_deref()
        .filter(|id| capabilities.supports_movie_search("imdbid") && !id.trim().is_empty())
        .map(|id| format!("&imdbid={}", id.get(2..).unwrap_or_default()));
    if capabilities.supports_aggregate_movie_id_search && (tmdb.is_some() || imdb.is_some()) {
        let ids = format!("{}{}", tmdb.unwrap_or_default(), imdb.unwrap_or_default());
        chain.add(generator.paged(categories, "movie", &ids));
    } else if let Some(ids) = tmdb.or(imdb) {
        chain.add(generator.paged(categories, "movie", &ids));
    }
    if capabilities.supports_search("q") && criteria.year > 0 {
        chain.add_tier();
        let titles = if capabilities.text_search_engine == "raw" {
            criteria.scene_titles.clone()
        } else {
            criteria.clean_scene_titles()
        };
        for title in titles {
            let query = if settings.remove_year {
                title
            } else {
                format!("{title} {}", criteria.year)
            };
            chain.add(generator.paged(
                categories,
                "search",
                &format!("&q={}", newznabify_title(&query)),
            ));
        }
    }
    chain
}

/// Lidarr's RSS feed (D177): audio search when the indexer has it, else
/// plain search, over the music categories.
#[must_use]
pub fn music_recent_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    let mut chain = RequestChain::new();
    if capabilities.audio_search_parameters.is_some() {
        chain.add(generator.paged(&settings.categories, "music", ""));
    } else if capabilities.search_parameters.is_some() {
        chain.add(generator.paged(&settings.categories, "search", ""));
    }
    chain
}

/// Lidarr's `GetSearchRequests` for an album or an artist: an audio
/// search by artist (and album, with the year when the two are named
/// alike) when the indexer takes `q`, `artist` and `album`, then a tier
/// of plain searches. Lidarr's audio search puts its parameters after an
/// empty `q=`, kept as it sends them.
#[must_use]
pub fn music_search_requests(
    settings: &NewznabSettings,
    capabilities: &Capabilities,
    page_size: i32,
    criteria: &MusicSearchCriteria,
) -> RequestChain {
    let generator = Generator {
        settings,
        capabilities,
        page_size,
    };
    let mut chain = RequestChain::new();
    let categories = &settings.categories;
    let query = |raw: bool| {
        let artist = if raw {
            criteria.artist_query().to_owned()
        } else {
            criteria.clean_artist_query()
        };
        let album = if raw {
            criteria.album_query()
        } else {
            criteria.clean_album_query()
        };
        (artist, album)
    };
    let year = criteria.album.as_ref().map_or(0, |album| album.year);
    if capabilities.supports_audio_search("q")
        && capabilities.supports_audio_search("artist")
        && capabilities.supports_audio_search("album")
    {
        let (artist, album) = query(capabilities.audio_text_search_engine == "raw");
        let parameters = match album {
            Some(album) if artist == album && year > 0 => format!(
                "&artist={}&album={}&year={year}",
                newznabify_title(&artist),
                newznabify_title(&album)
            ),
            Some(album) => format!(
                "&artist={}&album={}",
                newznabify_title(&artist),
                newznabify_title(&album)
            ),
            None => format!("&artist={}", newznabify_title(&artist)),
        };
        chain.add_tier();
        chain.add(generator.paged(categories, "music", &format!("&q={parameters}")));
    }
    let text = |artist: String, album: Option<String>| match album {
        Some(album) if artist == album => format!("{artist}+{album}+{year}"),
        Some(album) => format!("{artist}+{album}"),
        None => artist,
    };
    if capabilities.supports_search("q") {
        chain.add_tier();
        let raw = capabilities.text_search_engine == "raw";
        let (artist, album) = query(raw);
        chain.add(generator.paged(
            categories,
            "search",
            &format!("&q={}", newznabify_title(&text(artist, album))),
        ));
        // The artist's other names, when the name found nothing (D191).
        let (_, album) = query(raw);
        let aliases = criteria.alias_queries(raw);
        if !aliases.is_empty() {
            chain.add_tier();
        }
        for alias in aliases {
            chain.add(generator.paged(
                categories,
                "search",
                &format!("&q={}", newznabify_title(&text(alias, album.clone()))),
            ));
        }
    }
    chain
}

/// NNTMux reads `season=0` as no season; `00` works everywhere.
fn season_number(season: i32) -> String {
    if season == 0 {
        "00".to_owned()
    } else {
        season.to_string()
    }
}

/// Upstream's `NewsnabifyTitle`: `+` as a space, then escaped.
fn newznabify_title(title: &str) -> String {
    escape(&title.replace('+', " "))
}

/// .NET's `Uri.EscapeDataString`: everything but unreserved characters.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// .NET's `HttpUtility.UrlEncode`: spaces as `+`, reserved characters
/// escaped in lower-case hex.
fn form_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(byte, b'-' | b'.' | b'_' | b'*' | b'!' | b'(' | b')')
        {
            out.push(char::from(byte));
        } else if byte == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{byte:02x}"));
        }
    }
    out
}
