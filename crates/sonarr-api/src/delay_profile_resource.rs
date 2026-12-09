//! [`DelayProfileResource`]: upstream's v5 `DelayProfileResource`.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DelayProfileResource {
    pub id: i32,
    pub enable_usenet: bool,
    pub enable_torrent: bool,
    /// `usenet` or `torrent`.
    pub preferred_protocol: String,
    pub usenet_delay: i32,
    pub torrent_delay: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i32,
    pub order: i32,
    pub tags: Vec<i32>,
}

/// What a client sends; missing values take upstream's defaults (false,
/// 0, no tags).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DelayProfileRequest {
    pub id: i32,
    pub enable_usenet: bool,
    pub enable_torrent: bool,
    /// The enum's name (`usenet`, any case) or number (1 usenet, 2 torrent).
    pub preferred_protocol: Value,
    pub usenet_delay: i32,
    pub torrent_delay: i32,
    pub bypass_if_highest_quality: bool,
    pub bypass_if_above_custom_format_score: bool,
    pub minimum_custom_format_score: i32,
    pub order: i32,
    pub tags: Option<Vec<i32>>,
}

impl DelayProfileRequest {
    /// `usenet` or `torrent`; `None` for anything else (`unknown` included).
    #[must_use]
    pub fn protocol(&self) -> Option<&'static str> {
        match &self.preferred_protocol {
            Value::String(name) if name.eq_ignore_ascii_case("usenet") => Some("usenet"),
            Value::String(name) if name.eq_ignore_ascii_case("torrent") => Some("torrent"),
            Value::Number(number) => match number.as_i64() {
                Some(1) => Some("usenet"),
                Some(2) => Some("torrent"),
                _ => None,
            },
            _ => None,
        }
    }
}
