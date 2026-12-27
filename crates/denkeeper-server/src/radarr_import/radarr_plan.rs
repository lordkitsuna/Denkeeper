//! The Radarr import's plan (D176): what each item from Radarr would
//! become in the movies' library, worked out before anything is written.
//! The rules are the Sonarr import's (D35): settings take Radarr's values
//! (formats and profiles of the same name are replaced), tags are reused,
//! what is already here by name is left alone, so an import can run
//! again.

use std::collections::{BTreeMap, BTreeSet};

use serde::Serialize;

use super::radarr_model::{RadarrData, RadarrMovie, RadarrReleaseProfile};
use crate::upstream_import::plan_item::{
    Action, CONNECTIONS, DOWNLOAD_CLIENTS, INDEXERS, PlanItem, provider_plan, release_profile_key,
    remote_path_key,
};
use crate::upstream_import::upstream_model::{
    UpstreamAutoTag, UpstreamDelayProfile, UpstreamRemotePathMapping,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RadarrPlan {
    pub schema_version: Option<i64>,
    pub tags: Vec<PlanItem>,
    pub root_folders: Vec<PlanItem>,
    pub quality_definitions: Vec<PlanItem>,
    pub custom_formats: Vec<PlanItem>,
    pub quality_profiles: Vec<PlanItem>,
    pub delay_profiles: Vec<PlanItem>,
    pub release_profiles: Vec<PlanItem>,
    /// Radarr's naming settings replacing the movies' (D141).
    pub naming: Vec<PlanItem>,
    pub movies: Vec<MoviePlan>,
    /// Kept as the refresh keeps them, with Radarr's settings (D157).
    pub collections: Vec<PlanItem>,
    pub exclusions: Vec<PlanItem>,
    pub indexers: Vec<PlanItem>,
    pub download_clients: Vec<PlanItem>,
    pub connections: Vec<PlanItem>,
    pub remote_path_mappings: Vec<PlanItem>,
    pub import_lists: Vec<PlanItem>,
    /// Each of Radarr's consumers replaces the movies' of its kind.
    pub metadata: Vec<PlanItem>,
    pub auto_tags: Vec<PlanItem>,
    /// Radarr tables not imported (yet), and their row counts.
    pub not_imported: Vec<(String, i64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoviePlan {
    pub radarr_id: i32,
    pub item: PlanItem,
    pub tmdb_id: i32,
    /// Whether Radarr has a file for it, added with the movie.
    pub has_file: bool,
}

/// A quality definition's title and its minimum, maximum and preferred
/// sizes (MB per minute).
pub type DefinitionValues = (String, Option<f64>, Option<f64>, Option<f64>);

/// What the movies' library already has, as the plan compares it.
#[derive(Debug, Clone, Default)]
pub struct MovieExisting {
    pub tag_labels: BTreeSet<String>,
    /// The movies' root folders, cleaned.
    pub root_folders: BTreeSet<String>,
    /// The shows' root folders, cleaned: a folder holds one library.
    pub series_root_folders: BTreeSet<String>,
    /// Each movie quality's title and sizes, by quality id.
    pub definitions: BTreeMap<i32, DefinitionValues>,
    pub custom_formats: BTreeSet<String>,
    pub quality_profiles: BTreeSet<String>,
    /// Tag labels (lowercase) a movie delay profile already uses.
    pub delay_profile_tags: BTreeSet<String>,
    /// Each movie release profile's [`release_profile_key`].
    pub release_profiles: BTreeSet<String>,
    pub movie_tmdb_ids: BTreeSet<i32>,
    /// Every movie's folder, cleaned.
    pub movie_paths: BTreeSet<String>,
    pub collection_tmdb_ids: BTreeSet<i32>,
    pub excluded_tmdb_ids: BTreeSet<i32>,
    /// The movies' providers' names.
    pub indexers: BTreeSet<String>,
    pub download_clients: BTreeSet<String>,
    pub connections: BTreeSet<String>,
    /// Each remote path mapping's [`remote_path_key`] (shared by both
    /// libraries).
    pub remote_path_mappings: BTreeSet<(String, String)>,
    /// The Radarr mappings' local paths that exist here.
    pub mapped_local_folders: BTreeSet<String>,
    pub import_lists: BTreeSet<String>,
    /// The movies' metadata consumers' implementations.
    pub metadata: BTreeSet<String>,
    /// The movies' auto tagging rules' names.
    pub auto_tags: BTreeSet<String>,
}

/// The plan for `data` against `existing`.
#[must_use]
pub fn plan_radarr_import(data: &RadarrData, existing: &MovieExisting) -> RadarrPlan {
    let mut plan = RadarrPlan {
        schema_version: data.schema_version,
        ..RadarrPlan::default()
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
    for path in &data.root_folders {
        let cleaned = crate::disk::clean_path(path);
        plan.root_folders
            .push(if existing.root_folders.contains(&cleaned) {
                PlanItem::skip(&cleaned, "already a movie root folder")
            } else if existing.series_root_folders.contains(&cleaned) {
                PlanItem::skip(&cleaned, "a root folder of the shows' library here")
            } else if !crate::disk::is_valid_path(&cleaned) {
                PlanItem::skip(&cleaned, "not a valid path")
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
                note: Some("replaced with Radarr's".to_owned()),
            }
        } else {
            PlanItem::create(name)
        }
    };
    for format in &data.custom_formats {
        let invalid = format.specifications.iter().find_map(|specification| {
            specification
                .to_specification_in(denkeeper_profiles::Library::Movies)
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
    for profile in &data.delay_profiles {
        plan.delay_profiles
            .push(delay_profile_plan(data, existing, profile));
    }
    for profile in &data.release_profiles {
        plan.release_profiles
            .push(release_profile_plan(existing, profile));
    }
    if let Some(naming) = &data.naming {
        let failures = crate::api::movie_naming_routes::failures(naming);
        // Radarr runs with what it stored, even a format its rules refuse
        // now (they apply only when the settings are saved): it comes as
        // it is, so files keep their names, with the rule named.
        plan.naming.push(PlanItem {
            name: "Naming settings".to_owned(),
            action: Action::Update,
            note: failures.first().map(|found| {
                format!(
                    "{}: {} (Radarr's rule; saving the settings here asks for a fix)",
                    found.property_name, found.error_message
                )
            }),
        });
    }
    let mut seen = BTreeSet::new();
    let mut folders = existing.movie_paths.clone();
    for movie in &data.movies {
        plan.movies
            .push(movie_plan(data, existing, &mut seen, &mut folders, movie));
    }
    for collection in &data.collections {
        let name = if collection.title.trim().is_empty() {
            format!("Collection {}", collection.tmdb_id)
        } else {
            collection.title.clone()
        };
        plan.collections.push(
            if existing.collection_tmdb_ids.contains(&collection.tmdb_id) {
                PlanItem {
                    name,
                    action: Action::Update,
                    note: Some("Radarr's settings".to_owned()),
                }
            } else {
                PlanItem::create(name)
            },
        );
    }
    let mut excluded = existing.excluded_tmdb_ids.clone();
    for exclusion in &data.exclusions {
        let name = match (exclusion.title.trim(), exclusion.year) {
            ("", _) => format!("TMDB {}", exclusion.tmdb_id),
            (title, year) if year > 0 => format!("{title} ({year})"),
            (title, _) => title.to_owned(),
        };
        plan.exclusions.push(if exclusion.tmdb_id <= 0 {
            PlanItem::skip(name, "it has no TMDB id")
        } else if !excluded.insert(exclusion.tmdb_id) {
            PlanItem::skip(name, "Denkeeper already excludes it")
        } else {
            PlanItem::create(name)
        });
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
    for mapping in &data.remote_path_mappings {
        plan.remote_path_mappings
            .push(remote_path_plan(existing, mapping));
    }
    let list_kinds: Vec<&str> = denkeeper_importlists::movie_implementations()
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
            .map(|folder| crate::disk::clean_path(folder))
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
    let consumers: Vec<String> = crate::api::metadata_provider::movie_implementations()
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
                    note: Some("Radarr's settings".to_owned()),
                }
            } else {
                PlanItem::create(&consumer.name)
            },
        );
    }
    for rule in &data.auto_tags {
        plan.auto_tags.push(auto_tag_plan(existing, rule));
    }
    plan.not_imported = data
        .not_imported
        .iter()
        .map(|(table, count)| ((*table).to_owned(), *count))
        .collect();
    plan
}

/// A movie comes unless Denkeeper has it (by TMDB id) or its folder.
fn movie_plan(
    data: &RadarrData,
    existing: &MovieExisting,
    seen: &mut BTreeSet<i32>,
    folders: &mut BTreeSet<String>,
    movie: &RadarrMovie,
) -> MoviePlan {
    let name = match movie.year {
        Some(year) if !movie.title.ends_with(&format!("({year})")) => {
            format!("{} ({year})", movie.title)
        }
        _ => movie.title.clone(),
    };
    let path = crate::disk::clean_path(&movie.path);
    let item = if movie.tmdb_id <= 0 {
        PlanItem::skip(&name, "Radarr has no TMDB id for it")
    } else if existing.movie_tmdb_ids.contains(&movie.tmdb_id) {
        PlanItem::skip(&name, "already in Denkeeper")
    } else if !seen.insert(movie.tmdb_id) {
        PlanItem::skip(&name, "Radarr has it twice")
    } else if movie.path.trim().is_empty() || !crate::disk::is_valid_path(&path) {
        PlanItem::skip(&name, "it has no valid folder")
    } else if !folders.insert(path) {
        PlanItem::skip(&name, "another movie here has its folder")
    } else {
        PlanItem::create(&name)
    };
    MoviePlan {
        radarr_id: movie.id,
        item,
        tmdb_id: movie.tmdb_id,
        has_file: data
            .movie_files
            .iter()
            .any(|file| file.movie_id == movie.id),
    }
}

/// Radarr's validators (a name, conditions, each valid) and no rule of
/// that name here.
fn auto_tag_plan(existing: &MovieExisting, rule: &UpstreamAutoTag) -> PlanItem {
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
        .failures(denkeeper_profiles::Library::Movies)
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

/// The local folder must exist here, as the API requires; a mapping
/// the shows' import brought is there already.
fn remote_path_plan(existing: &MovieExisting, mapping: &UpstreamRemotePathMapping) -> PlanItem {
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

/// Radarr's default updates the movies'; a tagged one is added unless a
/// movie delay profile here already has one of its tags.
fn delay_profile_plan(
    data: &RadarrData,
    existing: &MovieExisting,
    profile: &UpstreamDelayProfile,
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

/// Radarr's own validation (a term required or ignored), and no twin
/// here. One naming an indexer comes with 17j3's indexers; until then it
/// applies to any.
fn release_profile_plan(existing: &MovieExisting, profile: &RadarrReleaseProfile) -> PlanItem {
    let name = profile
        .name
        .clone()
        .unwrap_or_else(|| format!("Release profile {}", profile.id));
    if profile.required.is_empty() && profile.ignored.is_empty() {
        return PlanItem::skip(name, "it restricts nothing");
    }
    let key = release_profile_key(profile.name.as_deref(), &profile.required, &profile.ignored);
    if existing.release_profiles.contains(&key) {
        return PlanItem::skip(name, "Denkeeper already has it");
    }
    PlanItem::create(name)
}

impl RadarrPlan {
    /// The plan as text: a line per section with its counts, then each
    /// skipped item and why.
    #[must_use]
    pub fn report(&self) -> String {
        let mut lines = Vec::new();
        if let Some(version) = self.schema_version {
            lines.push(format!("Radarr database at migration {version}"));
        }
        let movies: Vec<PlanItem> = self.movies.iter().map(|movie| movie.item.clone()).collect();
        let sections: [(&str, &[PlanItem]); 18] = [
            ("Tags", &self.tags),
            ("Root folders", &self.root_folders),
            ("Quality definitions", &self.quality_definitions),
            ("Custom formats", &self.custom_formats),
            ("Quality profiles", &self.quality_profiles),
            ("Delay profiles", &self.delay_profiles),
            ("Release profiles", &self.release_profiles),
            ("Naming settings", &self.naming),
            ("Movies", &movies),
            ("Collections", &self.collections),
            ("Import list exclusions", &self.exclusions),
            ("Indexers", &self.indexers),
            ("Download clients", &self.download_clients),
            ("Connections", &self.connections),
            ("Remote path mappings", &self.remote_path_mappings),
            ("Import lists", &self.import_lists),
            ("Metadata", &self.metadata),
            ("Auto tagging", &self.auto_tags),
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
        let files = self
            .movies
            .iter()
            .filter(|movie| movie.item.action == Action::Create && movie.has_file)
            .count();
        lines.push(format!(
            "Files of those movies: {files}; added with their movies"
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
    use crate::radarr_import::radarr_model::read_radarr;
    use crate::upstream_import::sqlite_reader::UpstreamDatabase;

    async fn fixture() -> Option<RadarrData> {
        let folder = tempfile::tempdir().unwrap();
        let path = crate::radarr_import::test_fixture::radarr_database(folder.path(), "")?;
        let database = UpstreamDatabase::open(&path, "sqlite3").await.unwrap();
        Some(read_radarr(&database).await.unwrap())
    }

    #[tokio::test]
    async fn radarrs_settings_are_planned_into_the_movies_library() {
        let Some(data) = fixture().await else {
            return;
        };
        assert_eq!(data.schema_version, Some(236));
        assert_eq!(
            data.naming.as_ref().map(|naming| (
                naming.rename_movies,
                naming.standard_movie_format.as_str(),
                naming.colon_replacement
            )),
            Some((
                true,
                "{Movie CleanTitle}",
                denkeeper_organizer::ColonReplacement::Dash
            ))
        );
        let existing = MovieExisting {
            tag_labels: ["Kids".to_owned()].into(),
            series_root_folders: ["/tv".to_owned()].into(),
            definitions: [
                (
                    0,
                    ("Unknown".to_owned(), Some(0.0), Some(100.0), Some(95.0)),
                ),
                (
                    7,
                    (
                        "Bluray-1080p".to_owned(),
                        Some(50.4),
                        Some(400.0),
                        Some(390.0),
                    ),
                ),
            ]
            .into(),
            quality_profiles: ["hd-1080p".to_owned()].into(),
            ..MovieExisting::default()
        };
        let plan = plan_radarr_import(&data, &existing);
        let actions = |items: &[PlanItem]| items.iter().map(|item| item.action).collect::<Vec<_>>();
        assert_eq!(actions(&plan.tags), [Action::Skip], "labels any case");
        assert_eq!(plan.root_folders[0].name, "/movies", "cleaned");
        assert_eq!(actions(&plan.root_folders), [Action::Create]);
        assert_eq!(
            actions(&plan.quality_definitions),
            [Action::Update],
            "only the one that differs"
        );
        assert_eq!(
            actions(&plan.custom_formats),
            [Action::Create, Action::Skip]
        );
        assert_eq!(
            actions(&plan.quality_profiles),
            [Action::Update, Action::Create]
        );
        assert_eq!(
            actions(&plan.delay_profiles),
            [Action::Create, Action::Update],
            "in Radarr's order, the default last"
        );
        assert_eq!(actions(&plan.release_profiles), [Action::Create]);
        assert_eq!(actions(&plan.naming), [Action::Update]);
        assert!(
            plan.naming[0]
                .note
                .as_deref()
                .is_some_and(|note| note.starts_with("StandardMovieFormat: Must contain")),
            "{:?}",
            plan.naming
        );
        assert_eq!(plan.not_imported, []);
        assert_eq!(actions(&plan.import_lists), [Action::Create, Action::Skip]);
        assert_eq!(
            plan.import_lists[1].note.as_deref(),
            Some("its root folder /elsewhere/ isn't one here")
        );
        assert_eq!(actions(&plan.metadata), [Action::Create, Action::Skip]);
        assert_eq!(actions(&plan.auto_tags), [Action::Create, Action::Skip]);
        assert_eq!(
            plan.auto_tags[1].note.as_deref(),
            Some("it has no conditions")
        );
        assert_eq!(
            (
                plan.movies[0].item.name.as_str(),
                plan.movies[0].item.action,
                plan.movies[0].tmdb_id,
                plan.movies[0].has_file
            ),
            ("Possible Heist (2021)", Action::Create, 910_001, true)
        );
        assert_eq!(actions(&plan.collections), [Action::Create]);
        assert_eq!(plan.exclusions[0].name, "The Matrix (1999)");
        assert_eq!(actions(&plan.exclusions), [Action::Create, Action::Skip]);
        assert_eq!(actions(&plan.indexers), [Action::Skip, Action::Create]);
        assert_eq!(
            plan.indexers[0].note.as_deref(),
            Some("Denkeeper has no PassThePopcorn indexer yet")
        );
        assert_eq!(actions(&plan.download_clients), [Action::Create]);
        assert_eq!(actions(&plan.connections), [Action::Create]);
        assert_eq!(
            plan.remote_path_mappings[0].note.as_deref(),
            Some("its local path /nowhere-here/downloads/ doesn't exist here")
        );
        let report = plan.report();
        for line in [
            "Radarr database at migration 236",
            "Custom formats: 1 to create, 0 to update, 1 skipped",
            "  skipped Broken: a condition isn't valid",
            "Quality profiles: 1 to create, 1 to update, 0 skipped",
            "  note: StandardMovieFormat: Must contain",
            "Movies: 1 to create, 0 to update, 0 skipped",
            "Files of those movies: 1; added with their movies",
            "  skipped TMDB 0: it has no TMDB id",
        ] {
            assert!(report.contains(line), "{line}\n{report}");
        }
    }

    #[tokio::test]
    async fn movies_here_or_in_a_folder_here_are_left_alone() {
        let Some(mut data) = fixture().await else {
            return;
        };
        let mut twin = data.movies[0].clone();
        twin.id = 2;
        data.movies.push(twin);
        let mut other = data.movies[0].clone();
        (other.id, other.tmdb_id) = (3, 910_002);
        data.movies.push(other);
        let plan = plan_radarr_import(&data, &MovieExisting::default());
        let notes: Vec<_> = plan
            .movies
            .iter()
            .map(|movie| (movie.item.action, movie.item.note.as_deref()))
            .collect();
        assert_eq!(
            notes,
            [
                (Action::Create, None),
                (Action::Skip, Some("Radarr has it twice")),
                (Action::Skip, Some("another movie here has its folder")),
            ]
        );
        let existing = MovieExisting {
            movie_tmdb_ids: [910_001].into(),
            collection_tmdb_ids: [910_100].into(),
            ..MovieExisting::default()
        };
        let plan = plan_radarr_import(&data, &existing);
        assert_eq!(
            plan.movies[0].item.note.as_deref(),
            Some("already in Denkeeper")
        );
        assert_eq!(plan.collections[0].action, Action::Update);
    }

    #[tokio::test]
    async fn a_shows_root_folder_and_an_existing_one_are_left_alone() {
        let Some(mut data) = fixture().await else {
            return;
        };
        data.root_folders = vec!["/tv/".to_owned(), "/movies".to_owned()];
        let existing = MovieExisting {
            root_folders: ["/movies".to_owned()].into(),
            series_root_folders: ["/tv".to_owned()].into(),
            ..MovieExisting::default()
        };
        let plan = plan_radarr_import(&data, &existing);
        let notes: Vec<_> = plan
            .root_folders
            .iter()
            .map(|item| (item.action, item.note.as_deref()))
            .collect();
        assert_eq!(
            notes,
            [
                (
                    Action::Skip,
                    Some("a root folder of the shows' library here")
                ),
                (Action::Skip, Some("already a movie root folder")),
            ]
        );
    }
}
