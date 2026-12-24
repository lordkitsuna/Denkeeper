//! [`Indexer`]: a Newznab or Torznab indexer (upstream's `Newznab`,
//! `Torznab`, `HttpIndexerBase` and `NewznabCapabilitiesProvider`).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::time::Duration;
use std::time::Instant;

use chrono::Utc;
use denkeeper_parser::language::Language;
use denkeeper_parser::title_parser::has_multiple_languages;
use denkeeper_profiles::Library;
use denkeeper_provider::SettingsFailure;
use reqwest::StatusCode;
use serde_json::Map;
use serde_json::Value;
use serde_json::json;
use tokio::sync::Mutex;

use crate::Capabilities;
use crate::Category;
use crate::Flavor;
use crate::IndexerError;
use crate::MovieSearchCriteria;
use crate::MusicSearchCriteria;
use crate::NewznabSettings;
use crate::RecentReleases;
use crate::ReleaseInfo;
use crate::RequestChain;
use crate::RssMark;
use crate::SearchCriteria;
use crate::cleanse_message;
use crate::movie_recent_requests;
use crate::movie_search_requests;
use crate::music_recent_requests;
use crate::music_search_requests;
use crate::parse_capabilities;
use crate::parse_feed;
use crate::recent_requests;
use crate::search_requests;

/// How long capabilities are trusted (upstream: seven days).
const CAPABILITIES_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Requests to one indexer are at least this far apart (upstream's
/// `RateLimit`).
const RATE_LIMIT: Duration = Duration::from_secs(2);
/// A paged query stops after this many results (upstream's
/// `MaxNumResultsPerQuery`).
const MAX_RESULTS_PER_QUERY: usize = 1000;
const ACCEPT_RSS: &str = "application/rss+xml, text/rss+xml, application/xml, text/xml";

/// Capabilities by settings, shared by every indexer object, as upstream's
/// cache.
fn capabilities_cache() -> &'static Mutex<HashMap<String, (Instant, Capabilities)>> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, Capabilities)>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// When each indexer (by base URL) may be asked next.
fn next_slots() -> &'static Mutex<HashMap<String, Instant>> {
    static SLOTS: OnceLock<Mutex<HashMap<String, Instant>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One search run's memory of an indexer: the pages it fetched, by URL, so
/// an identical query is sent once (D10), the count of requests sent, and
/// the first failure, after which the run doesn't ask the indexer again
/// (D192: each of a series' versions would otherwise wait out the same
/// timeout). A memo is one indexer's.
#[derive(Debug, Default)]
pub struct SearchMemo {
    pages: std::sync::Mutex<HashMap<String, Vec<ReleaseInfo>>>,
    requests: std::sync::atomic::AtomicUsize,
    failure: std::sync::Mutex<Option<IndexerError>>,
}

impl SearchMemo {
    /// Requests sent to indexers (pages served from memory don't count).
    #[must_use]
    pub fn requests(&self) -> usize {
        self.requests.load(std::sync::atomic::Ordering::Relaxed)
    }

    fn get(&self, url: &str) -> Option<Vec<ReleaseInfo>> {
        self.pages.lock().ok()?.get(url).cloned()
    }

    fn put(&self, url: &str, page: &[ReleaseInfo]) {
        self.requests
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Ok(mut pages) = self.pages.lock() {
            pages.insert(url.to_owned(), page.to_vec());
        }
    }

    /// The failure an earlier search of the run met, if any.
    fn failure(&self) -> Option<IndexerError> {
        self.failure.lock().ok()?.clone()
    }

    /// Keeps the run's first failure.
    fn fail(&self, error: &IndexerError) {
        if let Ok(mut failure) = self.failure.lock()
            && failure.is_none()
        {
            *failure = Some(error.clone());
        }
    }
}

/// How [`Indexer::fetch`] pages.
#[derive(Debug, Clone, Copy)]
enum Paging<'a> {
    /// A search: each query until a short page or a thousand results.
    Search,
    /// The RSS feed (upstream's `isRecent`): each query until a page
    /// reaches the last sync's mark, one page when there is none.
    Recent(Option<&'a RssMark>),
}

/// What [`Indexer::fetch`] found.
struct Fetched {
    releases: Vec<ReleaseInfo>,
    /// [`Paging::Recent`]: a page reached the mark (or there was none).
    reached_mark: bool,
}

/// Upstream's provider page size: the indexer's default, at least
/// `min(100, max)` and at most its max.
#[must_use]
pub fn page_size(capabilities: &Capabilities) -> i32 {
    let max = capabilities.max_page_size;
    capabilities.default_page_size.clamp(max.min(100), max)
}

pub struct Indexer {
    flavor: Flavor,
    settings: NewznabSettings,
    /// The stored settings, the capabilities cache key.
    cache_key: String,
    http: reqwest::Client,
    rate_limit: Duration,
}

impl Indexer {
    /// The indexer for `implementation` (`Newznab` or `Torznab`, any case)
    /// with its stored settings.
    pub fn new(implementation: &str, stored: &Map<String, Value>) -> Result<Self, IndexerError> {
        Self::new_for(Library::Series, implementation, stored)
    }

    /// [`Indexer::new`] for a library's copy (D129): a movie copy's
    /// settings are read with the movies' defaults.
    pub fn new_for(
        library: Library,
        implementation: &str,
        stored: &Map<String, Value>,
    ) -> Result<Self, IndexerError> {
        let flavor = if implementation.eq_ignore_ascii_case("Torznab") {
            Flavor::Torznab
        } else if implementation.eq_ignore_ascii_case("Newznab") {
            Flavor::Newznab
        } else {
            return Err(IndexerError::Settings(format!(
                "unknown indexer implementation {implementation}"
            )));
        };
        let settings = NewznabSettings::from_stored_for(flavor, library, stored)
            .map_err(|error| IndexerError::Settings(error.to_string()))?;
        install_ring_provider();
        let http = reqwest::Client::builder()
            .proxy(denkeeper_http::proxy())
            .user_agent(concat!("denkeeper/", env!("CARGO_PKG_VERSION")))
            .timeout(Duration::from_secs(100))
            .build()
            .map_err(|error| IndexerError::Settings(error.to_string()))?;
        Ok(Self {
            flavor,
            cache_key: format!("{implementation}:{}", Value::Object(stored.clone())),
            settings,
            http,
            rate_limit: RATE_LIMIT,
        })
    }

    /// The same indexer without the pause between requests (tests).
    #[must_use]
    pub fn without_rate_limit(mut self) -> Self {
        self.rate_limit = Duration::ZERO;
        self
    }

    #[must_use]
    pub fn flavor(&self) -> Flavor {
        self.flavor
    }

    #[must_use]
    pub fn settings(&self) -> &NewznabSettings {
        &self.settings
    }

    /// The indexer's capabilities, cached for seven days. Unexpected values
    /// in them fall back to the defaults, as upstream; no answer, bad XML or
    /// a refused key are errors.
    pub async fn capabilities(&self) -> Result<Capabilities, IndexerError> {
        {
            let cache = capabilities_cache().lock().await;
            if let Some((fetched, capabilities)) = cache.get(&self.cache_key)
                && fetched.elapsed() < CAPABILITIES_TTL
            {
                return Ok(capabilities.clone());
            }
        }
        let mut url = format!(
            "{}{}?t=caps",
            self.settings.base_url.trim_end_matches('/'),
            self.settings.api_path.trim_end_matches('/')
        );
        if let Some(key) = self.api_key() {
            url.push_str(&format!("&apikey={key}"));
        }
        let body = self.get(&url).await.map_err(|error| self.cleansed(error))?;
        let capabilities = match parse_capabilities(&body).map_err(|error| self.cleansed(error)) {
            Ok(capabilities) => capabilities,
            Err(error @ (IndexerError::Xml(_) | IndexerError::ApiKey(_))) => return Err(error),
            Err(error) => {
                tracing::error!(%error, base_url = %self.settings.base_url, "unreadable capabilities; using the defaults");
                Capabilities::default()
            }
        };
        capabilities_cache().lock().await.insert(
            self.cache_key.clone(),
            (Instant::now(), capabilities.clone()),
        );
        Ok(capabilities)
    }

    /// The RSS feed's first page (upstream's RSS fetch without a mark),
    /// for a look at the feed that moves no mark.
    pub async fn fetch_recent(&self) -> Result<Vec<ReleaseInfo>, IndexerError> {
        Ok(self.fetch_rss(Library::Series, None).await?.releases)
    }

    /// Radarr's RSS feed over the movie categories, its first page.
    pub async fn fetch_recent_movies(&self) -> Result<Vec<ReleaseInfo>, IndexerError> {
        Ok(self.fetch_rss(Library::Movies, None).await?.releases)
    }

    /// Lidarr's RSS feed over the music categories (D177), its first page.
    pub async fn fetch_recent_music(&self) -> Result<Vec<ReleaseInfo>, IndexerError> {
        Ok(self.fetch_rss(Library::Music, None).await?.releases)
    }

    /// Upstream's `FetchReleases(isRecent)`: `library`'s RSS feed, paged
    /// until a page reaches `mark` (the last sync's newest release), one
    /// page without one (D192), so a sync asks for what is new rather
    /// than a thousand results. The caller keeps the returned newest
    /// release as the next mark.
    pub async fn fetch_rss(
        &self,
        library: Library,
        mark: Option<&RssMark>,
    ) -> Result<RecentReleases, IndexerError> {
        let capabilities = self.capabilities().await?;
        let size = page_size(&capabilities);
        let chain = match library {
            Library::Series => recent_requests(&self.settings, &capabilities, size),
            Library::Movies => movie_recent_requests(&self.settings, &capabilities, size),
            Library::Music => music_recent_requests(&self.settings, &capabilities, size),
        };
        let fetched = self.fetch(&chain, None, Paging::Recent(mark)).await?;
        Ok(RecentReleases {
            newest: RssMark::newest(&fetched.releases),
            covered: mark.is_none() || fetched.reached_mark,
            releases: fetched.releases,
        })
    }

    /// Radarr's movie search, answering pages `memo` already holds.
    pub async fn search_movie(
        &self,
        criteria: &MovieSearchCriteria,
        memo: Option<&SearchMemo>,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        self.search_with(memo, |capabilities, size| {
            movie_search_requests(&self.settings, capabilities, size, criteria)
        })
        .await
    }

    /// Lidarr's album or artist search, answering pages `memo` already
    /// holds.
    pub async fn search_music(
        &self,
        criteria: &MusicSearchCriteria,
        memo: Option<&SearchMemo>,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        self.search_with(memo, |capabilities, size| {
            music_search_requests(&self.settings, capabilities, size, criteria)
        })
        .await
    }

    pub async fn search(
        &self,
        criteria: &SearchCriteria,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        self.search_memoized(criteria, None).await
    }

    /// [`Indexer::search`], answering pages `memo` already holds from it.
    pub async fn search_memoized(
        &self,
        criteria: &SearchCriteria,
        memo: Option<&SearchMemo>,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        self.search_with(memo, |capabilities, size| {
            search_requests(&self.settings, capabilities, size, criteria)
        })
        .await
    }

    /// A search with the requests `requests` builds from the capabilities
    /// and page size. With a memo that holds a failure the indexer isn't
    /// asked: the failure comes back [`IndexerError::Remembered`]; a new
    /// failure is kept in it (D192).
    async fn search_with(
        &self,
        memo: Option<&SearchMemo>,
        requests: impl FnOnce(&Capabilities, i32) -> RequestChain,
    ) -> Result<Vec<ReleaseInfo>, IndexerError> {
        if let Some(error) = memo.and_then(SearchMemo::failure) {
            return Err(IndexerError::Remembered(Box::new(error)));
        }
        let outcome = match self.capabilities().await {
            Ok(capabilities) => {
                let chain = requests(&capabilities, page_size(&capabilities));
                self.fetch(&chain, memo, Paging::Search)
                    .await
                    .map(|fetched| fetched.releases)
            }
            Err(error) => Err(error),
        };
        if let (Some(memo), Err(error)) = (memo, &outcome) {
            memo.fail(error);
        }
        outcome
    }

    /// Upstream's `FetchReleases`: tier by tier until one finds something;
    /// each paged query until a short page or a thousand results, or as
    /// `paging` says for the RSS feed.
    async fn fetch(
        &self,
        chain: &RequestChain,
        memo: Option<&SearchMemo>,
        paging: Paging<'_>,
    ) -> Result<Fetched, IndexerError> {
        let mut releases: Vec<ReleaseInfo> = Vec::new();
        let mut reached_mark = false;
        let day_ago = Utc::now() - chrono::Duration::hours(24);
        for tier in &chain.tiers {
            for request in tier {
                let mut paged = Vec::new();
                for url in request.urls() {
                    let page = match memo.and_then(|memo| memo.get(&url)) {
                        Some(page) => page,
                        None => {
                            let page = self.fetch_page(&url).await?;
                            if let Some(memo) = memo {
                                memo.put(&url, &page);
                            }
                            page
                        }
                    };
                    let full = request.page_size() != 0
                        && page.len() >= usize::try_from(request.page_size()).unwrap_or(usize::MAX);
                    let oldest = page.iter().map(|release| release.publish_date).min();
                    let reaches = match paging {
                        Paging::Recent(Some(mark)) => mark.reached_by(&page),
                        Paging::Recent(None) | Paging::Search => false,
                    };
                    paged.extend(page);
                    match (paging, oldest) {
                        (Paging::Recent(None), Some(_)) => {
                            reached_mark = true;
                            break;
                        }
                        (Paging::Recent(Some(_)), Some(oldest)) => {
                            if reaches {
                                reached_mark = true;
                                break;
                            }
                            if paged.len() >= MAX_RESULTS_PER_QUERY && oldest < day_ago {
                                reached_mark = false;
                                break;
                            }
                        }
                        _ => {
                            if paged.len() >= MAX_RESULTS_PER_QUERY {
                                break;
                            }
                        }
                    }
                    if !full {
                        break;
                    }
                }
                releases.extend(paged.into_iter().filter(is_valid));
            }
            if !releases.is_empty() {
                break;
            }
        }
        Ok(Fetched {
            releases: self.cleanup(releases),
            reached_mark,
        })
    }

    /// Upstream's `CleanupReleases`: one release per guid; the indexer's
    /// multi-languages for releases that name several but no list.
    fn cleanup(&self, releases: Vec<ReleaseInfo>) -> Vec<ReleaseInfo> {
        let mut unique: Vec<ReleaseInfo> = Vec::with_capacity(releases.len());
        for mut release in releases {
            if unique.iter().any(|kept| kept.guid == release.guid) {
                continue;
            }
            if release.languages.is_empty()
                && !self.settings.multi_languages.is_empty()
                && has_multiple_languages(&release.title)
            {
                release.languages = self
                    .settings
                    .multi_languages
                    .iter()
                    .filter_map(|id| Language::by_id(*id))
                    .collect();
            }
            unique.push(release);
        }
        unique
    }

    async fn fetch_page(&self, url: &str) -> Result<Vec<ReleaseInfo>, IndexerError> {
        let page = match self.get(url).await {
            Ok(body) => parse_feed(&body, self.flavor, url),
            Err(error) => Err(error),
        };
        page.map_err(|error| self.cleansed(error))
    }

    /// `error` without the API key, URLs past their host and other
    /// secrets the indexer's own text may hold (D192).
    fn cleansed(&self, error: IndexerError) -> IndexerError {
        let key = self.api_key();
        error.map_messages(&|message: &str| cleanse_message(message, key.as_slice()))
    }

    /// A GET under the rate limit, with upstream's status handling.
    async fn get(&self, url: &str) -> Result<String, IndexerError> {
        self.wait_for_slot().await;
        let response = self
            .http
            .get(url)
            .header(reqwest::header::ACCEPT, ACCEPT_RSS)
            .send()
            .await
            .map_err(|error| IndexerError::Unavailable(describe(error)))?;
        let status = response.status();
        let content_type = response
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_owned();
        let retry_after = response
            .headers()
            .get(reqwest::header::RETRY_AFTER)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = response
            .text()
            .await
            .map_err(|error| IndexerError::Unavailable(describe(error)))?;
        if status == StatusCode::TOO_MANY_REQUESTS {
            let wait = retry_after
                .map_or_else(String::new, |seconds| format!(", retry after {seconds} s"));
            return Err(IndexerError::RequestLimit(format!(
                "Too many requests{wait}"
            )));
        }
        if status.is_server_error() {
            return Err(IndexerError::Unavailable(format!(
                "HTTP {}",
                status.as_u16()
            )));
        }
        // An error status with an XML body carries a Newznab error element,
        // which the parsers report; anything else is the status.
        if !status.is_success() && !content_type.contains("xml") {
            return Err(IndexerError::Http {
                status: status.as_u16(),
                message: status.canonical_reason().unwrap_or_default().to_owned(),
            });
        }
        if status.is_success() && content_type.contains("text/html") {
            return Err(IndexerError::Feed(
                "Indexer responded with html content. Site is likely blocked or unavailable."
                    .to_owned(),
            ));
        }
        Ok(body)
    }

    async fn wait_for_slot(&self) {
        if self.rate_limit.is_zero() {
            return;
        }
        let wait = {
            let mut slots = next_slots().lock().await;
            let now = Instant::now();
            let slot = slots.entry(self.settings.base_url.clone()).or_insert(now);
            let start = (*slot).max(now);
            *slot = start + self.rate_limit;
            start - now
        };
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }

    fn api_key(&self) -> Option<&str> {
        self.settings
            .api_key
            .as_deref()
            .filter(|key| !key.trim().is_empty())
    }

    /// Upstream's `Test`: the first RSS page answers with something, then
    /// (Torznab) Jackett's `all` endpoint is warned about, then the
    /// capabilities must allow TV searching.
    pub async fn test(&self) -> Vec<SettingsFailure> {
        if let Some(failure) = self.test_connection().await {
            return vec![failure];
        }
        let mut failures = Vec::new();
        if self.flavor == Flavor::Torznab {
            let jackett_all = ["/torznab/all", "/api/v2.0/indexers/all/results/torznab"];
            let uses_all = jackett_all.iter().any(|all| {
                self.settings.api_path.contains(all) || self.settings.base_url.contains(all)
            });
            if uses_all {
                let mut failure = SettingsFailure::new(
                    "ApiPath",
                    "Jackett's all endpoint is not supported, please add indexers individually"
                        .to_owned(),
                    Value::Null,
                    "PredicateValidator",
                );
                failure.is_warning = true;
                failures.push(
                    failure.with_detail(
                        "Jackett's all endpoint is not supported, please add indexers individually"
                            .to_owned(),
                    ),
                );
            }
        }
        match self.capabilities().await {
            Ok(capabilities) => {
                let plain = capabilities.supports_search("q");
                let tv = ["q", "tvdbid", "rid"].iter().any(|id| capabilities.supports_tv_search(id))
                    && capabilities.supports_tv_search("season")
                    && capabilities.supports_tv_search("ep");
                if !plain && !tv {
                    failures.push(failure("Indexer does not support required search parameters".to_owned()));
                }
            }
            Err(error) => failures.push(failure(format!(
                "Unable to connect to indexer: {error}. Check the log surrounding this error for details"
            ))),
        }
        failures
    }

    async fn test_connection(&self) -> Option<SettingsFailure> {
        let capabilities = match self.capabilities().await {
            Ok(capabilities) => capabilities,
            Err(error) => return Some(connection_failure(&error)),
        };
        let chain = recent_requests(&self.settings, &capabilities, page_size(&capabilities));
        let Some(url) = chain
            .all()
            .next()
            .and_then(|request| request.urls().into_iter().next())
        else {
            return Some(failure(
                "No RSS feed query available. This may be an issue with the indexer or your indexer category settings."
                    .to_owned(),
            ));
        };
        match self.fetch_page(&url).await {
            Ok(releases) if releases.is_empty() => Some(failure(
                "Query successful, but no results in the configured categories were returned from your indexer. This may be an issue with the indexer or your indexer category settings."
                    .to_owned(),
            )),
            Ok(_) => None,
            Err(error) => Some(connection_failure(&error)),
        }
    }

    /// The `newznabCategories` provider action: the indexer's categories as
    /// select options, or upstream's default TV categories when it can't
    /// be asked.
    pub async fn category_options(&self) -> Value {
        let categories = self
            .capabilities()
            .await
            .ok()
            .map(|capabilities| capabilities.categories);
        category_options(categories)
    }
}

fn failure(message: String) -> SettingsFailure {
    SettingsFailure::new("", message, Value::Null, "PredicateValidator")
}

/// Upstream's `TestConnection` messages.
fn connection_failure(error: &IndexerError) -> SettingsFailure {
    match error {
        IndexerError::ApiKey(_) => SettingsFailure::new(
            "ApiKey",
            "Invalid API Key".to_owned(),
            Value::Null,
            "PredicateValidator",
        ),
        IndexerError::RequestLimit(message) => failure(format!("Request limit reached: {message}")),
        IndexerError::Unavailable(message) if message.starts_with("HTTP 5") => failure(format!(
            "Unable to connect to indexer, indexer's server is unavailable. Try again later. {message}."
        )),
        IndexerError::Unavailable(message) => failure(format!(
            "Unable to connect to indexer, please check your DNS settings and ensure that IPv6 is working or disabled. {message}."
        )),
        IndexerError::Http {
            status: 401 | 403,
            message,
        } => failure(format!(
            "Unable to connect to indexer, invalid credentials. {message}."
        )),
        other => failure(format!(
            "Unable to connect to indexer: {other}. Check the log surrounding this error for details"
        )),
    }
}

/// Upstream's `NewznabCategoryFieldOptionsConverter`, as the action's
/// `{"options": [...]}`.
fn category_options(categories: Option<Vec<Category>>) -> Value {
    const IGNORED: [i32; 5] = [1000, 3000, 4000, 6000, 7000];
    const UNIMPORTANT: [i32; 2] = [0, 2000];
    let mut categories = categories.unwrap_or_else(|| {
        let sub = |id: i32, name: &str| Category {
            id,
            name: name.to_owned(),
            description: String::new(),
            subcategories: Vec::new(),
        };
        vec![Category {
            id: 5000,
            name: "TV".to_owned(),
            description: String::new(),
            subcategories: vec![
                sub(5070, "Anime"),
                sub(5080, "Documentary"),
                sub(5020, "Foreign"),
                sub(5040, "HD"),
                sub(5045, "UHD"),
                sub(5050, "Other"),
                sub(5030, "SD"),
                sub(5060, "Sport"),
                sub(5010, "WEB-DL"),
            ],
        }]
    });
    categories.retain(|category| !IGNORED.contains(&category.id));
    categories.sort_by_key(|category| (UNIMPORTANT.contains(&category.id), category.id));
    let mut options = Vec::new();
    for category in &mut categories {
        options.push(json!({"value": category.id, "name": category.name, "order": 0, "hint": format!("({})", category.id)}));
        category.subcategories.sort_by_key(|sub| sub.id);
        for sub in &category.subcategories {
            options.push(json!({
                "value": sub.id,
                "name": sub.name,
                "order": 0,
                "hint": format!("({})", sub.id),
                "parentValue": category.id,
            }));
        }
    }
    json!({ "options": options })
}

/// Upstream's `IsValidRelease`: a title and a download URL.
fn is_valid(release: &ReleaseInfo) -> bool {
    !release.title.trim().is_empty()
        && release
            .download_url
            .as_deref()
            .is_some_and(|url| !url.trim().is_empty())
}

/// A transport error without the URL, which holds the API key.
fn describe(error: reqwest::Error) -> String {
    let error = error.without_url();
    if error.is_timeout() {
        "The request timed out".to_owned()
    } else if error.is_connect() {
        "Could not connect".to_owned()
    } else {
        error.to_string()
    }
}

/// Same as denkeeper-metadata's: ring, deprecated for lacking post-quantum key
/// exchange, accepted (gotcha G3).
#[allow(
    deprecated,
    reason = "ring has no post-quantum key exchange; accepted, see G3"
)]
fn install_ring_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn page_size_follows_upstream() {
        let caps = |default, max| Capabilities {
            default_page_size: default,
            max_page_size: max,
            ..Capabilities::default()
        };
        assert_eq!(page_size(&caps(25, 30)), 30, "best reported by caps");
        assert_eq!(
            page_size(&caps(25, 250)),
            100,
            "not over 100 unless the default is"
        );
        assert_eq!(
            page_size(&caps(200, 250)),
            200,
            "over 100 when the default is"
        );
    }

    #[test]
    fn category_options_skip_irrelevant_categories() {
        let options = category_options(Some(vec![
            Category {
                id: 2000,
                name: "Movies".to_owned(),
                description: String::new(),
                subcategories: Vec::new(),
            },
            Category {
                id: 7000,
                name: "Other".to_owned(),
                description: String::new(),
                subcategories: Vec::new(),
            },
            Category {
                id: 5000,
                name: "TV".to_owned(),
                description: String::new(),
                subcategories: vec![Category {
                    id: 5040,
                    name: "HD".to_owned(),
                    description: String::new(),
                    subcategories: Vec::new(),
                }],
            },
        ]));
        let values: Vec<i64> = options["options"]
            .as_array()
            .expect("options")
            .iter()
            .map(|option| option["value"].as_i64().expect("value"))
            .collect();
        assert_eq!(
            values,
            [5000, 5040, 2000],
            "TV first, Movies last, Other gone"
        );
        assert_eq!(
            options["options"][1]["parentValue"], 5000,
            "sub categories name their parent"
        );
    }
}
