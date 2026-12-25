//! Applying the plan's settings (D35, step 11c): tags, root folders,
//! quality definition titles, custom formats and quality profiles. Each
//! item is written on its own; one that fails is reported and the rest go
//! on, so a re-run picks up where a failure stopped.

use std::collections::HashMap;

use denkeeper_db::library;
use denkeeper_db::profiles::{self, SaveFormatError};
use denkeeper_db::sqlx::PgPool;
use denkeeper_parser::quality::Quality;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::profile_validation::validate_profile;
use denkeeper_profiles::{FormatItem, ProfileItem, QualityProfile};

use super::dry_run::ImportError;
use super::import_plan::{Action, ImportPlan, PlanItem};
use super::sonarr_model::{SonarrCustomFormat, SonarrData, SonarrQualityProfile};

/// What applying did, a line per item, in order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportLog {
    pub lines: Vec<String>,
    /// Items that should have been written but weren't.
    pub failures: usize,
}

impl ImportLog {
    pub fn done(&mut self, line: impl Into<String>) {
        self.lines.push(line.into());
    }

    pub fn failed(&mut self, line: impl Into<String>) {
        self.failures += 1;
        self.lines.push(format!("FAILED {}", line.into()));
    }
}

/// Sonarr's ids to Denkeeper's, for what later steps refer to.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct IdMap {
    pub tags: HashMap<i32, i32>,
    pub custom_formats: HashMap<i32, i32>,
    pub quality_profiles: HashMap<i32, i32>,
}

/// Writes the settings the plan creates or updates.
pub async fn apply_settings(
    pool: &PgPool,
    data: &SonarrData,
    plan: &ImportPlan,
    log: &mut ImportLog,
) -> Result<IdMap, ImportError> {
    let mut ids = IdMap::default();

    // Tags: every Sonarr tag maps to one here, created or reused.
    let mut connection = pool.acquire().await?;
    for tag in &data.tags {
        let id = library::ensure_tag(&mut connection, &tag.label).await?;
        ids.tags.insert(tag.id, id);
    }
    drop(connection);
    let created = plan
        .tags
        .iter()
        .filter(|item| item.action == Action::Create)
        .count();
    log.done(format!(
        "Tags: {created} created, {} reused",
        data.tags.len() - created
    ));

    for item in creates(&plan.root_folders) {
        match library::insert_root_folder(pool, &item.name).await {
            Ok(_) => log.done(format!("Root folder {} added", item.name)),
            Err(library::AddRootFolderError::Exists(_)) => {}
            Err(library::AddRootFolderError::Database(error)) => return Err(error.into()),
        }
    }

    let definitions = profiles::quality_definitions(pool).await?;
    let titles: Vec<(i32, String)> = data
        .quality_definitions
        .iter()
        .filter_map(|sonarr| {
            let ours = definitions
                .iter()
                .find(|row| row.quality.id == sonarr.quality_id)?;
            (ours.title != sonarr.title && !sonarr.title.trim().is_empty())
                .then(|| (ours.id, sonarr.title.clone()))
        })
        .collect();
    if !titles.is_empty() {
        let mut connection = pool.acquire().await?;
        profiles::update_definition_titles(&mut connection, &titles).await?;
        log.done(format!("Quality titles: {} renamed", titles.len()));
    }

    let existing_formats = profiles::custom_formats(pool).await?;
    for (format, item) in data.custom_formats.iter().zip(&plan.custom_formats) {
        if item.action == Action::Skip {
            continue;
        }
        let existing = existing_formats
            .iter()
            .find(|ours| ours.name.eq_ignore_ascii_case(&format.name))
            .map(|ours| ours.id);
        match save_format(pool, format, existing).await {
            Ok(id) => {
                ids.custom_formats.insert(format.id, id);
                log.done(format!(
                    "Custom format {} {}",
                    format.name,
                    if existing.is_some() {
                        "replaced"
                    } else {
                        "created"
                    }
                ));
            }
            Err(reason) => log.failed(format!("custom format {}: {reason}", format.name)),
        }
    }
    // Formats Denkeeper already had under the same name and Sonarr's
    // skipped ones still map, so profiles keep their scores.
    for format in &data.custom_formats {
        if let std::collections::hash_map::Entry::Vacant(entry) =
            ids.custom_formats.entry(format.id)
            && let Some(ours) = existing_formats
                .iter()
                .find(|ours| ours.name.eq_ignore_ascii_case(&format.name))
        {
            entry.insert(ours.id);
        }
    }

    let existing_profiles = profiles::quality_profiles(pool).await?;
    for (profile, item) in data.quality_profiles.iter().zip(&plan.quality_profiles) {
        let existing = existing_profiles
            .iter()
            .find(|ours| ours.name.eq_ignore_ascii_case(&profile.name))
            .map(|ours| ours.id);
        if item.action == Action::Skip {
            if let Some(id) = existing {
                ids.quality_profiles.insert(profile.id, id);
            }
            continue;
        }
        match save_profile(pool, profile, existing, &ids.custom_formats, log).await {
            Ok(id) => {
                ids.quality_profiles.insert(profile.id, id);
                log.done(format!(
                    "Quality profile {} {}",
                    profile.name,
                    if existing.is_some() {
                        "replaced"
                    } else {
                        "created"
                    }
                ));
            }
            Err(reason) => log.failed(format!("quality profile {}: {reason}", profile.name)),
        }
    }

    // Naming settings (D42): Sonarr's replace ours.
    if let (Some(naming), Some(item)) = (&data.naming, plan.naming.first())
        && item.action == Action::Update
    {
        match denkeeper_db::naming_settings::save_naming_config(pool, naming).await {
            Ok(()) => log.done("Naming settings updated".to_owned()),
            Err(error) => log.failed(format!("naming settings: {error}")),
        }
    }

    // Delay profiles, in Sonarr's order: added ones go after ours (D38).
    for (profile, item) in data.delay_profiles.iter().zip(&plan.delay_profiles) {
        if item.action == Action::Skip {
            continue;
        }
        let mut tags: Vec<i32> = profile
            .tags
            .iter()
            .filter_map(|tag| ids.tags.get(tag).copied())
            .collect();
        tags.sort_unstable();
        tags.dedup();
        let ours = profiles::DelayProfile {
            id: if profile.id == 1 {
                profiles::DEFAULT_DELAY_PROFILE
            } else {
                0
            },
            // Sonarr requires one; a row with neither keeps usenet on.
            enable_usenet: profile.enable_usenet || !profile.enable_torrent,
            enable_torrent: profile.enable_torrent,
            preferred_protocol: profile.preferred_protocol.to_owned(),
            usenet_delay: profile.usenet_delay,
            torrent_delay: profile.torrent_delay,
            order: 0,
            bypass_if_highest_quality: profile.bypass_if_highest_quality,
            bypass_if_above_custom_format_score: profile.bypass_if_above_custom_format_score,
            minimum_custom_format_score: profile.minimum_custom_format_score,
            tags: if profile.id == 1 { Vec::new() } else { tags },
        };
        let saved = if profile.id == 1 {
            profiles::update_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        } else {
            profiles::insert_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        };
        match saved {
            Ok(()) => log.done(format!(
                "Delay profile {} {}",
                item.name,
                if profile.id == 1 {
                    "updated"
                } else {
                    "created"
                }
            )),
            Err(error) => log.failed(format!("delay profile {}: {error}", item.name)),
        }
    }
    Ok(ids)
}

fn creates(items: &[PlanItem]) -> impl Iterator<Item = &PlanItem> {
    items.iter().filter(|item| item.action == Action::Create)
}

async fn save_format(
    pool: &PgPool,
    format: &SonarrCustomFormat,
    existing: Option<i32>,
) -> Result<i32, String> {
    let specifications = format
        .specifications
        .iter()
        .map(|specification| specification.to_specification())
        .collect::<Result<Vec<_>, _>>()?;
    let ours = CustomFormat {
        id: existing.unwrap_or(0),
        name: format.name.clone(),
        include_when_renaming: format.include_when_renaming,
        specifications,
    };
    let saved = match existing {
        Some(id) => profiles::update_custom_format(pool, &ours)
            .await
            .map(|_| id),
        None => profiles::insert_custom_format(pool, &ours).await,
    };
    saved.map_err(|error| match error {
        SaveFormatError::NameTaken => "a format with this name already exists".to_owned(),
        SaveFormatError::Database(error) => error.to_string(),
    })
}

/// Every profile lists every quality (upstream's `QualityItemsValidator`).
/// A profile from an older Sonarr may lack ones added since: they're added
/// as not allowed, ranked lowest. Returns how many.
fn add_missing_qualities(items: &mut Vec<ProfileItem>) -> usize {
    let listed: std::collections::HashSet<i32> = items
        .iter()
        .flat_map(|item| {
            item.quality
                .into_iter()
                .chain(item.items.iter().filter_map(|inner| inner.quality))
        })
        .map(|quality| quality.id)
        .collect();
    let missing: Vec<ProfileItem> = Quality::ALL
        .iter()
        .filter(|quality| !listed.contains(&quality.id))
        .map(|quality| ProfileItem {
            id: 0,
            name: None,
            quality: Some(*quality),
            items: Vec::new(),
            allowed: false,
            min_size: None,
            max_size: None,
            preferred_size: None,
        })
        .collect();
    let count = missing.len();
    items.splice(0..0, missing);
    count
}

async fn save_profile(
    pool: &PgPool,
    profile: &SonarrQualityProfile,
    existing: Option<i32>,
    formats: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<i32, String> {
    let mut items: Vec<ProfileItem> =
        serde_json::from_value(profile.items.clone()).map_err(|error| error.to_string())?;
    let added = add_missing_qualities(&mut items);
    if added > 0 {
        log.done(format!(
            "Quality profile {}: {added} qualities it didn't list added, not allowed",
            profile.name
        ));
    }
    let mut format_items = Vec::new();
    for (sonarr_format, score) in &profile.format_items {
        match formats.get(sonarr_format) {
            Some(format_id) => format_items.push(FormatItem {
                format_id: *format_id,
                score: *score,
            }),
            None if *score != 0 => log.done(format!(
                "Quality profile {}: the score {score} for a custom format that wasn't imported is dropped",
                profile.name
            )),
            None => {}
        }
    }
    let ours = QualityProfile {
        id: existing.unwrap_or(0),
        name: profile.name.clone(),
        upgrade_allowed: profile.upgrade_allowed,
        cutoff: profile.cutoff,
        items,
        min_format_score: profile.min_format_score,
        cutoff_format_score: profile.cutoff_format_score,
        min_upgrade_format_score: profile.min_upgrade_format_score,
        format_items,
    };
    let issues = validate_profile(&ours);
    if let Some(issue) = issues.first() {
        return Err(issue.message.clone());
    }
    let saved = match existing {
        Some(id) => profiles::update_quality_profile(pool, &ours)
            .await
            .map(|_| id),
        None => profiles::insert_quality_profile(pool, &ours).await,
    };
    saved.map_err(|error| error.to_string())
}
