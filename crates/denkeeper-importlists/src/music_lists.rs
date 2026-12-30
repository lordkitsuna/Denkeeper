//! Lidarr's import lists (upstream Lidarr's `ImportLists`: `LidarrImport`
//! with its `LidarrV1Proxy`, `CustomImport`, `HeadphonesImport`,
//! `LastFmUser`, `LastFmTag`, `MusicBrainzSeries`; D177): their
//! settings, validators, fetches and tests. A MusicBrainz series is read
//! through the server's MusicBrainz client, as the metadata is.

use denkeeper_provider::{
    FieldDefinition, FieldType, Privacy, SelectOption, SettingsFailure, ValueKind,
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::list_http;
use crate::sonarr_list::unable_to_connect;
use crate::{ImportListError, MusicListItem};

/// Last.fm's web service, as Lidarr's settings default to.
const LAST_FM_URL: &str = "https://ws.audioscrobbler.com/2.0/";

fn text_field(
    name: &'static str,
    label: &'static str,
    default: Value,
    help: &str,
) -> FieldDefinition {
    FieldDefinition::new(name, label, FieldType::Textbox, ValueKind::Text, default)
        .with_help_text(help)
}

fn text(settings: &Map<String, Value>, name: &str) -> String {
    settings
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

fn not_empty(
    settings: &Map<String, Value>,
    name: &str,
    property: &str,
    label: &str,
    failures: &mut Vec<SettingsFailure>,
) {
    let value = settings.get(name).cloned().unwrap_or(Value::Null);
    if value.as_str().is_none_or(|text| text.trim().is_empty()) {
        failures.push(SettingsFailure::new(
            property,
            format!("'{label}' must not be empty."),
            value,
            "NotEmptyValidator",
        ));
    }
}

/// Lidarr's `Count` rule: at most 1000.
fn count_failures(settings: &Map<String, Value>, failures: &mut Vec<SettingsFailure>) {
    let value = settings.get("count").cloned().unwrap_or(Value::Null);
    if value.as_i64().is_some_and(|count| count > 1000) {
        failures.push(SettingsFailure::new(
            "Count",
            "'Count' must be less than or equal to '1000'.".to_owned(),
            value,
            "LessThanOrEqualValidator",
        ));
    }
}

// --- Lidarr -------------------------------------------------------------

pub(crate) fn lidarr_fields() -> Vec<FieldDefinition> {
    vec![
        text_field(
            "baseUrl",
            "Full URL",
            json!(""),
            "URL, including port, of the Lidarr instance to import from",
        ),
        text_field(
            "apiKey",
            "API Key",
            json!(""),
            "Apikey of the Lidarr instance to import from",
        )
        .with_privacy(Privacy::ApiKey),
        FieldDefinition::new(
            "profileIds",
            "Profiles",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([]),
        )
        .with_help_text("Profiles from the source instance to import from")
        .with_options_action("getProfiles"),
        FieldDefinition::new(
            "tagIds",
            "Tags",
            FieldType::Select,
            ValueKind::IntegerList,
            json!([]),
        )
        .with_help_text("Tags from the source instance to import from")
        .with_options_action("getTags"),
        FieldDefinition::new(
            "rootFolderPaths",
            "Root Folders",
            FieldType::Select,
            ValueKind::TextList,
            json!([]),
        )
        .with_help_text("Root Folders from the source instance to import from")
        .with_options_action("getRootFolders"),
    ]
}

/// `LidarrSettingsValidator`: a root URL and an API key.
pub(crate) fn validate_lidarr(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("baseUrl").cloned().unwrap_or(Value::Null);
    let mut failures = list_http::root_url_failures("BaseUrl", "Base Url", &url);
    not_empty(settings, "apiKey", "ApiKey", "Api Key", &mut failures);
    failures
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemoteArtist {
    id: i32,
    artist_name: String,
    foreign_artist_id: String,
    monitored: bool,
    quality_profile_id: i32,
    root_folder_path: Option<String>,
    tags: Vec<i32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct RemoteAlbum {
    artist_id: i32,
    title: String,
    foreign_album_id: String,
    monitored: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Named {
    id: i32,
    name: Option<String>,
    label: Option<String>,
    path: Option<String>,
}

fn ints(settings: &Map<String, Value>, name: &str) -> Vec<i32> {
    settings
        .get(name)
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|value| value.as_i64().and_then(|id| i32::try_from(id).ok()))
        .collect()
}

/// Another Lidarr's monitored albums of monitored artists, filtered by
/// its quality profiles, tags and root folders.
#[derive(Debug, Clone)]
pub(crate) struct LidarrList {
    base_url: String,
    api_key: String,
    profile_ids: Vec<i32>,
    tag_ids: Vec<i32>,
    root_folder_paths: Vec<String>,
}

impl LidarrList {
    pub(crate) fn new(settings: &Map<String, Value>) -> Self {
        Self {
            base_url: text(settings, "baseUrl"),
            api_key: text(settings, "apiKey"),
            profile_ids: ints(settings, "profileIds"),
            tag_ids: ints(settings, "tagIds"),
            root_folder_paths: settings
                .get("rootFolderPaths")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
        }
    }

    /// `LidarrV1Proxy.Execute`: nothing without a URL and key.
    async fn get<T: serde::de::DeserializeOwned>(
        &self,
        resource: &str,
    ) -> Result<Vec<T>, ImportListError> {
        if self.base_url.trim().is_empty() || self.api_key.trim().is_empty() {
            return Ok(Vec::new());
        }
        let url = format!(
            "{}/{}",
            self.base_url.trim_end_matches('/'),
            resource.trim_start_matches('/')
        );
        let response = list_http::client(false)?
            .get(url)
            .header("Accept", "application/json")
            .header("X-Api-Key", &self.api_key)
            .send()
            .await?;
        let body = list_http::body(response).await?;
        serde_json::from_str(&body).map_err(|error| ImportListError::Parse(error.to_string()))
    }

    /// Upstream's `Fetch`: each monitored album of a monitored artist that
    /// passes the filters, with its artist.
    pub(crate) async fn fetch(&self) -> Result<Vec<MusicListItem>, ImportListError> {
        let albums: Vec<RemoteAlbum> = self.get("/api/v1/album").await?;
        let artists: Vec<RemoteArtist> = self.get("/api/v1/artist").await?;
        let mut items = Vec::new();
        for album in albums {
            let Some(artist) = artists.iter().find(|artist| artist.id == album.artist_id) else {
                return Err(ImportListError::Parse(format!(
                    "album {} names an unknown artist {}",
                    album.foreign_album_id, album.artist_id
                )));
            };
            let profile = self.profile_ids.is_empty()
                || self.profile_ids.contains(&artist.quality_profile_id);
            let tagged =
                self.tag_ids.is_empty() || self.tag_ids.iter().any(|tag| artist.tags.contains(tag));
            let root = artist
                .root_folder_path
                .clone()
                .unwrap_or_default()
                .to_lowercase();
            let rooted = self.root_folder_paths.is_empty()
                || self
                    .root_folder_paths
                    .iter()
                    .any(|path| root.contains(&path.to_lowercase()));
            if !(profile && tagged && rooted && album.monitored && artist.monitored) {
                continue;
            }
            items.push(MusicListItem {
                artist: Some(artist.artist_name.clone()),
                artist_mbid: Some(artist.foreign_artist_id.clone()),
                album: Some(album.title),
                album_mbid: Some(album.foreign_album_id),
            });
        }
        Ok(items)
    }

    /// `LidarrV1Proxy.Test`.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        match self.get::<Value>("/api/v1/artist").await {
            Ok(_) => Vec::new(),
            Err(ImportListError::Status { status: 401, .. }) => vec![SettingsFailure::new(
                "ApiKey",
                "API Key is invalid".to_owned(),
                Value::Null,
                "",
            )],
            Err(ImportListError::Status { redirect: true, .. }) => vec![SettingsFailure::new(
                "BaseUrl",
                "Lidarr URL is invalid, are you missing a URL base?".to_owned(),
                Value::Null,
                "",
            )],
            Err(error) => vec![unable_to_connect(&error)],
        }
    }

    /// Upstream's `RequestAction`: the remote's profiles, tags and root
    /// folders as select options.
    pub(crate) async fn action(&self, name: &str) -> Value {
        if self.api_key.trim().is_empty() {
            return json!({"devices": []});
        }
        let (resource, label): (&str, fn(&Named) -> Option<String>) = match name {
            "getProfiles" => ("/api/v1/qualityprofile", |named| named.name.clone()),
            "getTags" => ("/api/v1/tag", |named| named.label.clone()),
            "getRootFolders" => ("api/v1/rootfolder", |named| named.path.clone()),
            _ => return json!({}),
        };
        let mut found: Vec<Named> = self.get(resource).await.unwrap_or_default();
        found.sort_by_key(|named| label(named).unwrap_or_default().to_lowercase());
        let options: Vec<Value> = found
            .iter()
            .map(|named| {
                let name = label(named).unwrap_or_default();
                let value = if resource.ends_with("rootfolder") {
                    json!(name)
                } else {
                    json!(named.id)
                };
                json!({"value": value, "name": name})
            })
            .collect();
        json!({"options": options})
    }
}

// --- Custom -------------------------------------------------------------

pub(crate) fn custom_fields() -> Vec<FieldDefinition> {
    vec![text_field(
        "baseUrl",
        "List URL",
        json!(""),
        "The URL for the artist list",
    )]
}

pub(crate) fn validate_custom(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("baseUrl").cloned().unwrap_or(Value::Null);
    list_http::root_url_failures("BaseUrl", "Base Url", &url)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct CustomArtist {
    #[serde(alias = "MusicBrainzId", alias = "musicbrainzid")]
    #[serde(rename = "musicBrainzId")]
    music_brainz_id: Option<String>,
}

/// Lidarr's Custom List: a JSON array of `{MusicBrainzId}`.
async fn fetch_custom(base_url: &str) -> Result<Vec<MusicListItem>, ImportListError> {
    if base_url.trim().is_empty() {
        return Ok(Vec::new());
    }
    let response = list_http::client(true)?
        .get(base_url.trim_end_matches('/'))
        .header("Accept", "application/json")
        .send()
        .await?;
    let body = list_http::body(response).await?;
    let artists: Vec<CustomArtist> =
        serde_json::from_str(&body).map_err(|error| ImportListError::Parse(error.to_string()))?;
    Ok(artists
        .into_iter()
        .map(|artist| MusicListItem {
            artist_mbid: artist.music_brainz_id,
            ..MusicListItem::default()
        })
        .collect())
}

/// `CustomImportProxy.Test`.
async fn test_custom(base_url: &str) -> Vec<SettingsFailure> {
    let failure = |message: String| vec![SettingsFailure::new("BaseUrl", message, Value::Null, "")];
    match fetch_custom(base_url).await {
        Ok(_) => Vec::new(),
        Err(ImportListError::Status { status: 401, .. }) => {
            failure("It seems we are unauthorized to make this request.".to_owned())
        }
        Err(ImportListError::Status { status, .. }) => failure(format!(
            "We are unable to make the request to that URL. StatusCode: {status}"
        )),
        Err(_) => vec![SettingsFailure::new(
            "",
            "Unable to send test message".to_owned(),
            Value::Null,
            "",
        )],
    }
}

// --- Headphones ---------------------------------------------------------

pub(crate) fn headphones_fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new(
            "baseUrl",
            "Headphones URL",
            FieldType::Textbox,
            ValueKind::Text,
            json!("http://localhost:8181/"),
        ),
        // Masked (the audit's S5; upstream shows it).
        FieldDefinition::new(
            "apiKey",
            "API Key",
            FieldType::Textbox,
            ValueKind::Text,
            json!(""),
        )
        .with_privacy(Privacy::ApiKey),
    ]
}

pub(crate) fn validate_headphones(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let url = settings.get("baseUrl").cloned().unwrap_or(Value::Null);
    list_http::root_url_failures("BaseUrl", "Base Url", &url)
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct HeadphonesArtist {
    #[serde(rename = "ArtistName")]
    artist_name: Option<String>,
    #[serde(rename = "ArtistId")]
    artist_id: Option<String>,
}

// --- Last.fm ------------------------------------------------------------

fn last_fm_key_field() -> FieldDefinition {
    text_field(
        "apiKey",
        "API Key",
        json!(""),
        "Your own Last.fm API key (Lidarr's is its own; get one at https://www.last.fm/api/account/create)",
    )
    .with_privacy(Privacy::ApiKey)
}

fn count_field() -> FieldDefinition {
    FieldDefinition::new(
        "count",
        "Count",
        FieldType::Number,
        ValueKind::Integer,
        json!(25),
    )
    .with_help_text("Number of results to pull from list (Max 1000)")
}

pub(crate) fn last_fm_user_fields() -> Vec<FieldDefinition> {
    vec![
        text_field(
            "userId",
            "Last.fm UserID",
            json!(""),
            "Last.fm UserId to pull artists from",
        ),
        FieldDefinition::new(
            "method",
            "List",
            FieldType::Select,
            ValueKind::Integer,
            json!(0),
        )
        .with_select_options(vec![
            SelectOption::labelled(0, "Top Artists", 52),
            SelectOption::labelled(1, "Top Albums", 54),
        ]),
        FieldDefinition::new(
            "period",
            "Period",
            FieldType::Select,
            ValueKind::Integer,
            json!(0),
        )
        .with_help_text("The time period over which to retrieve top artists for")
        .with_select_options(vec![
            SelectOption::labelled(0, "Overall", 60),
            SelectOption::labelled(1, "Last Week", 62),
            SelectOption::labelled(2, "Last Month", 64),
            SelectOption::labelled(3, "Last 3 Months", 66),
            SelectOption::labelled(4, "Last 6 Months", 68),
            SelectOption::labelled(5, "Last 12 Months", 70),
        ]),
        count_field(),
        last_fm_key_field(),
    ]
}

pub(crate) fn validate_last_fm_user(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    not_empty(settings, "userId", "UserId", "User Id", &mut failures);
    count_failures(settings, &mut failures);
    not_empty(settings, "apiKey", "ApiKey", "Api Key", &mut failures);
    failures
}

pub(crate) fn last_fm_tag_fields() -> Vec<FieldDefinition> {
    vec![
        text_field(
            "tagId",
            "Last.fm Tag",
            json!(""),
            "Tag to pull artists from",
        ),
        count_field(),
        last_fm_key_field(),
    ]
}

pub(crate) fn validate_last_fm_tag(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    not_empty(settings, "tagId", "TagId", "Tag Id", &mut failures);
    count_failures(settings, &mut failures);
    not_empty(settings, "apiKey", "ApiKey", "Api Key", &mut failures);
    failures
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmArtist {
    name: Option<String>,
    mbid: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmAlbum {
    artist: LastFmArtist,
    name: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmArtists {
    artist: Vec<LastFmArtist>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmAlbums {
    album: Vec<LastFmAlbum>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmResponse {
    topartists: Option<LastFmArtists>,
    topalbums: Option<LastFmAlbums>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
struct LastFmError {
    error: Option<i64>,
    message: Option<String>,
}

/// Last.fm gives `""` for an unknown MusicBrainz id.
fn known(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.trim().is_empty())
}

/// `LastFmParser`: top artists, or top albums by name (Last.fm's album
/// id is a release's, not the release group Lidarr wants).
fn parse_last_fm(body: &str) -> Result<Vec<MusicListItem>, ImportListError> {
    let response: LastFmResponse =
        serde_json::from_str(body).map_err(|error| ImportListError::Parse(error.to_string()))?;
    Ok(match (response.topartists, response.topalbums) {
        (Some(artists), _) => artists
            .artist
            .into_iter()
            .map(|artist| MusicListItem {
                artist: known(artist.name),
                artist_mbid: known(artist.mbid),
                ..MusicListItem::default()
            })
            .collect(),
        (None, Some(albums)) => albums
            .album
            .into_iter()
            .map(|album| MusicListItem {
                artist: known(album.artist.name),
                artist_mbid: known(album.artist.mbid),
                album: known(album.name),
                album_mbid: None,
            })
            .collect(),
        (None, None) => Vec::new(),
    })
}

// --- The HTTP lists -----------------------------------------------------

/// The lists Lidarr reads with `HttpImportListBase`: one request, one
/// parser.
#[derive(Debug, Clone)]
pub(crate) enum FeedKind {
    Headphones,
    LastFmUser,
    LastFmTag,
}

#[derive(Debug, Clone)]
pub(crate) struct FeedList {
    kind: FeedKind,
    settings: Map<String, Value>,
}

/// Why an HTTP list failed (upstream's `ImportListException` messages).
fn feed_error(kind: &FeedKind, status: u16, body: &str) -> ImportListError {
    if matches!(kind, FeedKind::LastFmUser | FeedKind::LastFmTag)
        && let Ok(LastFmError {
            error: Some(code),
            message,
        }) = serde_json::from_str::<LastFmError>(body)
    {
        return ImportListError::Settings(format!(
            "Last.fm API call returned an error: Code {code}, Message '{}'",
            message.unwrap_or_default()
        ));
    }
    let api = match kind {
        FeedKind::Headphones => "Import List",
        FeedKind::LastFmUser | FeedKind::LastFmTag => "Last.fm",
    };
    ImportListError::Settings(format!(
        "{api} API call resulted in an unexpected StatusCode [{status}]"
    ))
}

impl FeedList {
    pub(crate) fn new(kind: FeedKind, settings: &Map<String, Value>) -> Self {
        Self {
            kind,
            settings: settings.clone(),
        }
    }

    /// The request's URL. Last.fm's base URL isn't a field (Lidarr's
    /// isn't either); a stored `baseUrl` replaces it, which tests use.
    fn url(&self) -> Result<reqwest::Url, ImportListError> {
        let number = |name: &str, default: i64| {
            self.settings
                .get(name)
                .and_then(Value::as_i64)
                .unwrap_or(default)
                .to_string()
        };
        let last_fm = self
            .settings
            .get("baseUrl")
            .and_then(Value::as_str)
            .filter(|url| !url.trim().is_empty())
            .unwrap_or(LAST_FM_URL)
            .to_owned();
        let api_key = text(&self.settings, "apiKey");
        let parsed = match self.kind {
            FeedKind::Headphones => reqwest::Url::parse(&format!(
                "{}/api?cmd=getIndex&apikey={api_key}",
                text(&self.settings, "baseUrl").trim_end_matches('/'),
            )),
            FeedKind::LastFmUser => {
                let method = if number("method", 0) == "1" {
                    "user.gettopalbums"
                } else {
                    "user.gettopartists"
                };
                let period = match number("period", 0).as_str() {
                    "1" => "7day",
                    "2" => "1month",
                    "3" => "3month",
                    "4" => "6month",
                    "5" => "12month",
                    _ => "overall",
                };
                reqwest::Url::parse_with_params(
                    &last_fm,
                    &[
                        ("api_key", api_key.as_str()),
                        ("method", method),
                        ("user", text(&self.settings, "userId").as_str()),
                        ("period", period),
                        ("limit", number("count", 25).as_str()),
                        ("format", "json"),
                    ],
                )
            }
            FeedKind::LastFmTag => reqwest::Url::parse_with_params(
                &last_fm,
                &[
                    ("api_key", api_key.as_str()),
                    ("method", "tag.gettopartists"),
                    ("tag", text(&self.settings, "tagId").as_str()),
                    ("limit", number("count", 25).as_str()),
                    ("format", "json"),
                ],
            ),
        };
        parsed.map_err(|error| ImportListError::Settings(format!("Invalid list URL: {error}")))
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<MusicListItem>, ImportListError> {
        let response = list_http::client(true)?
            .get(self.url()?)
            .header("Accept", "application/json")
            .send()
            .await?;
        let status = response.status().as_u16();
        let body = response.text().await?;
        if status != 200 {
            return Err(feed_error(&self.kind, status, &body));
        }
        match self.kind {
            FeedKind::Headphones => {
                let artists: Option<Vec<HeadphonesArtist>> = serde_json::from_str(&body)
                    .map_err(|error| ImportListError::Parse(error.to_string()))?;
                Ok(artists
                    .unwrap_or_default()
                    .into_iter()
                    .map(|artist| MusicListItem {
                        artist: known(artist.artist_name),
                        artist_mbid: known(artist.artist_id),
                        ..MusicListItem::default()
                    })
                    .collect())
            }
            FeedKind::LastFmUser | FeedKind::LastFmTag => parse_last_fm(&body),
        }
    }

    /// `HttpImportListBase.TestConnection`.
    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        let failure = |message: String| vec![SettingsFailure::new("", message, Value::Null, "")];
        match self.fetch().await {
            Ok(items) if items.is_empty() => failure(
                "No results were returned from your import list, please check your settings."
                    .to_owned(),
            ),
            Ok(_) => Vec::new(),
            Err(ImportListError::Settings(message)) => {
                failure(format!("Unable to connect to import list. {message}"))
            }
            Err(_) => failure(
                "Unable to connect to import list, check the log for more details".to_owned(),
            ),
        }
    }
}

// --- MusicBrainz Series -------------------------------------------------

pub(crate) fn musicbrainz_series_fields() -> Vec<FieldDefinition> {
    vec![text_field(
        "seriesId",
        "Series Id",
        json!(""),
        "The GUID at the end of the MusicBrainz URL (e.g. 4b5f2897-9b05-4799-b895-6620e27143e7)",
    )]
}

/// Lidarr's validator has no rules.
pub(crate) fn validate_musicbrainz_series(_settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    Vec::new()
}

/// The Custom List, by its URL.
pub(crate) struct CustomList {
    base_url: String,
}

impl CustomList {
    pub(crate) fn new(settings: &Map<String, Value>) -> Self {
        Self {
            base_url: text(settings, "baseUrl"),
        }
    }

    pub(crate) async fn fetch(&self) -> Result<Vec<MusicListItem>, ImportListError> {
        fetch_custom(&self.base_url).await
    }

    pub(crate) async fn test(&self) -> Vec<SettingsFailure> {
        test_custom(&self.base_url).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_fm_answers_are_read_as_lidarrs() {
        let artists = parse_last_fm(
            r#"{"topartists": {"artist": [{"name": "A", "mbid": "m1"}, {"name": "B", "mbid": ""}]}}"#,
        )
        .unwrap();
        assert_eq!(
            artists,
            [
                MusicListItem {
                    artist: Some("A".to_owned()),
                    artist_mbid: Some("m1".to_owned()),
                    ..MusicListItem::default()
                },
                MusicListItem {
                    artist: Some("B".to_owned()),
                    ..MusicListItem::default()
                },
            ]
        );
        let albums = parse_last_fm(
            r#"{"topalbums": {"album": [{"name": "X", "mbid": "r1", "artist": {"name": "A", "mbid": "m1"}}]}}"#,
        )
        .unwrap();
        assert_eq!(
            albums,
            [MusicListItem {
                artist: Some("A".to_owned()),
                artist_mbid: Some("m1".to_owned()),
                album: Some("X".to_owned()),
                album_mbid: None,
            }]
        );
    }

    #[test]
    fn last_fm_requests_are_lidarrs() {
        let settings = |value: Value| value.as_object().unwrap().clone();
        let user = FeedList::new(
            FeedKind::LastFmUser,
            &settings(
                json!({"userId": "some one", "method": 1, "period": 3, "count": 50, "apiKey": "k"}),
            ),
        );
        assert_eq!(
            user.url().unwrap().as_str(),
            "https://ws.audioscrobbler.com/2.0/?api_key=k&method=user.gettopalbums&user=some+one&period=3month&limit=50&format=json"
        );
        let tag = FeedList::new(
            FeedKind::LastFmTag,
            &settings(json!({"tagId": "rock", "apiKey": "k"})),
        );
        assert_eq!(
            tag.url().unwrap().as_str(),
            "https://ws.audioscrobbler.com/2.0/?api_key=k&method=tag.gettopartists&tag=rock&limit=25&format=json"
        );
        let failures = validate_last_fm_user(&settings(json!({"userId": "", "count": 1001})));
        assert_eq!(
            failures
                .iter()
                .map(|failure| failure.message.as_str())
                .collect::<Vec<_>>(),
            [
                "'User Id' must not be empty.",
                "'Count' must be less than or equal to '1000'.",
                "'Api Key' must not be empty.",
            ]
        );
    }
}
