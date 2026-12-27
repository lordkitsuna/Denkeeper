//! [`Connection`]: a stored connection, ready to send.

use chrono::Local;
use denkeeper_provider::SettingsFailure;
use serde_json::{Map, Value};

use crate::notice::Notice;
use crate::{discord, discord_messages, media_browser, telegram, webhook, webhook_messages};

#[derive(Debug, thiserror::Error)]
pub enum ConnectionError {
    #[error("{0}")]
    Settings(String),
    /// The request didn't get an answer (no route, refused, timed out).
    #[error("{0}")]
    Unreachable(String),
    /// The service answered with an error status.
    #[error("{0}")]
    Rejected(String),
}

/// One implementation's connection. Settings are read when sending, so an
/// edit takes effect on the next message.
#[derive(Debug, Clone)]
pub enum Connection {
    Discord(Map<String, Value>),
    /// Emby / Jellyfin.
    MediaBrowser(Map<String, Value>),
    /// The settings and the Bot API's address.
    Telegram(Map<String, Value>, String),
    Webhook(Map<String, Value>),
}

impl Connection {
    /// The connection for `implementation` with stored `settings`.
    ///
    /// # Errors
    /// An implementation this build doesn't have.
    pub fn new(
        implementation: &str,
        settings: &Map<String, Value>,
    ) -> Result<Self, ConnectionError> {
        match implementation.to_ascii_lowercase().as_str() {
            "discord" => Ok(Self::Discord(settings.clone())),
            "mediabrowser" => Ok(Self::MediaBrowser(settings.clone())),
            "telegram" => Ok(Self::Telegram(
                settings.clone(),
                telegram::API_BASE.to_owned(),
            )),
            "webhook" => Ok(Self::Webhook(settings.clone())),
            _ => Err(ConnectionError::Settings(format!(
                "unknown connection implementation {implementation}"
            ))),
        }
    }

    /// Telegram at another Bot API address (tests use a fake).
    #[must_use]
    pub fn telegram_at(settings: &Map<String, Value>, api_base: &str) -> Self {
        Self::Telegram(settings.clone(), api_base.to_owned())
    }

    /// Upstream's `Test()`: sends a test message. Empty when it went
    /// through; otherwise upstream's "Unable to send test message". The
    /// Webhook's payload carries `application_url` (the general
    /// settings' Application URL).
    pub async fn test(&self, application_url: &str) -> Vec<SettingsFailure> {
        let (property, sent) = match self {
            Self::Discord(settings) => {
                let message = format!(
                    "Test message from Denkeeper posted at {}",
                    Local::now().format("%-m/%-d/%Y %-I:%M:%S %p")
                );
                (
                    "",
                    discord::send(
                        settings,
                        &discord::payload(settings, Some(&message), Vec::new()),
                    )
                    .await,
                )
            }
            Self::MediaBrowser(settings) => return media_browser::test(settings).await,
            Self::Telegram(settings, base) => {
                let sent = telegram::send(
                    base,
                    settings,
                    &telegram::test_payload(settings, "Denkeeper"),
                )
                .await;
                if let Err(error) = sent {
                    return vec![SettingsFailure::new(
                        telegram::failure_property(&error),
                        format!("Unable to connect: {error}"),
                        Value::Null,
                        "PredicateValidator",
                    )];
                }
                ("", Ok(()))
            }
            Self::Webhook(settings) => (
                "Url",
                webhook::send(
                    settings,
                    &webhook::test_payload("Denkeeper", application_url),
                )
                .await,
            ),
        };
        match sent {
            Ok(()) => Vec::new(),
            Err(error) => vec![SettingsFailure::new(
                property,
                format!("Unable to send test message: {error}"),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// Radarr's `Test()` for a movie copy (D166): the Webhook sends
    /// Radarr's test payload; the others' test messages are the same.
    pub async fn test_movies(&self, application_url: &str) -> Vec<SettingsFailure> {
        let Self::Webhook(settings) = self else {
            return self.test(application_url).await;
        };
        let payload = webhook::movie_test_payload("Denkeeper", application_url);
        match webhook::send(settings, &payload).await {
            Ok(()) => Vec::new(),
            Err(error) => vec![SettingsFailure::new(
                "Url",
                format!("Unable to send test message: {error}"),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// Lidarr's `Test()` for a music copy (D177): the Webhook sends
    /// Lidarr's test payload; the others' test messages are the same.
    pub async fn test_music(&self, application_url: &str) -> Vec<SettingsFailure> {
        let Self::Webhook(settings) = self else {
            return self.test(application_url).await;
        };
        let payload = webhook::music_test_payload("Denkeeper", application_url);
        match webhook::send(settings, &payload).await {
            Ok(()) => Vec::new(),
            Err(error) => vec![SettingsFailure::new(
                "Url",
                format!("Unable to send test message: {error}"),
                Value::Null,
                "PredicateValidator",
            )],
        }
    }

    /// Tells the service about `notice`. `Ok(false)` when this
    /// implementation has no message for the event (nothing is sent).
    /// The Webhook's payload carries `application_url` (the general
    /// settings' Application URL, upstream's `WebhookBase`).
    ///
    /// # Errors
    /// The service couldn't be reached or refused it.
    pub async fn send_notice(
        &self,
        notice: &Notice,
        instance_name: &str,
        application_url: &str,
    ) -> Result<bool, ConnectionError> {
        let (payload, connection) = match self {
            Self::Discord(settings) => (
                discord_messages::message(settings, notice, instance_name),
                self,
            ),
            Self::MediaBrowser(settings) => {
                return media_browser::send_notice(settings, notice).await;
            }
            Self::Telegram(settings, _) => {
                (telegram::message(settings, notice, instance_name), self)
            }
            Self::Webhook(_) => (
                webhook_messages::message(notice, instance_name, application_url),
                self,
            ),
        };
        let Some(payload) = payload else {
            return Ok(false);
        };
        connection.send(&payload).await?;
        Ok(true)
    }

    /// Posts a payload already built for this implementation.
    ///
    /// # Errors
    /// The service couldn't be reached or refused it.
    pub async fn send(&self, payload: &Value) -> Result<(), ConnectionError> {
        match self {
            Self::Discord(settings) => discord::send(settings, payload).await,
            Self::MediaBrowser(_) => Err(ConnectionError::Settings(
                "Emby / Jellyfin sends notices, not payloads".to_owned(),
            )),
            Self::Telegram(settings, base) => telegram::send(base, settings, payload).await,
            Self::Webhook(settings) => webhook::send(settings, payload).await,
        }
    }
}
