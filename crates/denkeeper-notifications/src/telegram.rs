//! Telegram (upstream's `Notifications/Telegram`): settings, the
//! validator, the HTML message with metadata links, and the Bot API's
//! `sendMessage` (D83).
// Ported from Sonarr's Telegram.cs, TelegramProxy.cs and
// TelegramSettings.cs (Copyright (c) Team Sonarr, GPLv3).

use denkeeper_provider::{
    FieldDefinition, FieldType, Privacy, SelectOption, SettingsFailure, ValueKind,
};
use serde_json::{Map, Value, json};

use crate::ConnectionError;
use crate::http;
use crate::music_messages;
use crate::notice::{Notice, NoticeMovie, NoticeSeries};
use crate::upstream_message;

/// Upstream's `URL`.
pub(crate) const API_BASE: &str = "https://api.telegram.org";
const APP_NAME: &str = "Denkeeper";

/// Upstream's `MetadataLinkType`, by value.
const LINK_TYPES: [&str; 4] = ["IMDb", "TVDb", "TVMaze", "Trakt"];
/// Upstream's `MetadataLinkPreviewType`: none, or a link type TVDb aside.
const PREVIEW_TYPES: [(i32, &str); 4] = [(-1, "None"), (0, "IMDb"), (2, "TVMaze"), (3, "Trakt")];

pub(crate) fn fields() -> Vec<FieldDefinition> {
    let links = LINK_TYPES
        .iter()
        .zip(0..)
        .map(|(label, value)| SelectOption::new(value, label))
        .collect();
    let previews = PREVIEW_TYPES
        .iter()
        .map(|(value, label)| SelectOption::new(*value, label))
        .collect();
    vec![
        FieldDefinition::new("botToken", "Bot Token", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_privacy(Privacy::ApiKey)
            .with_help_link("https://core.telegram.org/bots"),
        FieldDefinition::new("chatId", "Chat ID", FieldType::Textbox, ValueKind::Text, Value::Null)
            .with_help_text("You must start a conversation with the bot or add it to your group to receive messages")
            .with_help_link("http://stackoverflow.com/a/37396871/882971"),
        FieldDefinition::new("topicId", "Topic ID", FieldType::Textbox, ValueKind::OptionalInteger, Value::Null)
            .with_help_text("Specify a Topic ID to send notifications to that topic. Leave blank to use the general topic (Supergroups only)")
            .with_help_link("https://stackoverflow.com/a/75178418"),
        FieldDefinition::new("sendSilently", "Send Silently", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Sends the message silently. Users will receive a notification with no sound"),
        FieldDefinition::new("includeAppNameInTitle", "Include Denkeeper in Title", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Optionally prefix message title with Denkeeper to differentiate notifications from different applications"),
        FieldDefinition::new("includeInstanceNameInTitle", "Include Instance Name in Title", FieldType::Checkbox, ValueKind::Bool, json!(false))
            .with_help_text("Optionally include Instance name in notification"),
        FieldDefinition::new("metadataLinks", "Metadata Links", FieldType::Select, ValueKind::IntegerList, json!([]))
            .with_help_text("Add a links to series metadata when sending notifications")
            .with_select_options(links),
        FieldDefinition::new("linkPreview", "Link Preview", FieldType::Select, ValueKind::Integer, json!(-1))
            .with_help_text("Determines which link will be previewed in the Telegram notification. Choose 'None' to disable")
            .with_select_options(previews),
    ]
}

fn text<'a>(settings: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    settings
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
}

fn flag(settings: &Map<String, Value>, name: &str) -> bool {
    settings.get(name).and_then(Value::as_bool).unwrap_or(false)
}

fn link_types(settings: &Map<String, Value>) -> Vec<i64> {
    settings
        .get("metadataLinks")
        .and_then(Value::as_array)
        .map(|links| links.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default()
}

fn link_preview(settings: &Map<String, Value>) -> i64 {
    settings
        .get("linkPreview")
        .and_then(Value::as_i64)
        .unwrap_or(-1)
}

/// Upstream's `TelegramSettingsValidator`.
pub(crate) fn validate(settings: &Map<String, Value>) -> Vec<SettingsFailure> {
    let mut failures = Vec::new();
    for (field, property, display) in [
        ("botToken", "BotToken", "Bot Token"),
        ("chatId", "ChatId", "Chat Id"),
    ] {
        if text(settings, field).is_none() {
            failures.push(SettingsFailure::new(
                property,
                format!("'{display}' must not be empty."),
                settings.get(field).cloned().unwrap_or(Value::Null),
                "NotEmptyValidator",
            ));
        }
    }
    if let Some(topic) = settings.get("topicId").and_then(Value::as_i64)
        && topic <= 1
    {
        failures.push(SettingsFailure::new(
            "TopicId",
            "Topic ID must be greater than 1 or empty".to_owned(),
            json!(topic),
            "PredicateValidator",
        ));
    }
    let links = link_types(settings);
    for link in &links {
        if !(0..4).contains(link) {
            failures.push(SettingsFailure::new(
                "MetadataLinks",
                format!("MetadataLink is not valid: {link}"),
                json!(links),
                "CustomValidator",
            ));
        }
    }
    let preview = link_preview(settings);
    if !PREVIEW_TYPES
        .iter()
        .any(|(value, _)| i64::from(*value) == preview)
    {
        failures.push(SettingsFailure::new(
            "LinkPreview",
            format!("Selected value is not valid: {preview}"),
            json!(preview),
            "CustomValidator",
        ));
    } else if preview != -1 && !links.contains(&preview) {
        failures.push(SettingsFailure::new(
            "LinkPreview",
            "Link Preview must be one of the selected Metadata Links".to_owned(),
            json!(preview),
            "PredicateValidator",
        ));
    }
    failures
}

/// One link under the message: its type (for the preview), label and URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Link {
    pub kind: Option<i64>,
    pub label: String,
    pub url: String,
}

/// Upstream's `NotificationMetadataLinkGenerator`.
fn links(series: Option<&NoticeSeries>, selected: &[i64]) -> Vec<Link> {
    let Some(series) = series else {
        return Vec::new();
    };
    let mut links = Vec::new();
    for kind in selected {
        let url = match kind {
            0 => series
                .imdb_id
                .as_deref()
                .filter(|id| !id.trim().is_empty())
                .map(|id| format!("https://www.imdb.com/title/{id}")),
            1 => (series.tvdb_id > 0)
                .then(|| format!("http://www.thetvdb.com/?tab=series&id={}", series.tvdb_id)),
            2 => (series.tv_maze_id > 0)
                .then(|| format!("http://www.tvmaze.com/shows/{}/_", series.tv_maze_id)),
            3 => (series.tvdb_id > 0).then(|| {
                format!(
                    "http://trakt.tv/search/tvdb/{}?id_type=show",
                    series.tvdb_id
                )
            }),
            _ => None,
        };
        if let (Some(url), Some(label)) = (
            url,
            usize::try_from(*kind).ok().and_then(|i| LINK_TYPES.get(i)),
        ) {
            links.push(Link {
                kind: Some(*kind),
                label: (*label).to_owned(),
                url,
            });
        }
    }
    links
}

/// `HttpUtility.HtmlEncode`.
fn html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

/// The title as the settings want it: branded and with the instance name.
fn full_title(settings: &Map<String, Value>, title: &str, instance_name: &str) -> String {
    let mut title = if flag(settings, "includeAppNameInTitle") {
        format!("{APP_NAME} - {title}")
    } else {
        title.to_owned()
    };
    if flag(settings, "includeInstanceNameInTitle") {
        title = format!("{title} - {instance_name}");
    }
    title
}

/// Upstream's `SendNotification` payload: the bold title, the message and
/// the links, in HTML.
pub(crate) fn payload(
    settings: &Map<String, Value>,
    title: &str,
    message: &str,
    links: &[Link],
) -> Value {
    let mut text = format!("<b>{}</b>\n{}\n", html(title), html(message));
    for link in links {
        text.push_str(&format!(
            "<a href=\"{}\">{}</a>\n",
            link.url,
            html(&link.label)
        ));
    }
    let preview = link_preview(settings);
    let mut options = json!({ "is_disabled": preview == -1 });
    if let Some(link) = links.iter().find(|link| link.kind == Some(preview)) {
        options["url"] = json!(link.url);
    }
    let mut payload = json!({
        "chat_id": text_value(settings, "chatId"),
        "parse_mode": "HTML",
        "text": text,
        "disable_notification": flag(settings, "sendSilently"),
        "link_preview_options": options,
    });
    if let Some(topic) = settings.get("topicId").and_then(Value::as_i64) {
        payload["message_thread_id"] = json!(topic);
    }
    payload
}

fn text_value(settings: &Map<String, Value>, name: &str) -> String {
    text(settings, name).unwrap_or_default().to_owned()
}

/// The notice as upstream's Telegram sends it; `None` for events it skips.
pub(crate) fn message(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    if let Some(movie) = &notice.movie {
        return movie_message(settings, notice, movie, instance_name);
    }
    if notice.artist.is_some() || notice.event.is_lidarrs_own() {
        return music_message(settings, notice, instance_name);
    }
    // Upstream's Telegram titles Import Complete as a download.
    let title = if notice.event == crate::Event::ImportComplete {
        "Episode Downloaded"
    } else {
        upstream_message::title(notice.event)?
    };
    let message = upstream_message::message(notice)?;
    let health = matches!(
        notice.event,
        crate::Event::HealthIssue | crate::Event::HealthRestored
    );
    let links = if health {
        Vec::new()
    } else {
        links(notice.series.as_ref(), &link_types(settings))
    };
    Some(payload(
        settings,
        &full_title(settings, title, instance_name),
        &message,
        &links,
    ))
}

/// Radarr's `GetLinks`: TMDb, IMDb and Trakt, as the movie's
/// `metadataLinks` pick them.
fn movie_links(movie: &NoticeMovie, selected: &[i64]) -> Vec<Link> {
    let imdb = movie.imdb_id.as_deref().filter(|id| !id.trim().is_empty());
    selected
        .iter()
        .filter_map(|kind| {
            let (label, url) = match kind {
                0 => (movie.tmdb_id > 0).then(|| {
                    (
                        "TMDb",
                        format!("https://www.themoviedb.org/movie/{}", movie.tmdb_id),
                    )
                })?,
                1 => ("IMDb", format!("https://www.imdb.com/title/{}", imdb?)),
                2 => ("Trakt", format!("https://trakt.tv/movies/{}", imdb?)),
                _ => return None,
            };
            Some(Link {
                kind: None,
                label: label.to_owned(),
                url,
            })
        })
        .collect()
}

/// Radarr's Telegram (D166): its titles and lines, links but on manual
/// interaction, and no link preview options (its proxy sends none).
fn movie_message(
    settings: &Map<String, Value>,
    notice: &Notice,
    movie: &NoticeMovie,
    instance_name: &str,
) -> Option<Value> {
    let title = upstream_message::movie_title(notice)?;
    let message = upstream_message::movie_message(notice)?;
    let selected: Vec<i64> = settings
        .get("metadataLinks")
        .and_then(Value::as_array)
        .map(|links| links.iter().filter_map(Value::as_i64).collect())
        .unwrap_or_default();
    let links = if notice.event == crate::Event::ManualInteractionRequired {
        Vec::new()
    } else {
        movie_links(movie, &selected)
    };
    let mut payload = payload(
        settings,
        &full_title(settings, title, instance_name),
        &message,
        &links,
    );
    if let Some(map) = payload.as_object_mut() {
        map.remove("link_preview_options");
    }
    Some(payload)
}

/// Lidarr's Telegram (D177): its titles and lines, without links or
/// link preview options; no message on renames or retags.
fn music_message(
    settings: &Map<String, Value>,
    notice: &Notice,
    instance_name: &str,
) -> Option<Value> {
    if notice.event == crate::Event::TrackRetag {
        return None;
    }
    let title = music_messages::title(notice.event)?;
    let message = music_messages::message(notice)?;
    let mut payload = payload(
        settings,
        &full_title(settings, title, instance_name),
        &message,
        &[],
    );
    if let Some(map) = payload.as_object_mut() {
        map.remove("link_preview_options");
    }
    Some(payload)
}

/// The test message (upstream's `TelegramProxy.Test`).
pub(crate) fn test_payload(settings: &Map<String, Value>, instance_name: &str) -> Value {
    let links = [Link {
        kind: None,
        label: APP_NAME.to_owned(),
        url: env!("CARGO_PKG_REPOSITORY").to_owned(),
    }];
    payload(
        settings,
        &full_title(settings, "Test Notification", instance_name),
        &format!("This is a test message from {APP_NAME}"),
        &links,
    )
}

/// Posts to `{base}/bot{token}/sendmessage`.
pub(crate) async fn send(
    base: &str,
    settings: &Map<String, Value>,
    payload: &Value,
) -> Result<(), ConnectionError> {
    let token = text_value(settings, "botToken");
    let response = http::client()?
        .post(format!(
            "{}/bot{token}/sendmessage",
            base.trim_end_matches('/')
        ))
        .header(reqwest::header::ACCEPT, "application/json")
        .json(payload)
        .send()
        .await
        .map_err(|error| {
            ConnectionError::Unreachable(format!(
                "Unable to connect to Telegram API. Server connection failed: {}",
                error.without_url()
            ))
        })?;
    if response.status() == reqwest::StatusCode::BAD_REQUEST {
        let body: Value = response.json().await.unwrap_or_default();
        let description = body["description"].as_str().unwrap_or("Bad Request");
        return Err(ConnectionError::Rejected(description.to_owned()));
    }
    http::check(response).await
}

/// Upstream's test failure property for a Bot API error.
pub(crate) fn failure_property(error: &ConnectionError) -> &'static str {
    let ConnectionError::Rejected(description) = error else {
        return "BotToken";
    };
    let lower = description.to_lowercase();
    if lower.contains("chat not found")
        || lower.contains("group chat was upgraded to a supergroup chat")
    {
        "ChatId"
    } else if lower.contains("message thread not found") {
        "TopicId"
    } else {
        "BotToken"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;
    use crate::notice::{NoticeEpisode, NoticeRelease};

    fn settings(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn validator_follows_upstream() {
        let ok = settings(
            json!({"botToken": "1:a", "chatId": "-100", "metadataLinks": [0], "linkPreview": 0}),
        );
        assert!(validate(&ok).is_empty(), "{:?}", validate(&ok));
        let bad = settings(json!({"topicId": 1, "metadataLinks": [7], "linkPreview": 2}));
        let names: Vec<String> = validate(&bad)
            .into_iter()
            .map(|f| f.property_name)
            .collect();
        assert_eq!(
            names,
            [
                "BotToken",
                "ChatId",
                "TopicId",
                "MetadataLinks",
                "LinkPreview"
            ]
        );
    }

    #[test]
    fn a_grab_is_bold_title_message_and_links() {
        let mut notice = Notice::new(Event::Grab);
        notice.series = Some(NoticeSeries {
            title: "Tom & Jerry".to_owned(),
            series_type: "standard".to_owned(),
            imdb_id: Some("tt1".to_owned()),
            tvdb_id: 5,
            ..NoticeSeries::default()
        });
        notice.episodes = vec![NoticeEpisode {
            season_number: 1,
            episode_number: 2,
            title: Some("Two".to_owned()),
            ..NoticeEpisode::default()
        }];
        notice.release = Some(NoticeRelease {
            quality: "HDTV-720p".to_owned(),
            quality_version: 1,
            ..NoticeRelease::default()
        });
        let config = settings(json!({
            "chatId": "42", "includeAppNameInTitle": true, "includeInstanceNameInTitle": true,
            "metadataLinks": [0, 3], "linkPreview": 0, "topicId": 7, "sendSilently": true
        }));
        let payload = message(&config, &notice, "Home").unwrap();
        assert_eq!(
            payload["text"],
            "<b>Denkeeper - Episode Grabbed - Home</b>\nTom &amp; Jerry - 1x02 - Two [HDTV-720p]\n\
             <a href=\"https://www.imdb.com/title/tt1\">IMDb</a>\n\
             <a href=\"http://trakt.tv/search/tvdb/5?id_type=show\">Trakt</a>\n"
        );
        assert_eq!(payload["chat_id"], "42");
        assert_eq!(payload["parse_mode"], "HTML");
        assert_eq!(payload["disable_notification"], true);
        assert_eq!(payload["message_thread_id"], 7);
        assert_eq!(
            payload["link_preview_options"],
            json!({"is_disabled": false, "url": "https://www.imdb.com/title/tt1"})
        );
        notice.event = Event::Rename;
        assert_eq!(message(&config, &notice, "Home"), None);
        assert_eq!(
            failure_property(&ConnectionError::Rejected(
                "Bad Request: chat not found".to_owned()
            )),
            "ChatId"
        );
    }

    #[test]
    fn music_messages_are_lidarrs() {
        let mut notice = Notice::new(crate::Event::ArtistDelete);
        notice.artist = Some(crate::NoticeArtist {
            name: "Tom & Jerry".to_owned(),
            ..crate::NoticeArtist::default()
        });
        notice.deleted_files = true;
        let config = settings(json!({"chatId": "42", "includeAppNameInTitle": true}));
        let payload = message(&config, &notice, "Home").unwrap();
        assert_eq!(
            payload["text"],
            "<b>Denkeeper - Artist Deleted</b>\n\
             Tom &amp; Jerry - Artist removed and all files were deleted\n"
        );
        assert_eq!(payload.get("link_preview_options"), None);
        notice.event = crate::Event::TrackRetag;
        assert_eq!(message(&config, &notice, "Home"), None);
    }

    #[test]
    fn movie_messages_are_radarrs() {
        let mut notice = Notice::new(crate::Event::Download);
        notice.movie = Some(NoticeMovie {
            title: "Possible Heist".to_owned(),
            year: 2021,
            tmdb_id: 900_001,
            imdb_id: Some("tt9100010".to_owned()),
            ..NoticeMovie::default()
        });
        notice.file = Some(crate::notice::NoticeFile {
            quality: "Bluray-1080p".to_owned(),
            quality_version: 2,
            ..crate::notice::NoticeFile::default()
        });
        let settings =
            json!({"chatId": "c", "metadataLinks": [0, 2], "includeAppNameInTitle": true})
                .as_object()
                .cloned()
                .unwrap();
        let payload = message(&settings, &notice, "Denkeeper").unwrap();
        assert_eq!(
            payload["text"],
            "<b>Denkeeper - Movie Downloaded</b>\nPossible Heist (2021) [Bluray-1080p Proper] https://www.imdb.com/title/tt9100010/\n<a href=\"https://www.themoviedb.org/movie/900001\">TMDb</a>\n<a href=\"https://trakt.tv/movies/tt9100010\">Trakt</a>\n"
        );
        assert!(
            payload.get("link_preview_options").is_none(),
            "Radarr's Telegram messages set no link preview: {payload}"
        );
        notice.event = crate::Event::Rename;
        assert!(
            message(&settings, &notice, "x").is_none(),
            "Radarr's Telegram has no rename"
        );
    }
}
