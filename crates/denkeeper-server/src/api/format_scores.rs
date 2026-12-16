//! Custom formats and scores for API resources that show a release title
//! (history, queue; D27): the series' profile scores what the title matches.

use std::collections::HashMap;

use denkeeper_db::library;
use denkeeper_db::profiles;
use denkeeper_db::sqlx::PgPool;
use denkeeper_parser::title_parser::parse_title;
use denkeeper_profiles::QualityProfile;
use denkeeper_profiles::custom_format::{CustomFormat, FormatInput};
use serde_json::{Value, json};

use crate::search::series_judge::formats_of;

/// Loaded once per request.
pub struct FormatScores {
    formats: Vec<CustomFormat>,
    profiles: HashMap<i32, QualityProfile>,
    /// Series id to its profile id.
    series_profiles: HashMap<i32, i32>,
}

impl FormatScores {
    /// Formats and the profiles of `series_ids`.
    ///
    /// # Errors
    /// A database error.
    pub async fn load(
        pool: &PgPool,
        series_ids: &[i32],
    ) -> Result<Self, denkeeper_db::sqlx::Error> {
        let formats = profiles::custom_formats(pool).await?;
        if formats.is_empty() || series_ids.is_empty() {
            return Ok(Self {
                formats,
                profiles: HashMap::new(),
                series_profiles: HashMap::new(),
            });
        }
        let profiles = profiles::quality_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| (profile.id, profile))
            .collect();
        let mut series_profiles = HashMap::new();
        for series_id in series_ids {
            if let Some(info) = library::series_search_info(pool, *series_id).await? {
                series_profiles.insert(*series_id, info.quality_profile_id);
            }
        }
        Ok(Self {
            formats,
            profiles,
            series_profiles,
        })
    }

    /// `customFormats` (id and name) and `customFormatScore` for a title of
    /// the series; `group` overrides the parsed release group.
    #[must_use]
    pub fn of(
        &self,
        series_id: Option<i32>,
        title: &str,
        group: Option<&str>,
        size: i64,
    ) -> (Vec<Value>, i32) {
        if self.formats.is_empty() {
            return (Vec::new(), 0);
        }
        let Some(mut parsed) = parse_title(title) else {
            return (Vec::new(), 0);
        };
        if let Some(group) = group.filter(|group| !group.trim().is_empty()) {
            parsed.release_group = Some(group.to_owned());
        }
        let input = FormatInput::from_parsed(&parsed, size);
        let empty = QualityProfile {
            id: 0,
            name: String::new(),
            upgrade_allowed: false,
            cutoff: 0,
            items: Vec::new(),
            min_format_score: 0,
            cutoff_format_score: 0,
            min_upgrade_format_score: 1,
            format_items: Vec::new(),
        };
        let profile = series_id
            .and_then(|id| self.series_profiles.get(&id))
            .and_then(|profile| self.profiles.get(profile))
            .unwrap_or(&empty);
        let (matched, score) = formats_of(profile, &self.formats, &input);
        (
            matched
                .into_iter()
                .map(|(id, name)| json!({ "id": id, "name": name }))
                .collect(),
            score,
        )
    }
}
