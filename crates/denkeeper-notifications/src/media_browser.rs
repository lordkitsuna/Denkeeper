//! Emby / Jellyfin (upstream's `Notifications/MediaBrowser`): settings,
//! the validator, admin notifications and library updates (D84).
// Ported from Sonarr's MediaBrowser.cs, MediaBrowserProxy.cs,
// MediaBrowserService.cs and MediaBrowserSettings.cs (Copyright (c) Team
// Sonarr, GPLv3).

use std::collections::BTreeSet;

use denkeeper_provider::settings_rules::{is_valid_host, starts_with_http_url};
use denkeeper_provider::{FieldDefinition, FieldType, Privacy, SettingsFailure, ValueKind};
use reqwest::{RequestBuilder, StatusCode};
use serde_json::{Map, Value, json};

use crate::ConnectionError;
use crate::events::Event;
use crate::http;
use crate::music_messages;
use crate::notice::{Notice, NoticeMovie, NoticeSeries};
use crate::upstream_message;

const APP_NAME: &str = "Denkeeper";

pub(crate) fn fields() -> Vec<FieldDefinition> {
    vec![
        FieldDefinition::new("host", "Host", FieldType::Textbox, ValueKind::Text, Value::Null),
        FieldDefinition::new("port", "Port", FieldType::Textbox, ValueKind::Integer, json!(8096)),
        FieldDefinition::new("useSsl", "Use SSL", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Connect to Emby/Jellyfin over HTTPS instead of HTTP"),
        FieldDefinition::new("urlBase", "URL Base", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Adds a prefix to the Emby/Jellyfin url, such as http://[host]:[port]/[urlBase]/mediabrowser"),
        FieldDefinition::new("apiKey", "API Key", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey),
        FieldDefinition::new("notify", "Send Notifications", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Have Emby send notifications to configured providers. Not supported on Jellyfin."),
        FieldDefinition::new("updateLibrary", "Update Library", FieldType::Checkbox, ValueKind::Bool, json!(true))
            .with_help_text("Update Library on Import, Rename, or Delete"),
        FieldDefinition::new("mapFrom", "Map Paths From", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Denkeeper path, used to modify series paths when Emby/Jellyfin sees library path location differently from Denkeeper (Requires 'Update Library')"),
        FieldDefinition::new("mapTo", "Map Paths To", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("Emby/Jellyfin path, used to modify series paths when Emby/Jellyfin sees library path location differently from Denkeeper (Requires 'Update Library')"),
    ]
}

fn text<'a>(settings: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    settings
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn flag(settings: &Map<String, Value>, name: &str, default: bool) -> bool {
    settings
        .get(name)
        .and_then(Value::as_bool)
        .unwrap_or(default)
}

fn not_empty(
    property: &str,
    display: &str,
    settings: &Map<String, Value>,
    field: &str,
) -> SettingsFailure {
    SettingsFailure::new(
        property,
        format!("'{display}' must not be empty."),
        settings.get(field).cloned().unwrap_or(Value::Null),
        "NotEmptyValidator",
    )
}

/// Upstream's `MediaBrowserSettingsValidator`.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    let host = text(settings, "host");
    if host.is_none() {
        failures.push(not_empty("Host", "Host", settings, "host"));
    }
    if !host.is_some_and(is_valid_host) {
        failures.push(SettingsFailure::new(
            "Host",
            "must be valid Host without http://".to_owned(),
            settings.get("host").cloned().unwrap_or(Value::Null),
            "PredicateValidator",
        ));
    }
    if text(settings, "apiKey").is_none() {
        failures.push(not_empty("ApiKey", "Api Key", settings, "apiKey"));
    }
    let map_from = text(settings, "mapFrom");
    let map_to = text(settings, "mapTo");
    if map_from.is_none() && map_to.is_some() {
        failures.push(not_empty("MapFrom", "Map From", settings, "mapFrom"));
    }
    if map_to.is_none() && map_from.is_some() {
        failures.push(not_empty("MapTo", "Map To", settings, "mapTo"));
    }
    if let Some(url_base) = text(settings, "urlBase")
        && starts_with_http_url(url_base)
    {
        failures.push(SettingsFailure::new(
            "UrlBase",
            "Must be a valid URL path (ie: '/sonarr')".to_owned(),
            json!(url_base),
            "RegularExpressionValidator",
        ));
    }
    failures
}

/// Upstream's `GetUrl`: scheme, host (IPv6 in brackets), port, URL base.
fn base_url(settings: &Map<String, Value>) -> String {
    let scheme = if flag(settings, "useSsl", false) {
        "https"
    } else {
        "http"
    };
    let host = text(settings, "host").unwrap_or_default().trim();
    let host = if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_owned()
    };
    let port = settings.get("port").and_then(Value::as_i64).unwrap_or(8096);
    let url_base = text(settings, "urlBase")
        .unwrap_or_default()
        .trim()
        .trim_matches('/');
    if url_base.is_empty() {
        format!("{scheme}://{host}:{port}")
    } else {
        format!("{scheme}://{host}:{port}/{url_base}")
    }
}

/// Upstream's `BuildRequest`: the token in both headers Emby and Jellyfin
/// read.
fn request(
    client: &reqwest::Client,
    method: reqwest::Method,
    settings: &Map<String, Value>,
    path: &str,
) -> RequestBuilder {
    let key = text(settings, "apiKey").unwrap_or_default();
    client
        .request(method, format!("{}{path}", base_url(settings)))
        .header("X-MediaBrowser-Token", key)
        .header(
            reqwest::header::AUTHORIZATION,
            format!("MediaBrowser Token=\"{key}\""),
        )
}

/// A failed call: the status when the server answered.
struct Failure {
    status: Option<StatusCode>,
    error: ConnectionError,
}

impl From<ConnectionError> for Failure {
    fn from(error: ConnectionError) -> Self {
        Self {
            status: None,
            error,
        }
    }
}

async fn call(builder: RequestBuilder) -> Result<reqwest::Response, Failure> {
    let response = builder.send().await.map_err(|error| Failure {
        status: None,
        error: ConnectionError::Unreachable(error.without_url().to_string()),
    })?;
    let status = response.status();
    if status.is_success() {
        return Ok(response);
    }
    let error = http::check(response)
        .await
        .err()
        .unwrap_or_else(|| ConnectionError::Rejected(format!("HTTP {}", status.as_u16())));
    Err(Failure {
        status: Some(status),
        error,
    })
}

/// Upstream's `Notify`: an admin notification (Emby only).
async fn notify(settings: &Map<String, Value>, title: &str, message: &str) -> Result<(), Failure> {
    let client = http::client()?;
    call(
        request(
            &client,
            reqwest::Method::POST,
            settings,
            "/Notifications/Admin",
        )
        .json(&json!({ "Name": title, "Description": message })),
    )
    .await
    .map(drop)
}

/// A provider id as Emby (numbers) or Jellyfin (strings) sends it.
fn provider_id(ids: &Value, name: &str) -> Option<i64> {
    match &ids[name] {
        Value::Number(number) => number.as_i64(),
        Value::String(text) => text.parse().ok(),
        _ => None,
    }
    .filter(|id| *id != 0)
}

/// Upstream's `MediaBrowserMatchQuality`, best first.
fn match_quality(item: &Value, series: &NoticeSeries) -> u8 {
    let ids = &item["ProviderIds"];
    let id_matches = provider_id(ids, "Tvdb") == Some(series.tvdb_id)
        || ids["Imdb"]
            .as_str()
            .is_some_and(|imdb| series.imdb_id.as_deref() == Some(imdb))
        || provider_id(ids, "TvMaze") == Some(series.tv_maze_id)
        || provider_id(ids, "Tmdb") == Some(series.tmdb_id);
    if id_matches {
        0
    } else if item["Name"].as_str() == Some(series.title.as_str()) {
        1
    } else {
        2
    }
}

/// Radarr's `GetPaths` match: TMDb or IMDb id, else the title.
fn movie_match_quality(item: &Value, movie: &NoticeMovie) -> u8 {
    let ids = &item["ProviderIds"];
    let id_matches = provider_id(ids, "Tmdb") == Some(i64::from(movie.tmdb_id))
        || ids["Imdb"]
            .as_str()
            .is_some_and(|imdb| movie.imdb_id.as_deref() == Some(imdb));
    if id_matches {
        0
    } else if item["Name"].as_str() == Some(movie.title.as_str()) {
        1
    } else {
        2
    }
}

/// Upstream's `GetPaths`: the server's paths for the series or movie, by
/// id where it has one, else by name; none when nothing matches.
fn matching_paths(items: &Value, quality: impl Fn(&Value) -> u8) -> BTreeSet<String> {
    let items = items["Items"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let Some(best) = items.iter().map(&quality).min() else {
        return BTreeSet::new();
    };
    if best == 2 {
        return BTreeSet::new();
    }
    items
        .iter()
        .filter(|item| quality(item) == best)
        .filter_map(|item| item["Path"].as_str().map(str::to_owned))
        .collect()
}

/// Upstream's path mapping: the series path under "Map Paths From" moved
/// under "Map Paths To", in the target's separators.
fn mapped_path(settings: &Map<String, Value>, path: &str) -> String {
    let (Some(from), Some(to)) = (text(settings, "mapFrom"), text(settings, "mapTo")) else {
        return path.to_owned();
    };
    let is_separator = |c: char| c == '/' || c == '\\';
    let from = from.trim_end_matches(is_separator);
    let Some(rest) = path
        .strip_prefix(from)
        .filter(|rest| rest.is_empty() || rest.starts_with(is_separator))
    else {
        return path.to_owned();
    };
    let separator = if to.contains('\\') && !to.contains('/') {
        '\\'
    } else {
        '/'
    };
    let rest: String = rest
        .trim_start_matches(is_separator)
        .chars()
        .map(|c| if is_separator(c) { separator } else { c })
        .collect();
    let to = to.trim_end_matches(is_separator);
    if rest.is_empty() {
        to.to_owned()
    } else {
        format!("{to}{separator}{rest}")
    }
}

/// What an update is about: a series (Sonarr's) or a movie (Radarr's).
#[derive(Clone, Copy)]
enum Subject<'a> {
    Series(&'a NoticeSeries),
    Movie(&'a NoticeMovie),
}

/// Upstream's `Update`: tells the server the series' or movie's folders
/// changed.
async fn update(
    settings: &Map<String, Value>,
    subject: Subject<'_>,
    update_type: &str,
) -> Result<(), Failure> {
    let client = http::client()?;
    let (kind, year, path) = match subject {
        Subject::Series(series) => ("Series", series.year, &series.path),
        Subject::Movie(movie) => ("Movie", movie.year, &movie.path),
    };
    let items = call(request(
        &client,
        reqwest::Method::GET,
        settings,
        &format!(
            "/Items?recursive=true&includeItemTypes={kind}&fields=Path,ProviderIds&years={year}"
        ),
    ))
    .await?;
    let items: Value = items.json().await.unwrap_or_default();
    let mut paths = match subject {
        Subject::Series(series) => matching_paths(&items, |item| match_quality(item, series)),
        Subject::Movie(movie) => matching_paths(&items, |item| movie_match_quality(item, movie)),
    };
    paths.insert(mapped_path(settings, path));
    for path in paths {
        call(
            request(
                &client,
                reqwest::Method::POST,
                settings,
                "/Library/Media/Updated",
            )
            .json(&json!({ "Updates": [{ "Path": path, "UpdateType": update_type }] })),
        )
        .await?;
    }
    Ok(())
}

/// Upstream's `UpdateIfEnabled` types per event.
fn update_type(event: Event) -> Option<&'static str> {
    match event {
        Event::Download | Event::Upgrade | Event::ImportComplete | Event::SeriesAdd => {
            Some("Created")
        }
        Event::Rename => Some("Modified"),
        Event::EpisodeFileDelete | Event::EpisodeFileDeleteForUpgrade | Event::SeriesDelete => {
            Some("Deleted")
        }
        _ => None,
    }
}

/// Upstream's per-event handling: a branded notification when "Send
/// Notifications" is on, then a library update when "Update Library" is.
/// `Ok(false)` when neither applies.
pub(crate) async fn send_notice(
    settings: &Map<String, Value>,
    notice: &Notice,
) -> Result<bool, ConnectionError> {
    if let Some(movie) = &notice.movie {
        return send_movie_notice(settings, notice, movie).await;
    }
    if notice.artist.is_some() {
        return send_music_notice(settings, notice).await;
    }
    let mut sent = false;
    if flag(settings, "notify", false)
        && let (Some(title), Some(message)) = (
            upstream_message::title(notice.event),
            upstream_message::message(notice),
        )
    {
        notify(settings, &format!("{APP_NAME} - {title}"), &message)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    if flag(settings, "updateLibrary", true)
        && let (Some(update_type), Some(series)) = (update_type(notice.event), &notice.series)
    {
        update(settings, Subject::Series(series), update_type)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    Ok(sent)
}

/// Radarr's `MediaBrowser` per event (D166): a branded notification
/// (Grab, Download, Movie Deleted with its files, Movie File Deleted)
/// and a library update (Download, Rename, those deletes). An upgrade is
/// titled as a download, as Radarr's.
async fn send_movie_notice(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
) -> Result<bool, ConnectionError> {
    let (title, update_type) = match notice.event {
        Event::Grab => (Some("Movie Grabbed"), None),
        Event::Download | Event::Upgrade => (Some("Movie Downloaded"), Some("Created")),
        Event::Rename => (None, Some("Modified")),
        Event::MovieDelete if notice.deleted_files => (Some("Movie Deleted"), Some("Deleted")),
        Event::MovieFileDelete | Event::MovieFileDeleteForUpgrade => {
            (Some("Movie File Deleted"), Some("Deleted"))
        }
        _ => (None, None),
    };
    let mut sent = false;
    if flag(settings, "notify", false)
        && let (Some(title), Some(message)) = (title, upstream_message::movie_message(notice))
    {
        notify(settings, &format!("{APP_NAME} - {title}"), &message)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    if flag(settings, "updateLibrary", true)
        && let Some(update_type) = update_type
    {
        update(settings, Subject::Movie(movie), update_type)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    Ok(sent)
}

/// Lidarr's `MediaBrowser` per event (D177): a branded notification
/// (grab, import, artist added or deleted, album deleted, retag) and a
/// library update (import, rename, those adds and deletes).
async fn send_music_notice(
    settings: &Map<String, Value>,
    notice: &Notice,
) -> Result<bool, ConnectionError> {
    let updates = matches!(
        notice.event,
        Event::ReleaseImport
            | Event::Rename
            | Event::ArtistAdd
            | Event::ArtistDelete
            | Event::AlbumDelete
    );
    let notifies = matches!(
        notice.event,
        Event::Grab
            | Event::ReleaseImport
            | Event::ArtistAdd
            | Event::ArtistDelete
            | Event::AlbumDelete
            | Event::TrackRetag
    );
    let mut sent = false;
    if notifies
        && flag(settings, "notify", false)
        && let (Some(title), Some(message)) = (
            music_messages::title(notice.event),
            music_messages::message(notice),
        )
    {
        notify(settings, &format!("{APP_NAME} - {title}"), &message)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    if updates && flag(settings, "updateLibrary", true) {
        update_music(settings)
            .await
            .map_err(|failure| failure.error)?;
        sent = true;
    }
    Ok(sent)
}

/// Lidarr's `Update` for music: the server's music folders are told
/// they changed, or the whole library refreshed when it has none.
/// Lidarr's own code sends each folder as the text `music` (it assigns
/// the collection type instead of filtering on it); this sends the
/// music folders' paths, as it means to.
async fn update_music(settings: &Map<String, Value>) -> Result<(), Failure> {
    let client = http::client()?;
    let folders = call(request(
        &client,
        reqwest::Method::GET,
        settings,
        "/Library/MediaFolders",
    ))
    .await?;
    let folders: Value = folders.json().await.unwrap_or_default();
    let updates: Vec<Value> = folders["Items"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|folder| folder["CollectionType"].as_str() == Some("music"))
        .filter_map(|folder| folder["Path"].as_str())
        .map(|path| json!({"Path": path, "UpdateType": "Created"}))
        .collect();
    let builder = if updates.is_empty() {
        request(&client, reqwest::Method::POST, settings, "/Library/Refresh")
    } else {
        request(
            &client,
            reqwest::Method::POST,
            settings,
            "/Library/Media/Updated",
        )
        .json(&json!({ "Updates": updates }))
    };
    call(builder).await.map(drop)
}

/// Upstream's `MediaBrowserService.Test`: reads the server's configuration,
/// then sends a test notification when notifications are on.
pub(crate) async fn test(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let failure = |property: &str, message: String| {
        vec![SettingsFailure::new(
            property,
            message,
            Value::Null,
            "PredicateValidator",
        )]
    };
    let checked = match http::client() {
        Ok(client) => {
            call(request(
                &client,
                reqwest::Method::GET,
                settings,
                "/System/Configuration",
            ))
            .await
        }
        Err(error) => Err(error.into()),
    };
    if let Err(Failure { status, error }) = checked {
        if status == Some(StatusCode::UNAUTHORIZED) {
            return failure("ApiKey", "API Key is invalid".to_owned());
        }
        return failure("Host", format!("Unable to send test message: {error}"));
    }
    if flag(settings, "notify", false)
        && let Err(Failure { status, error }) = notify(
            settings,
            &format!("Test from {APP_NAME}"),
            "Success! MediaBrowser has been successfully configured!",
        )
        .await
    {
        if status == Some(StatusCode::NOT_FOUND) {
            return failure(
                "Notify",
                "Unable to send notification to Emby. If you're using Jellyfin disable 'Send Notifications'".to_owned(),
            );
        }
        return failure("Host", format!("Unable to send test message: {error}"));
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn validator_follows_upstream() {
        let ok = settings(json!({"host": "emby.local", "port": 8096, "apiKey": "k"}));
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let bad = settings(json!({"host": "http://x", "mapTo": "/media", "urlBase": "http://x"}));
        let names: Vec<String> = validate(&bad)
            .into_iter()
            .map(|f| f.property_name)
            .collect();
        assert_eq!(names, ["Host", "ApiKey", "MapFrom", "UrlBase"]);
    }

    #[test]
    fn urls_and_paths_follow_the_settings() {
        let config = settings(
            json!({"host": "::1", "port": 8920, "useSsl": true, "urlBase": "/emby/",
            "mapFrom": "/tv/", "mapTo": "D:\\TV"}),
        );
        assert_eq!(base_url(&config), "https://[::1]:8920/emby");
        assert_eq!(
            mapped_path(&config, "/tv/Show (2020)"),
            "D:\\TV\\Show (2020)"
        );
        assert_eq!(mapped_path(&config, "/tvshows/Show"), "/tvshows/Show");
    }

    #[test]
    fn series_are_found_by_id_before_name() {
        let series = NoticeSeries {
            title: "Show".to_owned(),
            tvdb_id: 5,
            ..NoticeSeries::default()
        };
        let items = json!({"Items": [
            {"Name": "Show", "Path": "/by-name"},
            {"Name": "Other", "Path": "/by-id", "ProviderIds": {"Tvdb": "5"}},
            {"Name": "Else", "Path": "/none"}
        ]});
        assert_eq!(
            matching_paths(&items, |item| match_quality(item, &series)),
            BTreeSet::from(["/by-id".to_owned()])
        );
        let by_name =
            json!({"Items": [{"Name": "Show", "Path": "/by-name"}, {"Name": "x", "Path": "/x"}]});
        assert_eq!(
            matching_paths(&by_name, |item| match_quality(item, &series)),
            BTreeSet::from(["/by-name".to_owned()])
        );
        assert!(
            matching_paths(&json!({"Items": [{"Name": "x", "Path": "/x"}]}), |item| {
                match_quality(item, &series)
            })
            .is_empty(),
            "an item without the series' ids or name matches nothing"
        );
    }

    #[test]
    fn movies_are_found_by_tmdb_or_imdb_id_before_title() {
        let movie = NoticeMovie {
            title: "Possible Heist".to_owned(),
            tmdb_id: 900_001,
            imdb_id: Some("tt9100010".to_owned()),
            ..NoticeMovie::default()
        };
        let items = json!({"Items": [
            {"Name": "Possible Heist", "Path": "/by-name"},
            {"Name": "Other", "Path": "/by-tmdb", "ProviderIds": {"Tmdb": "900001"}},
            {"Name": "Else", "Path": "/by-imdb", "ProviderIds": {"Imdb": "tt9100010"}}
        ]});
        assert_eq!(
            matching_paths(&items, |item| movie_match_quality(item, &movie)),
            BTreeSet::from(["/by-imdb".to_owned(), "/by-tmdb".to_owned()])
        );
    }
}
