//! The season pack options (D257), Denkeeper's own, stored beside
//! upstream's media management options in their JSON.

use std::time::Duration;

use denkeeper_db::client_settings;
use denkeeper_db::sqlx;
use serde_json::Value;

/// The stored names.
pub const FILL: &str = "seasonPackFill";
pub const FILL_HOURS: &str = "seasonPackFillHours";
pub const SEED_MARGIN_DAYS: &str = "seedMarginDays";

/// [`FILL_HOURS`] when unset.
pub const DEFAULT_FILL_HOURS: u32 = 24;
/// [`SEED_MARGIN_DAYS`] when unset: a week, as the owner waits on a
/// tracker that miscounts seed time.
pub const DEFAULT_SEED_MARGIN_DAYS: u32 = 7;

/// When a season missing episodes is moved onto its season pack on its
/// own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillWait {
    /// Never on its own; Replace with Season Pack still can.
    Off,
    /// Once the missing episode aired this long ago.
    After(Duration),
    /// Once every download of the season has seeded its goal and the
    /// margin.
    Seeded,
    /// As soon as the pack is found.
    NoLimit,
}

/// The season pack options as read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeasonPackSettings {
    pub fill: FillWait,
    /// Seed time beyond an indexer's seed goal before a replaced download
    /// is removed, or counts as seeded for [`FillWait::Seeded`].
    pub seed_margin: Duration,
}

/// The options stored in the media management JSON.
///
/// # Errors
/// The database's.
pub async fn season_pack_settings(
    executor: impl sqlx::PgExecutor<'_>,
) -> Result<SeasonPackSettings, sqlx::Error> {
    let stored = client_settings::media_management_settings(executor).await?;
    Ok(read(&stored))
}

/// `stored`'s options; a missing or unreadable value is its default.
#[must_use]
pub fn read(stored: &Value) -> SeasonPackSettings {
    let whole = |name: &str, default: u32| {
        stored
            .get(name)
            .and_then(Value::as_u64)
            .and_then(|value| u32::try_from(value).ok())
            .unwrap_or(default)
    };
    let hours = whole(FILL_HOURS, DEFAULT_FILL_HOURS);
    let fill = match stored.get(FILL).and_then(Value::as_str) {
        Some("time") => FillWait::After(Duration::from_secs(u64::from(hours) * 3600)),
        Some("seed") => FillWait::Seeded,
        Some("noLimit") => FillWait::NoLimit,
        _ => FillWait::Off,
    };
    SeasonPackSettings {
        fill,
        seed_margin: Duration::from_secs(
            u64::from(whole(SEED_MARGIN_DAYS, DEFAULT_SEED_MARGIN_DAYS)) * 86_400,
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn options_read_with_their_defaults() {
        assert_eq!(
            read(&json!({})),
            SeasonPackSettings {
                fill: FillWait::Off,
                seed_margin: Duration::from_secs(7 * 86_400),
            },
            "off, a week's margin"
        );
        let stored = json!({ FILL: "time", FILL_HOURS: 6, SEED_MARGIN_DAYS: 0 });
        assert_eq!(
            read(&stored),
            SeasonPackSettings {
                fill: FillWait::After(Duration::from_secs(6 * 3600)),
                seed_margin: Duration::ZERO,
            },
            "six hours, no margin"
        );
        assert_eq!(
            read(&json!({ FILL: "seed" })).fill,
            FillWait::Seeded,
            "seed"
        );
        assert_eq!(
            read(&json!({ FILL: "noLimit" })).fill,
            FillWait::NoLimit,
            "no limit"
        );
        assert_eq!(
            read(&json!({ FILL: "time", FILL_HOURS: -3 })).fill,
            FillWait::After(Duration::from_secs(24 * 3600)),
            "an unreadable wait is the default"
        );
    }
}
