//! The import's plan (D35): what each item from Sonarr would become, worked
//! out before anything is written. The dry run shows it; applying runs it.
//!
//! Settings take Sonarr's values: custom formats and quality profiles with
//! a name Denkeeper already has (its defaults, say) are updated. Tags and
//! root folders already there are reused; series (by TMDB id), indexers and
//! download clients already there are left alone. So an import can run
//! again.

use std::collections::{BTreeSet, HashMap};

use denkeeper_profiles::ProfileItem;
use serde::Serialize;

use super::sonarr_model::{
    SonarrData, SonarrDelayProfile, SonarrProvider, SonarrReleaseProfile, SonarrRemotePathMapping,
    SonarrSeries,
};

/// What happens to one item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Action {
    Create,
    Update,
    Skip,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanItem {
    pub name: String,
    pub action: Action,
    /// Why it's skipped, or what to know about it.
    pub note: Option<String>,
}

impl PlanItem {
    pub(crate) fn create(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            action: Action::Create,
            note: None,
        }
    }

    pub(crate) fn skip(name: impl Into<String>, note: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            action: Action::Skip,
            note: Some(note.into()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeriesPlan {
    pub sonarr_id: i32,
    pub item: PlanItem,
    /// The TMDB series it becomes, when known.
    pub tmdb_id: Option<i64>,
    /// Sonarr's episodes, monitored ones, and files: matched to TMDB's
    /// episodes when applied.
    pub episodes: usize,
    pub monitored_episodes: usize,
    pub files: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPlan {
    pub schema_version: Option<i64>,
    pub tags: Vec<PlanItem>,
    pub root_folders: Vec<PlanItem>,
    pub quality_definitions: Vec<PlanItem>,
    pub custom_formats: Vec<PlanItem>,
    pub quality_profiles: Vec<PlanItem>,
    pub series: Vec<SeriesPlan>,
    pub indexers: Vec<PlanItem>,
    pub download_clients: Vec<PlanItem>,
    pub connections: Vec<PlanItem>,
    pub delay_profiles: Vec<PlanItem>,
    pub release_profiles: Vec<PlanItem>,
    pub remote_path_mappings: Vec<PlanItem>,
    pub import_lists: Vec<PlanItem>,
    pub import_list_exclusions: Vec<PlanItem>,
    /// Sonarr's naming settings replacing ours (D42), when it has them.
    pub naming: Vec<PlanItem>,
    /// Sonarr tables with no counterpart yet, and their row counts.
    pub not_imported: Vec<(String, i64)>,
}

/// What Denkeeper already has, as the plan compares it.
#[derive(Debug, Clone, Default)]
pub struct Existing {
    pub tag_labels: BTreeSet<String>,
    pub root_folders: BTreeSet<String>,
    /// Each quality's definition title, by quality id.
    pub quality_titles: std::collections::BTreeMap<i32, String>,
    pub custom_formats: BTreeSet<String>,
    pub quality_profiles: BTreeSet<String>,
    pub series_tmdb_ids: BTreeSet<i64>,
    pub indexers: BTreeSet<String>,
    pub download_clients: BTreeSet<String>,
    pub connections: BTreeSet<String>,
    pub import_lists: BTreeSet<String>,
    /// TVDB ids excluded here (D46).
    pub excluded_tvdb_ids: BTreeSet<i32>,
    /// Tag labels (lowercase) a delay profile here already uses.
    pub delay_profile_tags: BTreeSet<String>,
    /// Each release profile's [`release_profile_key`].
    pub release_profiles: BTreeSet<String>,
    /// Each remote path mapping's host (lower case) and remote path.
    pub remote_path_mappings: BTreeSet<(String, String)>,
    /// The Sonarr mappings' local paths that exist here.
    pub mapped_local_folders: BTreeSet<String>,
}

/// What makes two release profiles the same for the import: the name,
/// any case; an unnamed one by its terms.
#[must_use]
pub fn release_profile_key(name: Option<&str>, required: &[String], ignored: &[String]) -> String {
    match name.map(str::trim).filter(|name| !name.is_empty()) {
        Some(name) => format!("name:{}", name.to_lowercase()),
        None => format!("terms:{required:?}{ignored:?}"),
    }
}

/// A Sonarr series' TMDB id, or why there is none.
pub type Resolved = Result<i64, String>;

/// Indexer implementations Denkeeper has (D23).
pub const INDEXERS: &[&str] = &["Newznab", "Torznab"];
/// Download client implementations Denkeeper has (D22, D80–D82).
pub const DOWNLOAD_CLIENTS: &[&str] = &[
    "Deluge",
    "Nzbget",
    "QBittorrent",
    "RTorrent",
    "Sabnzbd",
    "TorrentBlackhole",
    "Transmission",
    "UsenetBlackhole",
];
/// Import list implementations Denkeeper has (D45).
pub const IMPORT_LISTS: &[&str] = &["CustomImport", "PlexRssImport", "SonarrImport"];
/// Connection implementations Denkeeper has (D37, D83, D84).
pub const CONNECTIONS: &[&str] = &["Discord", "MediaBrowser", "Telegram", "Webhook"];

/// The plan for `data` against `existing`, with each series' TMDB id as
/// `resolved` found it (keyed by Sonarr's series id).
#[must_use]
pub fn plan_import(
    data: &SonarrData,
    existing: &Existing,
    resolved: &HashMap<i32, Resolved>,
) -> ImportPlan {
    let names = |list: &BTreeSet<String>, name: &str, what: &str| {
        if list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            PlanItem::skip(
                name,
                format!("a {what} with this name is already in Denkeeper"),
            )
        } else {
            PlanItem::create(name)
        }
    };
    let mut plan = ImportPlan {
        schema_version: data.schema_version,
        ..ImportPlan::default()
    };

    for tag in &data.tags {
        plan.tags
            .push(names(&existing.tag_labels, &tag.label, "tag"));
    }
    for path in &data.root_folders {
        plan.root_folders
            .push(if existing.root_folders.contains(path) {
                PlanItem::skip(path, "already a root folder")
            } else {
                PlanItem::create(path)
            });
    }
    // Only titles that differ: v4's sizes go into the imported profiles.
    for definition in &data.quality_definitions {
        match existing.quality_titles.get(&definition.quality_id) {
            Some(title) if *title == definition.title => {}
            Some(title) => plan.quality_definitions.push(PlanItem {
                name: definition.title.clone(),
                action: Action::Update,
                note: Some(format!("renamed from {title}")),
            }),
            None => plan.quality_definitions.push(PlanItem::skip(
                &definition.title,
                "a quality Denkeeper doesn't know",
            )),
        }
    }
    let replace = |list: &BTreeSet<String>, name: &str| {
        if list
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            PlanItem {
                name: name.to_owned(),
                action: Action::Update,
                note: Some("replaced with Sonarr's".to_owned()),
            }
        } else {
            PlanItem::create(name)
        }
    };
    for format in &data.custom_formats {
        let invalid = format
            .specifications
            .iter()
            .find_map(|specification| specification.to_specification().err());
        plan.custom_formats.push(match invalid {
            Some(reason) => {
                PlanItem::skip(&format.name, format!("a condition isn't valid: {reason}"))
            }
            None if format.specifications.is_empty() => {
                PlanItem::skip(&format.name, "it has no conditions")
            }
            None => replace(&existing.custom_formats, &format.name),
        });
    }
    for profile in &data.quality_profiles {
        plan.quality_profiles.push(
            match serde_json::from_value::<Vec<ProfileItem>>(profile.items.clone()) {
                Err(error) => PlanItem::skip(
                    &profile.name,
                    format!("its qualities can't be read: {error}"),
                ),
                Ok(_) => replace(&existing.quality_profiles, &profile.name),
            },
        );
    }
    for series in &data.series {
        plan.series
            .push(series_plan(data, existing, resolved, series));
    }
    for indexer in &data.indexers {
        plan.indexers.push(provider_plan(
            indexer,
            INDEXERS,
            &existing.indexers,
            "indexer",
        ));
    }
    for client in &data.download_clients {
        plan.download_clients.push(provider_plan(
            client,
            DOWNLOAD_CLIENTS,
            &existing.download_clients,
            "download client",
        ));
    }
    for connection in &data.connections {
        plan.connections.push(provider_plan(
            connection,
            CONNECTIONS,
            &existing.connections,
            "connection",
        ));
    }
    for list in &data.import_lists {
        let mut item = provider_plan(
            &list.provider,
            IMPORT_LISTS,
            &existing.import_lists,
            "import list",
        );
        let root = list.root_folder_path.trim_end_matches('/');
        let root_known = data
            .root_folders
            .iter()
            .chain(existing.root_folders.iter())
            .any(|folder| folder.trim_end_matches('/') == root);
        if item.action == Action::Create && !root_known {
            item = PlanItem::skip(
                &list.provider.name,
                format!("its root folder {} isn't one here", list.root_folder_path),
            );
        }
        plan.import_lists.push(item);
    }
    let mut excluded = existing.excluded_tvdb_ids.clone();
    for exclusion in &data.import_list_exclusions {
        let name = if exclusion.title.trim().is_empty() {
            format!("TVDB {}", exclusion.tvdb_id)
        } else {
            exclusion.title.clone()
        };
        let item = if exclusion.tvdb_id <= 0 {
            PlanItem::skip(name, "it has no TVDB id")
        } else if !excluded.insert(exclusion.tvdb_id) {
            PlanItem::skip(name, "Denkeeper already excludes it")
        } else {
            PlanItem::create(name)
        };
        plan.import_list_exclusions.push(item);
    }
    for profile in &data.delay_profiles {
        plan.delay_profiles
            .push(delay_profile_plan(data, existing, profile));
    }
    for profile in &data.release_profiles {
        plan.release_profiles
            .push(release_profile_plan(existing, profile));
    }
    if let Some(naming) = &data.naming {
        let failures = denkeeper_organizer::file_name_validation::config_failures(naming);
        plan.naming.push(match failures.first() {
            Some(found) => PlanItem::skip(
                "Naming settings",
                format!("{}: {}", found.property, found.failure.message),
            ),
            None => PlanItem {
                name: "Naming settings".to_owned(),
                action: Action::Update,
                note: None,
            },
        });
    }
    for mapping in &data.remote_path_mappings {
        plan.remote_path_mappings
            .push(remote_path_plan(existing, mapping));
    }
    plan.not_imported = data
        .not_imported
        .iter()
        .map(|(table, count)| ((*table).to_owned(), *count))
        .collect();
    plan
}

fn series_plan(
    data: &SonarrData,
    existing: &Existing,
    resolved: &HashMap<i32, Resolved>,
    series: &SonarrSeries,
) -> SeriesPlan {
    let episodes: Vec<_> = data
        .episodes
        .iter()
        .filter(|episode| episode.series_id == series.id)
        .collect();
    // Sonarr's title may carry the year already ("War of the Worlds (2019)").
    let name = match series.year {
        Some(year) if !series.title.ends_with(&format!("({year})")) => {
            format!("{} ({year})", series.title)
        }
        _ => series.title.clone(),
    };
    let tmdb_id = match resolved.get(&series.id) {
        Some(Ok(id)) => Some(*id),
        _ => None,
    };
    let item = match resolved.get(&series.id) {
        None => PlanItem::skip(&name, "its TMDB id wasn't looked up"),
        Some(Err(reason)) => PlanItem::skip(&name, reason.clone()),
        Some(Ok(id)) if existing.series_tmdb_ids.contains(id) => {
            PlanItem::skip(&name, "already in Denkeeper")
        }
        Some(Ok(_)) if series.path.is_empty() => PlanItem::skip(&name, "it has no folder"),
        Some(Ok(_)) => PlanItem::create(&name),
    };
    SeriesPlan {
        sonarr_id: series.id,
        item,
        tmdb_id,
        episodes: episodes.len(),
        monitored_episodes: episodes.iter().filter(|episode| episode.monitored).count(),
        files: data
            .episode_files
            .iter()
            .filter(|file| file.series_id == series.id)
            .count(),
    }
}

/// Sonarr's default updates ours; a tagged one is added unless a delay
/// profile here already has one of its tags (a tag belongs to one).
fn delay_profile_plan(
    data: &SonarrData,
    existing: &Existing,
    profile: &SonarrDelayProfile,
) -> PlanItem {
    if profile.id == 1 {
        return PlanItem {
            name: "Default".to_owned(),
            action: Action::Update,
            note: None,
        };
    }
    let labels: Vec<String> = profile
        .tags
        .iter()
        .filter_map(|id| data.tags.iter().find(|tag| tag.id == *id))
        .map(|tag| tag.label.clone())
        .collect();
    let name = format!("Tags: {}", labels.join(", "));
    if labels.is_empty() {
        return PlanItem::skip(name, "it has no tags");
    }
    if labels
        .iter()
        .any(|label| existing.delay_profile_tags.contains(&label.to_lowercase()))
    {
        return PlanItem::skip(name, "a delay profile here already uses one of its tags");
    }
    PlanItem::create(name)
}

/// The key [`Existing::remote_path_mappings`] holds.
#[must_use]
pub fn remote_path_key(host: &str, remote_path: &str) -> (String, String) {
    (
        host.trim().to_lowercase(),
        denkeeper_download::as_directory(remote_path),
    )
}

/// The local folder must exist here, as the API requires.
fn remote_path_plan(existing: &Existing, mapping: &SonarrRemotePathMapping) -> PlanItem {
    let name = format!("{} {}", mapping.host, mapping.remote_path);
    if mapping.host.trim().is_empty() || mapping.remote_path.trim().is_empty() {
        return PlanItem::skip(name, "it has no host or remote path");
    }
    if existing
        .remote_path_mappings
        .contains(&remote_path_key(&mapping.host, &mapping.remote_path))
    {
        return PlanItem::skip(name, "Denkeeper already maps it");
    }
    if !existing.mapped_local_folders.contains(&mapping.local_path) {
        return PlanItem::skip(
            name,
            format!("its local path {} doesn't exist here", mapping.local_path),
        );
    }
    PlanItem::create(name)
}

/// Upstream's own validation, and no twin here.
fn release_profile_plan(existing: &Existing, profile: &SonarrReleaseProfile) -> PlanItem {
    let name = profile
        .name
        .clone()
        .unwrap_or_else(|| format!("Release profile {}", profile.id));
    if profile.required.is_empty()
        && profile.ignored.is_empty()
        && !profile.air_date_restriction
        && !profile.allow_season_pack_without_all_episodes_aired
    {
        return PlanItem::skip(name, "it restricts nothing");
    }
    let key = release_profile_key(profile.name.as_deref(), &profile.required, &profile.ignored);
    if existing.release_profiles.contains(&key) {
        return PlanItem::skip(name, "Denkeeper already has it");
    }
    PlanItem::create(name)
}

pub(crate) fn provider_plan(
    provider: &SonarrProvider,
    supported: &[&str],
    existing: &BTreeSet<String>,
    what: &str,
) -> PlanItem {
    if !supported.contains(&provider.implementation.as_str()) {
        return PlanItem::skip(
            &provider.name,
            format!("Denkeeper has no {} {what} yet", provider.implementation),
        );
    }
    if existing
        .iter()
        .any(|name| name.eq_ignore_ascii_case(&provider.name))
    {
        return PlanItem::skip(
            &provider.name,
            format!("a {what} with this name is already in Denkeeper"),
        );
    }
    PlanItem::create(&provider.name)
}

impl ImportPlan {
    /// The plan as text: a line per section with its counts, then each
    /// skipped item and why (the command line's dry run).
    #[must_use]
    pub fn report(&self) -> String {
        let mut lines = Vec::new();
        if let Some(version) = self.schema_version {
            lines.push(format!("Sonarr database at migration {version}"));
        }
        let sections: [(&str, Vec<&PlanItem>); 15] = [
            ("Tags", self.tags.iter().collect()),
            ("Root folders", self.root_folders.iter().collect()),
            (
                "Quality definitions",
                self.quality_definitions.iter().collect(),
            ),
            ("Custom formats", self.custom_formats.iter().collect()),
            ("Quality profiles", self.quality_profiles.iter().collect()),
            (
                "Series",
                self.series.iter().map(|series| &series.item).collect(),
            ),
            ("Indexers", self.indexers.iter().collect()),
            ("Download clients", self.download_clients.iter().collect()),
            ("Connections", self.connections.iter().collect()),
            ("Delay profiles", self.delay_profiles.iter().collect()),
            ("Release profiles", self.release_profiles.iter().collect()),
            (
                "Remote path mappings",
                self.remote_path_mappings.iter().collect(),
            ),
            ("Naming settings", self.naming.iter().collect()),
            ("Import lists", self.import_lists.iter().collect()),
            (
                "Import list exclusions",
                self.import_list_exclusions.iter().collect(),
            ),
        ];
        for (title, items) in sections {
            let count = |action| items.iter().filter(|item| item.action == action).count();
            lines.push(format!(
                "{title}: {} to create, {} to update, {} skipped",
                count(Action::Create),
                count(Action::Update),
                count(Action::Skip)
            ));
            for item in items.iter().filter(|item| item.action == Action::Skip) {
                lines.push(format!(
                    "  skipped {}: {}",
                    item.name,
                    item.note.as_deref().unwrap_or("")
                ));
            }
        }
        let (episodes, monitored, files) = self
            .series
            .iter()
            .filter(|series| series.item.action == Action::Create)
            .fold((0, 0, 0), |(e, m, f), series| {
                (
                    e + series.episodes,
                    m + series.monitored_episodes,
                    f + series.files,
                )
            });
        lines.push(format!(
            "Episodes of those series: {episodes} ({monitored} monitored), {files} files; matched to TMDB's episodes when imported"
        ));
        for (table, count) in &self.not_imported {
            lines.push(format!("Not imported: {table} ({count})"));
        }
        lines.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sonarr_import::sonarr_model::read_sonarr;
    use crate::sonarr_import::sqlite_reader::SonarrDatabase;

    async fn fixture(extra: &str) -> Option<SonarrData> {
        let folder = tempfile::tempdir().unwrap();
        let path = crate::sonarr_import::test_fixture::sonarr_database(folder.path(), extra)?;
        let database = SonarrDatabase::open(&path, "sqlite3").await.unwrap();
        Some(read_sonarr(&database).await.unwrap())
    }

    fn resolved() -> HashMap<i32, Resolved> {
        HashMap::from([
            (1, Ok(2045)),
            (2, Err("TMDB has no series with TVDB id 81797".to_owned())),
        ])
    }

    #[tokio::test]
    async fn an_empty_denkeeper_gets_everything_supported() {
        let Some(data) = fixture(
            "INSERT INTO DownloadClients (Id, Enable, Name, Implementation, Settings, ConfigContract)
             VALUES (2, 1, 'uTorrent', 'UTorrent', '{}', 'UTorrentSettings');",
        )
        .await
        else {
            return;
        };
        let existing = Existing {
            quality_titles: [(1, "SDTV".to_owned()), (3, "WEBDL-1080p (old)".to_owned())].into(),
            ..Existing::default()
        };
        let plan = plan_import(&data, &existing, &resolved());
        let actions = |items: &[PlanItem]| items.iter().map(|item| item.action).collect::<Vec<_>>();
        assert_eq!(actions(&plan.tags), [Action::Create, Action::Create]);
        assert_eq!(
            actions(&plan.quality_definitions),
            [Action::Update],
            "only the title that differs"
        );
        assert_eq!(actions(&plan.custom_formats), [Action::Create]);
        assert_eq!(actions(&plan.quality_profiles), [Action::Create]);
        assert_eq!(plan.series[0].item.action, Action::Create);
        assert_eq!(plan.series[0].tmdb_id, Some(2045));
        assert_eq!(
            (
                plan.series[0].episodes,
                plan.series[0].monitored_episodes,
                plan.series[0].files
            ),
            (3, 2, 1)
        );
        assert_eq!(plan.series[1].item.action, Action::Skip);
        assert_eq!(
            plan.series[1].item.note.as_deref(),
            Some("TMDB has no series with TVDB id 81797")
        );
        assert_eq!(actions(&plan.indexers), [Action::Create]);
        assert_eq!(
            actions(&plan.download_clients),
            [Action::Create, Action::Skip]
        );
        assert_eq!(
            plan.download_clients[1].note.as_deref(),
            Some("Denkeeper has no UTorrent download client yet")
        );
        assert!(plan.not_imported.is_empty());
        assert_eq!(
            actions(&plan.delay_profiles),
            [Action::Skip, Action::Update],
            "an untagged extra can't come; the default updates ours"
        );

        let report = plan.report();
        assert!(
            report.contains("Series: 1 to create, 0 to update, 1 skipped"),
            "{report}"
        );
        assert!(
            report.contains("  skipped One Piece (1999): TMDB has no series"),
            "{report}"
        );
        assert!(
            report.contains("Episodes of those series: 3 (2 monitored), 1 files"),
            "{report}"
        );
        assert!(
            report.contains("Delay profiles: 0 to create, 1 to update, 1 skipped"),
            "{report}"
        );
    }

    #[tokio::test]
    async fn what_denkeeper_has_is_kept_or_replaced_so_imports_can_repeat() {
        let Some(data) = fixture("").await else {
            return;
        };
        let existing = Existing {
            tag_labels: ["Anime".to_owned()].into(),
            root_folders: ["/tv".to_owned()].into(),
            custom_formats: ["x265".to_owned()].into(),
            quality_profiles: ["hd-1080p".to_owned()].into(),
            series_tmdb_ids: [2045].into(),
            indexers: ["Jackett".to_owned()].into(),
            download_clients: ["Transmission".to_owned()].into(),
            ..Existing::default()
        };
        let plan = plan_import(&data, &existing, &resolved());
        assert_eq!(
            plan.tags[0].action,
            Action::Skip,
            "labels compare ignoring case"
        );
        assert_eq!(plan.tags[1].action, Action::Create);
        for items in [&plan.root_folders, &plan.indexers, &plan.download_clients] {
            assert!(
                items.iter().all(|item| item.action == Action::Skip),
                "{items:?}"
            );
        }
        for items in [&plan.custom_formats, &plan.quality_profiles] {
            assert!(
                items.iter().all(|item| item.action == Action::Update),
                "{items:?}"
            );
            assert_eq!(items[0].note.as_deref(), Some("replaced with Sonarr's"));
        }
        assert_eq!(
            plan.series[0].item.note.as_deref(),
            Some("already in Denkeeper")
        );
        assert_eq!(
            plan.quality_definitions[0].note.as_deref(),
            Some("a quality Denkeeper doesn't know"),
            "no definitions here"
        );
    }

    #[tokio::test]
    async fn invalid_formats_are_skipped_with_the_reason() {
        let Some(data) = fixture(
            r#"INSERT INTO CustomFormats (Id, Name, Specifications)
               VALUES (2, 'Broken', '[{"type":"ReleaseTitleSpecification","body":{"name":"bad","value":"("}}]'),
                      (3, 'Empty', '[]');"#,
        )
        .await
        else {
            return;
        };
        let plan = plan_import(&data, &Existing::default(), &resolved());
        assert_eq!(plan.custom_formats[1].action, Action::Skip);
        assert!(
            plan.custom_formats[1]
                .note
                .as_deref()
                .is_some_and(|note| note.starts_with("a condition isn't valid")),
            "{:?}",
            plan.custom_formats[1]
        );
        assert_eq!(
            plan.custom_formats[2].note.as_deref(),
            Some("it has no conditions")
        );
    }
}
