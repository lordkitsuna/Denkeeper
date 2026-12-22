//! The Lidarr import's plan (D177, 19l): what each item from Lidarr would
//! become in the music library, worked out before anything is written.
//! The rules are the Sonarr and Radarr imports' (D35, D176): settings
//! take Lidarr's values (formats and profiles of the same name are
//! replaced), tags are reused, what is already here is left alone, so an
//! import can run again.

use std::collections::{BTreeMap, BTreeSet};

use denkeeper_profiles::music_profiles::{MetadataItem, NONE_PROFILE_NAME};

use serde::Serialize;

use super::lidarr_model::{LidarrArtist, LidarrData, LidarrMetadataProfile, LidarrReleaseProfile};
use crate::radarr_import::radarr_model::RadarrAutoTag;
use crate::sonarr_import::import_plan::{
    Action, CONNECTIONS, DOWNLOAD_CLIENTS, INDEXERS, PlanItem, provider_plan, release_profile_key,
    remote_path_key,
};
use crate::sonarr_import::sonarr_model::{SonarrDelayProfile, SonarrRemotePathMapping};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LidarrPlan {
    pub schema_version: Option<i64>,
    pub tags: Vec<PlanItem>,
    pub root_folders: Vec<PlanItem>,
    pub quality_definitions: Vec<PlanItem>,
    pub custom_formats: Vec<PlanItem>,
    pub quality_profiles: Vec<PlanItem>,
    pub metadata_profiles: Vec<PlanItem>,
    pub delay_profiles: Vec<PlanItem>,
    pub release_profiles: Vec<PlanItem>,
    /// Lidarr's naming settings replacing the music's.
    pub naming: Vec<PlanItem>,
    pub artists: Vec<ArtistPlan>,
    pub exclusions: Vec<PlanItem>,
    pub indexers: Vec<PlanItem>,
    pub download_clients: Vec<PlanItem>,
    pub connections: Vec<PlanItem>,
    pub remote_path_mappings: Vec<PlanItem>,
    pub import_lists: Vec<PlanItem>,
    /// `Update` when the music has a consumer of that kind.
    pub metadata: Vec<PlanItem>,
    pub auto_tags: Vec<PlanItem>,
    /// Lidarr tables not imported, with their counts.
    pub not_imported: Vec<(String, i64)>,
}

/// What happens to one Lidarr artist.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArtistPlan {
    pub lidarr_id: i32,
    pub item: PlanItem,
    pub foreign_artist_id: String,
    /// Its track files in Lidarr.
    pub files: usize,
}

/// A quality definition's title and sizes.
pub type DefinitionValues = (String, Option<f64>, Option<f64>, Option<f64>);

/// What the music library already has, as the plan compares it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MusicExisting {
    pub tag_labels: BTreeSet<String>,
    /// Music root folders, cleaned.
    pub root_folders: BTreeSet<String>,
    /// The other libraries' root folders, cleaned.
    pub other_root_folders: BTreeSet<String>,
    /// By Lidarr's quality id.
    pub definitions: BTreeMap<i32, DefinitionValues>,
    pub custom_formats: BTreeSet<String>,
    pub quality_profiles: BTreeSet<String>,
    pub metadata_profiles: BTreeSet<String>,
    /// Lower-cased labels of the tags music delay profiles use.
    pub delay_profile_tags: BTreeSet<String>,
    /// `release_profile_key`s of the music release profiles.
    pub release_profiles: BTreeSet<String>,
    /// The artists' MusicBrainz ids.
    pub artist_foreign_ids: BTreeSet<String>,
    /// The artists' folders, cleaned.
    pub artist_paths: BTreeSet<String>,
    /// MusicBrainz ids excluded from the import lists.
    pub excluded_foreign_ids: BTreeSet<String>,
    /// The music's indexers, download clients and connections by name.
    pub indexers: BTreeSet<String>,
    pub download_clients: BTreeSet<String>,
    pub connections: BTreeSet<String>,
    /// Each remote path mapping's [`remote_path_key`] (shared by every
    /// library).
    pub remote_path_mappings: BTreeSet<(String, String)>,
    /// Lidarr's mappings' local folders that exist here.
    pub mapped_local_folders: BTreeSet<String>,
    /// The music's import lists by name.
    pub import_lists: BTreeSet<String>,
    /// The music's metadata consumers' implementations.
    pub metadata: BTreeSet<String>,
    /// The music's auto tagging rules by name.
    pub auto_tags: BTreeSet<String>,
}

/// The plan for `data` against `existing`.
#[must_use]
pub fn plan_lidarr_import(data: &LidarrData, existing: &MusicExisting) -> LidarrPlan {
    let mut plan = LidarrPlan {
        schema_version: data.schema_version,
        ..LidarrPlan::default()
    };
    let known = |list: &BTreeSet<String>, name: &str| {
        list.iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
    };
    for tag in &data.tags {
        plan.tags.push(if known(&existing.tag_labels, &tag.label) {
            PlanItem::skip(&tag.label, "a tag with this name is already in Denkeeper")
        } else {
            PlanItem::create(&tag.label)
        });
    }
    let mut planned = BTreeSet::new();
    for folder in &data.root_folders {
        let cleaned = crate::disk::clean_path(&folder.path);
        plan.root_folders
            .push(if existing.root_folders.contains(&cleaned) {
                PlanItem::skip(&cleaned, "already a music root folder")
            } else if existing.other_root_folders.contains(&cleaned) {
                PlanItem::skip(&cleaned, "a root folder of another library here")
            } else if !crate::disk::is_valid_path(&cleaned) {
                PlanItem::skip(&cleaned, "not a valid path")
            } else if !planned.insert(cleaned.clone()) {
                PlanItem::skip(&cleaned, "Lidarr has it twice")
            } else {
                PlanItem::create(&cleaned)
            });
    }
    for definition in &data.quality_definitions {
        let theirs = (
            definition.title.as_str(),
            definition.min_size,
            definition.max_size,
            definition.preferred_size,
        );
        match existing.definitions.get(&definition.quality_id) {
            Some((title, min, max, preferred))
                if (title.as_str(), *min, *max, *preferred) == theirs => {}
            Some(_) => plan.quality_definitions.push(PlanItem {
                name: definition.title.clone(),
                action: Action::Update,
                note: None,
            }),
            None => plan.quality_definitions.push(PlanItem::skip(
                &definition.title,
                "a quality Denkeeper doesn't know",
            )),
        }
    }
    let replace = |list: &BTreeSet<String>, name: &str| {
        if known(list, name) {
            PlanItem {
                name: name.to_owned(),
                action: Action::Update,
                note: Some("replaced with Lidarr's".to_owned()),
            }
        } else {
            PlanItem::create(name)
        }
    };
    for format in &data.custom_formats {
        let invalid = format.specifications.iter().find_map(|specification| {
            specification
                .to_specification_in(denkeeper_profiles::Library::Music)
                .err()
        });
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
        plan.quality_profiles.push(match &profile.items {
            Err(error) => PlanItem::skip(
                &profile.name,
                format!("its qualities can't be read: {error}"),
            ),
            Ok(_) if profile.name.trim().is_empty() => {
                PlanItem::skip(format!("Profile {}", profile.id), "it has no name")
            }
            Ok(_) => replace(&existing.quality_profiles, &profile.name),
        });
    }
    for profile in &data.metadata_profiles {
        plan.metadata_profiles
            .push(metadata_profile_plan(existing, profile, &replace));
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
        let failures = crate::api::music_naming_routes::failures(naming);
        // Lidarr runs with what it stored, even a format its rules refuse
        // now: it comes as it is, so files keep their names.
        plan.naming.push(PlanItem {
            name: "Naming settings".to_owned(),
            action: Action::Update,
            note: failures.first().map(|found| {
                format!(
                    "{}: {} (Lidarr's rule; saving the settings here asks for a fix)",
                    found.property_name, found.error_message
                )
            }),
        });
    }
    let mut seen = BTreeSet::new();
    let mut folders = existing.artist_paths.clone();
    for artist in &data.artists {
        plan.artists
            .push(artist_plan(data, existing, &mut seen, &mut folders, artist));
    }
    let mut excluded = existing.excluded_foreign_ids.clone();
    for exclusion in &data.exclusions {
        let name = if exclusion.name.trim().is_empty() {
            exclusion.foreign_id.clone()
        } else {
            exclusion.name.clone()
        };
        plan.exclusions
            .push(if excluded.insert(exclusion.foreign_id.clone()) {
                PlanItem::create(name)
            } else {
                PlanItem::skip(name, "Denkeeper already excludes it")
            });
    }
    plan_providers(data, existing, &mut plan);
    plan.not_imported = data
        .not_imported
        .iter()
        .map(|(table, count)| ((*table).to_owned(), *count))
        .collect();
    plan
}

/// Indexers, download clients and connections by name (Denkeeper's kinds
/// only), mappings, lists (their root folder must be one here or come),
/// metadata consumers (Lidarr's settings on the music's of that kind),
/// auto tagging rules.
fn plan_providers(data: &LidarrData, existing: &MusicExisting, plan: &mut LidarrPlan) {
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
    for mapping in &data.remote_path_mappings {
        plan.remote_path_mappings
            .push(remote_path_plan(existing, mapping));
    }
    let list_kinds: Vec<&str> = denkeeper_importlists::music_implementations()
        .iter()
        .map(|implementation| implementation.implementation)
        .collect();
    for list in &data.import_lists {
        let mut item = provider_plan(
            &list.provider,
            &list_kinds,
            &existing.import_lists,
            "import list",
        );
        let root = crate::disk::clean_path(&list.root_folder_path);
        let root_known = data
            .root_folders
            .iter()
            .map(|folder| crate::disk::clean_path(&folder.path))
            .chain(existing.root_folders.iter().cloned())
            .any(|folder| folder == root);
        if item.action == Action::Create && !root_known {
            item = PlanItem::skip(
                &list.provider.name,
                format!("its root folder {} isn't one here", list.root_folder_path),
            );
        }
        plan.import_lists.push(item);
    }
    let consumers: Vec<String> = crate::api::metadata_provider::music_implementations()
        .into_iter()
        .map(|(implementation, ..)| implementation.to_owned())
        .collect();
    for consumer in &data.metadata {
        plan.metadata.push(
            if !consumers
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&consumer.implementation))
            {
                PlanItem::skip(
                    &consumer.name,
                    format!("Denkeeper has no {} consumer", consumer.implementation),
                )
            } else if existing
                .metadata
                .iter()
                .any(|known| known.eq_ignore_ascii_case(&consumer.implementation))
            {
                PlanItem {
                    name: consumer.name.clone(),
                    action: Action::Update,
                    note: Some("Lidarr's settings".to_owned()),
                }
            } else {
                PlanItem::create(&consumer.name)
            },
        );
    }
    for rule in &data.auto_tags {
        plan.auto_tags.push(auto_tag_plan(existing, rule));
    }
}

fn remote_path_plan(existing: &MusicExisting, mapping: &SonarrRemotePathMapping) -> PlanItem {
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

/// Lidarr's validators (a name, conditions, each valid) and no music
/// rule of that name here.
fn auto_tag_plan(existing: &MusicExisting, rule: &RadarrAutoTag) -> PlanItem {
    let name = rule.name.trim();
    if name.is_empty() {
        return PlanItem::skip("Auto tagging rule", "it has no name");
    }
    if existing
        .auto_tags
        .iter()
        .any(|known| known.eq_ignore_ascii_case(name))
    {
        return PlanItem::skip(name, "a rule with this name is already in Denkeeper");
    }
    if rule.conditions.is_empty() {
        return PlanItem::skip(name, "it has no conditions");
    }
    let failure = rule.conditions.iter().find_map(|condition| {
        crate::auto_tagging::rules::StoredCondition {
            name: condition.name.clone(),
            implementation: condition.implementation.clone(),
            negate: condition.negate,
            required: condition.required,
            fields: condition.fields.clone(),
        }
        .failures(denkeeper_profiles::Library::Music)
        .into_iter()
        .next()
    });
    match failure {
        Some((property, message)) => PlanItem::skip(
            name,
            format!("a condition isn't valid: {property}: {message}"),
        ),
        None => PlanItem::create(name),
    }
}

/// An artist comes unless Denkeeper has it (by MusicBrainz id) or its
/// folder.
fn artist_plan(
    data: &LidarrData,
    existing: &MusicExisting,
    seen: &mut BTreeSet<String>,
    folders: &mut BTreeSet<String>,
    artist: &LidarrArtist,
) -> ArtistPlan {
    let name = if artist.name.trim().is_empty() {
        format!("Artist {}", artist.id)
    } else {
        artist.name.clone()
    };
    let path = crate::disk::clean_path(&artist.path);
    let foreign = artist.foreign_artist_id.trim();
    let item = if foreign.is_empty() {
        PlanItem::skip(&name, "Lidarr has no MusicBrainz id for it")
    } else if existing.artist_foreign_ids.contains(foreign) {
        PlanItem::skip(&name, "already in Denkeeper")
    } else if !seen.insert(foreign.to_owned()) {
        PlanItem::skip(&name, "Lidarr has it twice")
    } else if artist.path.trim().is_empty() || !crate::disk::is_valid_path(&path) {
        PlanItem::skip(&name, "it has no valid folder")
    } else if !folders.insert(path) {
        PlanItem::skip(&name, "another artist here has its folder")
    } else {
        PlanItem::create(&name)
    };
    let albums: Vec<i32> = data
        .albums
        .iter()
        .filter(|album| album.artist_metadata_id == artist.artist_metadata_id)
        .map(|album| album.id)
        .collect();
    ArtistPlan {
        lidarr_id: artist.id,
        item,
        foreign_artist_id: foreign.to_owned(),
        files: data
            .track_files
            .iter()
            .filter(|file| albums.contains(&file.album_id))
            .count(),
    }
}

/// Lidarr's `MetadataProfileValidator`s: a name, an allowed primary and
/// secondary type and release status. "None" is Lidarr's built-in
/// profile for artists without albums, which Denkeeper has as its own.
fn metadata_profile_plan(
    existing: &MusicExisting,
    profile: &LidarrMetadataProfile,
    replace: &impl Fn(&BTreeSet<String>, &str) -> PlanItem,
) -> PlanItem {
    let name = profile.name.trim();
    if name.is_empty() {
        return PlanItem::skip(format!("Metadata profile {}", profile.id), "it has no name");
    }
    let lists = [
        ("primary album types", &profile.primary_album_types),
        ("secondary album types", &profile.secondary_album_types),
        ("release statuses", &profile.release_statuses),
    ];
    for (what, list) in lists {
        if let Err(error) = list {
            return PlanItem::skip(name, format!("its {what} can't be read: {error}"));
        }
    }
    if name.eq_ignore_ascii_case(NONE_PROFILE_NAME) {
        return PlanItem::skip(name, "Lidarr's built-in profile; Denkeeper has its own");
    }
    let none_allowed = |list: &Result<Vec<_>, String>| {
        list.as_ref()
            .is_ok_and(|items: &Vec<MetadataItem>| !items.iter().any(|item| item.allowed))
    };
    if none_allowed(&profile.primary_album_types) {
        return PlanItem::skip(name, "it allows no primary album type");
    }
    if none_allowed(&profile.secondary_album_types) {
        return PlanItem::skip(name, "it allows no secondary album type");
    }
    if none_allowed(&profile.release_statuses) {
        return PlanItem::skip(name, "it allows no release status");
    }
    replace(&existing.metadata_profiles, name)
}

/// Lidarr's default updates the music's; a tagged one is added unless a
/// music delay profile here already has one of its tags.
fn delay_profile_plan(
    data: &LidarrData,
    existing: &MusicExisting,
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

/// Lidarr's validation (a term required or ignored), and no twin here.
fn release_profile_plan(existing: &MusicExisting, profile: &LidarrReleaseProfile) -> PlanItem {
    let name = format!("Release profile {}", profile.id);
    if profile.required.is_empty() && profile.ignored.is_empty() {
        return PlanItem::skip(name, "it restricts nothing");
    }
    if existing.release_profiles.contains(&release_profile_key(
        None,
        &profile.required,
        &profile.ignored,
    )) {
        return PlanItem::skip(name, "Denkeeper already has it");
    }
    PlanItem::create(name)
}

impl LidarrPlan {
    /// The plan as text: a line per section with its counts, then each
    /// skipped item and why.
    #[must_use]
    pub fn report(&self) -> String {
        let mut lines = Vec::new();
        if let Some(version) = self.schema_version {
            lines.push(format!("Lidarr database at migration {version}"));
        }
        let artists: Vec<PlanItem> = self
            .artists
            .iter()
            .map(|artist| artist.item.clone())
            .collect();
        let sections: [(&str, &[PlanItem]); 18] = [
            ("Tags", &self.tags),
            ("Root folders", &self.root_folders),
            ("Quality definitions", &self.quality_definitions),
            ("Custom formats", &self.custom_formats),
            ("Quality profiles", &self.quality_profiles),
            ("Metadata profiles", &self.metadata_profiles),
            ("Delay profiles", &self.delay_profiles),
            ("Release profiles", &self.release_profiles),
            ("Naming settings", &self.naming),
            ("Artists", &artists),
            ("Import list exclusions", &self.exclusions),
            ("Indexers", &self.indexers),
            ("Download clients", &self.download_clients),
            ("Connections", &self.connections),
            ("Remote path mappings", &self.remote_path_mappings),
            ("Import lists", &self.import_lists),
            ("Metadata", &self.metadata),
            ("Auto tagging rules", &self.auto_tags),
        ];
        for (title, items) in sections {
            let count = |action| items.iter().filter(|item| item.action == action).count();
            lines.push(format!(
                "{title}: {} to create, {} to update, {} skipped",
                count(Action::Create),
                count(Action::Update),
                count(Action::Skip)
            ));
            for item in items {
                match (item.action, &item.note) {
                    (Action::Skip, note) => lines.push(format!(
                        "  skipped {}: {}",
                        item.name,
                        note.as_deref().unwrap_or("")
                    )),
                    (Action::Update, Some(note)) if title == "Naming settings" => {
                        lines.push(format!("  note: {note}"));
                    }
                    _ => {}
                }
            }
        }
        let files: usize = self
            .artists
            .iter()
            .filter(|artist| artist.item.action == Action::Create)
            .map(|artist| artist.files)
            .sum();
        lines.push(format!(
            "Track files of those artists: {files}; linked to their tracks after each artist's refresh"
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
    use crate::lidarr_import::lidarr_model::read_lidarr;
    use crate::sonarr_import::sqlite_reader::SonarrDatabase;
    use denkeeper_profiles::music_profiles::MetadataItem;

    async fn fixture() -> Option<LidarrData> {
        let folder = tempfile::tempdir().unwrap();
        let path = crate::lidarr_import::test_fixture::lidarr_database(folder.path(), "")?;
        let database = SonarrDatabase::open(&path, "sqlite3").await.unwrap();
        Some(read_lidarr(&database).await.unwrap())
    }

    fn names(items: &[PlanItem]) -> Vec<(&str, Action)> {
        items
            .iter()
            .map(|item| (item.name.as_str(), item.action))
            .collect()
    }

    #[tokio::test]
    async fn lidarrs_settings_are_read_and_planned_into_the_music_library() {
        let Some(data) = fixture().await else {
            return;
        };
        assert_eq!(data.schema_version, Some(81));
        let folder = &data.root_folders[0];
        assert_eq!(
            (
                folder.path.as_str(),
                folder.name.as_str(),
                folder.default_monitor_option,
                folder.default_new_item_monitor_option,
                folder.default_tags.as_slice()
            ),
            ("/music/", "Music", "first", "new", [1].as_slice())
        );
        let default = data.delay_profiles.last().unwrap();
        assert_eq!(
            (
                default.id,
                default.preferred_protocol,
                default.usenet_delay,
                default.enable_torrent
            ),
            (1, "torrent", 45, true),
            "the default last, torrents first"
        );
        let tagged = &data.delay_profiles[0];
        assert_eq!(
            (
                tagged.preferred_protocol,
                tagged.enable_torrent,
                tagged.torrent_delay,
                tagged.minimum_custom_format_score
            ),
            ("usenet", false, 120, 50)
        );
        assert_eq!(
            data.metadata_profiles[1].release_statuses,
            Ok(vec![
                MetadataItem {
                    id: 0,
                    allowed: true
                },
                MetadataItem {
                    id: 1,
                    allowed: false
                }
            ])
        );
        assert_eq!(data.release_profiles[0].required, ["FLAC"]);
        let naming = data.naming.as_ref().unwrap();
        assert_eq!(
            (
                naming.rename_tracks,
                naming.colon_replacement,
                naming.artist_folder_format.as_str()
            ),
            (
                true,
                denkeeper_organizer::ColonReplacement::Dash,
                "{Artist Name}"
            )
        );
        assert!(data.not_imported.is_empty(), "{:?}", data.not_imported);

        let existing = MusicExisting {
            tag_labels: ["LOUD".to_owned()].into(),
            other_root_folders: ["/tv".to_owned()].into(),
            definitions: [
                (
                    0,
                    ("Unknown".to_owned(), Some(0.0), Some(350.0), Some(195.0)),
                ),
                (6, ("FLAC".to_owned(), Some(0.0), Some(1400.0), Some(895.0))),
            ]
            .into(),
            metadata_profiles: ["Standard".to_owned()].into(),
            release_profiles: [release_profile_key(
                None,
                &["FLAC".to_owned()],
                &["MP3".to_owned()],
            )]
            .into(),
            ..MusicExisting::default()
        };
        let plan = plan_lidarr_import(&data, &existing);
        assert_eq!(names(&plan.tags), [("loud", Action::Skip)]);
        assert_eq!(names(&plan.root_folders), [("/music", Action::Create)]);
        assert_eq!(
            names(&plan.quality_definitions),
            [("FLAC lossless", Action::Update)],
            "an unchanged one isn't listed"
        );
        assert_eq!(
            names(&plan.custom_formats),
            [("FLAC release", Action::Create), ("Broken", Action::Skip)]
        );
        assert_eq!(
            names(&plan.quality_profiles),
            [("Lossless", Action::Create), ("MP3 only", Action::Create)]
        );
        assert_eq!(
            names(&plan.metadata_profiles),
            [
                ("Standard", Action::Update),
                ("Albums only", Action::Create),
                ("None", Action::Skip),
                ("Nothing official", Action::Skip)
            ]
        );
        assert_eq!(
            names(&plan.delay_profiles),
            [("Tags: loud", Action::Create), ("Default", Action::Update)]
        );
        assert_eq!(
            names(&plan.release_profiles),
            [
                ("Release profile 1", Action::Skip),
                ("Release profile 2", Action::Create),
                ("Release profile 3", Action::Skip)
            ]
        );
        assert_eq!(names(&plan.naming), [("Naming settings", Action::Update)]);
        let report = plan.report();
        assert!(
            report.starts_with("Lidarr database at migration 81\n"),
            "{report}"
        );
        assert!(
            report.contains("  skipped Nothing official: it allows no release status"),
            "{report}"
        );
    }
}
