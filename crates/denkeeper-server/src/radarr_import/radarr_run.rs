//! One Radarr import, start to finish (D176): the dry run, and unless
//! only that was asked for, the settings in the movies' library. Each
//! item is written on its own; one that fails is reported and the rest
//! go on, so a re-run picks up where a failure stopped. The command line
//! and the `ImportRadarr` command both run this; the command stages the
//! movies for the background job instead (D194).

use std::collections::HashMap;
use std::path::Path;

use denkeeper_db::library;
use denkeeper_db::movies::{self, MovieQualityDefinitionInput, MovieQualityProfileInput};
use denkeeper_db::profiles::{self, SaveFormatError};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::movie_profiles::{MovieProfileItem, validate_movie_profile};

use super::radarr_library::{apply_movie_exclusions, apply_movie_library, stage_movie_library};
use super::radarr_model::{RadarrData, RadarrQualityProfile, read_radarr};
use super::radarr_plan::{MovieExisting, RadarrPlan, plan_radarr_import};
use super::radarr_providers::{apply_movie_lists_and_rules, apply_movie_providers};
use crate::import_job::import_progress::ImportProgress;
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::{Action, release_profile_key, remote_path_key};
use crate::sonarr_import::sonarr_model::SonarrCustomFormat;
use crate::sonarr_import::sqlite_reader::{Program, SonarrDatabase};

/// What an import found and did.
#[derive(Debug, Clone)]
pub struct RadarrReport {
    pub plan: RadarrPlan,
    /// `None` for a dry run.
    pub log: Option<ImportLog>,
    /// Movies and collections staged for the background job (D194).
    pub staged: usize,
}

impl RadarrReport {
    /// The plan's report, then what was done, as text.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = self.plan.report();
        match &self.log {
            None => text.push_str("\n\nDry run: nothing was written."),
            Some(log) => {
                text.push_str("\n\nDone:\n");
                for line in &log.lines {
                    text.push_str(line);
                    text.push('\n');
                }
                if self.staged > 0 {
                    text.push_str(&format!(
                        "{} movies and collections to add from TMDB: they're being added in the background, a few at a time.\n",
                        self.staged
                    ));
                }
                text.push_str(&match log.failures {
                    0 => "Imported.".to_owned(),
                    n => format!(
                        "Imported, but {n} item(s) failed; fix them and run the import again."
                    ),
                });
            }
        }
        text
    }
}

/// Radarr's ids to Denkeeper's, for what later steps refer to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RadarrIds {
    pub tags: HashMap<i32, i32>,
    pub custom_formats: HashMap<i32, i32>,
    pub quality_profiles: HashMap<i32, i32>,
}

/// Reads `radarr_db` with `sqlite_command`, plans, and applies the plan
/// unless `dry_run_only`: the settings, then the library (movies come
/// from TMDB, so they need `tmdb`).
pub async fn run_radarr_import(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    radarr_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
) -> Result<RadarrReport, ImportError> {
    run_radarr_import_with(
        pool,
        tmdb,
        radarr_db,
        sqlite_command,
        dry_run_only,
        &ImportProgress::untracked(),
    )
    .await
}

/// [`run_radarr_import`], reporting to `progress`. With a tracked run,
/// the movies and collections are staged in it for the background job
/// instead of added (D194); the caller queues the job.
pub async fn run_radarr_import_with(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    radarr_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
    progress: &ImportProgress,
) -> Result<RadarrReport, ImportError> {
    let database = SonarrDatabase::open(radarr_db, sqlite_command).await?;
    database.expect_program(Program::Radarr).await?;
    let data = read_radarr(&database).await?;
    progress
        .stage("planning", "Comparing with what Denkeeper has")
        .await;
    let mut existing = movie_existing(pool).await?;
    let local_paths: Vec<String> = data
        .remote_path_mappings
        .iter()
        .map(|mapping| mapping.local_path.clone())
        .collect();
    existing.mapped_local_folders = tokio::task::spawn_blocking(move || {
        local_paths
            .into_iter()
            .filter(|path| {
                crate::disk::is_valid_path(path)
                    && crate::disk::folder_exists(&crate::disk::clean_path(path))
            })
            .collect()
    })
    .await
    .unwrap_or_default();
    let plan = plan_radarr_import(&data, &existing);
    if dry_run_only {
        return Ok(RadarrReport {
            plan,
            log: None,
            staged: 0,
        });
    }
    progress
        .stage(
            "settings",
            "Settings, profiles, indexers, download clients, connections and lists",
        )
        .await;
    let mut log = ImportLog::default();
    let ids = apply_movie_settings(pool, &data, &plan, &mut log).await?;
    let indexer_ids = apply_movie_providers(pool, &data, &plan, &ids, &mut log).await?;
    apply_release_profiles(pool, &data, &plan, &ids, &indexer_ids, &mut log).await;
    apply_movie_lists_and_rules(pool, &data, &plan, &ids, &mut log).await?;
    let mut staged = 0;
    match progress.run_id() {
        None => apply_movie_library(pool, tmdb, &data, &plan, &ids, &mut log).await?,
        Some(run_id) => {
            let items =
                stage_movie_library(pool, tmdb.is_some(), &data, &plan, &ids, &mut log).await?;
            let items: Vec<(String, serde_json::Value)> = items
                .iter()
                .map(|item| (item.title(), serde_json::to_value(item).unwrap_or_default()))
                .collect();
            denkeeper_db::imports::stage_items(pool, run_id, &items).await?;
            staged = items.len();
            apply_movie_exclusions(pool, &data, &plan, &mut log).await?;
        }
    }
    tracing::info!(failures = log.failures, staged, "Radarr import finished");
    Ok(RadarrReport {
        plan,
        log: Some(log),
        staged,
    })
}

/// What the movies' library already has, as the plan compares it.
pub async fn movie_existing(pool: &PgPool) -> Result<MovieExisting, denkeeper_db::sqlx::Error> {
    let tags = library::tags(pool).await?;
    let used: Vec<i32> = movies::movie_delay_profiles(pool)
        .await?
        .into_iter()
        .flat_map(|profile| profile.tags)
        .collect();
    Ok(MovieExisting {
        tag_labels: tags.iter().map(|tag| tag.label.clone()).collect(),
        root_folders: library::movie_root_folders(pool)
            .await?
            .into_iter()
            .map(|folder| crate::disk::clean_path(&folder.path))
            .collect(),
        series_root_folders: library::root_folders(pool)
            .await?
            .into_iter()
            .map(|folder| crate::disk::clean_path(&folder.path))
            .collect(),
        definitions: movies::movie_quality_definitions(pool)
            .await?
            .into_iter()
            .map(|row| {
                (
                    row.quality,
                    (row.title, row.min_size, row.max_size, row.preferred_size),
                )
            })
            .collect(),
        custom_formats: profiles::formats_in(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|format| format.name)
            .collect(),
        quality_profiles: movies::movie_quality_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| profile.name)
            .collect(),
        delay_profile_tags: tags
            .iter()
            .filter(|tag| used.contains(&tag.id))
            .map(|tag| tag.label.to_lowercase())
            .collect(),
        release_profiles: movies::movie_release_profiles(pool)
            .await?
            .iter()
            .map(|profile| {
                release_profile_key(profile.name.as_deref(), &profile.required, &profile.ignored)
            })
            .collect(),
        movie_tmdb_ids: movies::movies(pool)
            .await?
            .iter()
            .map(|movie| movie.tmdb_id)
            .collect(),
        movie_paths: library::movie_paths(pool)
            .await?
            .iter()
            .map(|path| crate::disk::clean_path(path))
            .collect(),
        collection_tmdb_ids: movies::movie_collections(pool, None)
            .await?
            .iter()
            .map(|collection| collection.tmdb_id)
            .collect(),
        excluded_tmdb_ids: movies::movie_exclusions(pool)
            .await?
            .iter()
            .map(|exclusion| exclusion.tmdb_id)
            .collect(),
        indexers: denkeeper_db::indexers::indexers(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        download_clients: denkeeper_db::downloads::download_clients(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        connections: denkeeper_db::connections::connections(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        remote_path_mappings: denkeeper_db::downloads::remote_path_mappings(pool)
            .await?
            .iter()
            .map(|row| remote_path_key(&row.host, &row.remote_path))
            .collect(),
        mapped_local_folders: std::collections::BTreeSet::new(),
        import_lists: movies::movie_import_lists(pool)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        metadata: denkeeper_db::metadata::metadata_consumers(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|row| row.definition.implementation)
            .collect(),
        auto_tags: library::auto_tags_in(pool, Library::Movies)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect(),
    })
}

/// Writes the settings the plan creates or updates: tags, root folders,
/// quality definitions, custom formats, quality profiles, naming and
/// delay profiles.
pub async fn apply_movie_settings(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    log: &mut ImportLog,
) -> Result<RadarrIds, ImportError> {
    let mut ids = RadarrIds::default();

    // Tags are shared by both libraries: every Radarr tag maps to one.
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

    for item in plan
        .root_folders
        .iter()
        .filter(|item| item.action == Action::Create)
    {
        match library::insert_movie_root_folder(pool, &item.name).await {
            Ok(_) => log.done(format!("Movie root folder {} added", item.name)),
            Err(library::AddRootFolderError::Exists(_)) => {}
            Err(library::AddRootFolderError::Database(error)) => return Err(error.into()),
        }
    }

    let definitions = movies::movie_quality_definitions(pool).await?;
    let changed: Vec<MovieQualityDefinitionInput> = data
        .quality_definitions
        .iter()
        .filter_map(|radarr| {
            let ours = definitions
                .iter()
                .find(|row| row.quality == radarr.quality_id)?;
            let title = if radarr.title.trim().is_empty() {
                ours.title.clone()
            } else {
                radarr.title.clone()
            };
            ((
                title.as_str(),
                radarr.min_size,
                radarr.max_size,
                radarr.preferred_size,
            ) != (
                ours.title.as_str(),
                ours.min_size,
                ours.max_size,
                ours.preferred_size,
            ))
                .then_some(MovieQualityDefinitionInput {
                    id: ours.id,
                    title,
                    min_size: radarr.min_size,
                    max_size: radarr.max_size,
                    preferred_size: radarr.preferred_size,
                })
        })
        .collect();
    if !changed.is_empty() {
        match movies::update_movie_quality_definitions(pool, &changed).await {
            Ok(count) => log.done(format!("Movie quality definitions: {count} updated")),
            Err(error) => log.failed(format!("movie quality definitions: {error}")),
        }
    }

    let existing_formats = profiles::formats_in(pool, Library::Movies).await?;
    for (format, item) in data.custom_formats.iter().zip(&plan.custom_formats) {
        let existing = existing_formats
            .iter()
            .find(|ours| ours.name.eq_ignore_ascii_case(&format.name))
            .map(|ours| ours.id);
        if item.action == Action::Skip {
            // A twin here still takes the profiles' scores.
            if let Some(id) = existing {
                ids.custom_formats.insert(format.id, id);
            }
            continue;
        }
        match save_format(pool, format, existing).await {
            Ok(id) => {
                ids.custom_formats.insert(format.id, id);
                log.done(format!(
                    "Movie custom format {} {}",
                    format.name,
                    if existing.is_some() {
                        "replaced"
                    } else {
                        "created"
                    }
                ));
            }
            Err(reason) => log.failed(format!("movie custom format {}: {reason}", format.name)),
        }
    }

    let existing_profiles = movies::movie_quality_profiles(pool).await?;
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
                    "Movie quality profile {} {}",
                    profile.name,
                    if existing.is_some() {
                        "replaced"
                    } else {
                        "created"
                    }
                ));
            }
            Err(reason) => log.failed(format!("movie quality profile {}: {reason}", profile.name)),
        }
    }

    if let (Some(naming), Some(item)) = (&data.naming, plan.naming.first())
        && item.action == Action::Update
    {
        match movies::save_movie_naming_config(pool, naming).await {
            Ok(()) => log.done("Movie naming settings updated".to_owned()),
            Err(error) => log.failed(format!("movie naming settings: {error}")),
        }
    }

    apply_delay_profiles(pool, data, plan, &ids, log).await;
    Ok(ids)
}

/// Delay profiles in Radarr's order: added ones go after the movies' own.
async fn apply_delay_profiles(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    log: &mut ImportLog,
) {
    for (profile, item) in data.delay_profiles.iter().zip(&plan.delay_profiles) {
        if item.action == Action::Skip {
            continue;
        }
        let default = profile.id == 1;
        let mut tags: Vec<i32> = profile
            .tags
            .iter()
            .filter_map(|tag| ids.tags.get(tag).copied())
            .collect();
        tags.sort_unstable();
        tags.dedup();
        let ours = profiles::DelayProfile {
            id: if default {
                profiles::DEFAULT_DELAY_PROFILE
            } else {
                0
            },
            // Radarr requires one; a row with neither keeps usenet on.
            enable_usenet: profile.enable_usenet || !profile.enable_torrent,
            enable_torrent: profile.enable_torrent,
            preferred_protocol: profile.preferred_protocol.to_owned(),
            usenet_delay: profile.usenet_delay,
            torrent_delay: profile.torrent_delay,
            order: 0,
            bypass_if_highest_quality: profile.bypass_if_highest_quality,
            bypass_if_above_custom_format_score: profile.bypass_if_above_custom_format_score,
            minimum_custom_format_score: profile.minimum_custom_format_score,
            tags: if default { Vec::new() } else { tags },
        };
        let saved = if default {
            movies::update_movie_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        } else {
            movies::insert_movie_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        };
        match saved {
            Ok(()) => log.done(format!(
                "Movie delay profile {} {}",
                item.name,
                if default { "updated" } else { "created" }
            )),
            Err(error) => log.failed(format!("movie delay profile {}: {error}", item.name)),
        }
    }
}

/// After the indexers: one limited to an indexer that didn't come is
/// added disabled, rather than applying to every indexer (as the Sonarr
/// import does).
async fn apply_release_profiles(
    pool: &PgPool,
    data: &RadarrData,
    plan: &RadarrPlan,
    ids: &RadarrIds,
    indexer_ids: &HashMap<i32, i32>,
    log: &mut ImportLog,
) {
    for (profile, item) in data.release_profiles.iter().zip(&plan.release_profiles) {
        if item.action != Action::Create {
            continue;
        }
        let mut tags: Vec<i32> = profile
            .tags
            .iter()
            .filter_map(|tag| ids.tags.get(tag).copied())
            .collect();
        tags.sort_unstable();
        tags.dedup();
        // `Some(0)` is any indexer; `None` one that didn't come.
        let indexer = if profile.indexer_id > 0 {
            indexer_ids.get(&profile.indexer_id).copied()
        } else {
            Some(0)
        };
        let ours = movies::MovieReleaseProfile {
            id: 0,
            name: profile.name.clone(),
            enabled: profile.enabled && indexer.is_some(),
            required: profile.required.clone(),
            ignored: profile.ignored.clone(),
            indexer_id: indexer.unwrap_or(0),
            tags,
        };
        if profile.enabled && indexer.is_none() {
            log.done(format!(
                "Movie release profile {}: its indexer didn't come; added disabled",
                item.name
            ));
        }
        match movies::insert_movie_release_profile(pool, &ours).await {
            Ok(_) => log.done(format!("Movie release profile {} created", item.name)),
            Err(error) => log.failed(format!("movie release profile {}: {error}", item.name)),
        }
    }
}

async fn save_format(
    pool: &PgPool,
    format: &SonarrCustomFormat,
    existing: Option<i32>,
) -> Result<i32, String> {
    let specifications = format
        .specifications
        .iter()
        .map(|specification| specification.to_specification_in(Library::Movies))
        .collect::<Result<Vec<_>, _>>()?;
    let ours = CustomFormat {
        id: existing.unwrap_or(0),
        name: format.name.clone(),
        include_when_renaming: format.include_when_renaming,
        specifications,
    };
    let saved = match existing {
        Some(id) => profiles::update_format_in(pool, Library::Movies, &ours)
            .await
            .map(|_| id),
        None => profiles::insert_format_in(pool, Library::Movies, &ours).await,
    };
    saved.map_err(|error| match error {
        SaveFormatError::NameTaken => "a format with this name already exists".to_owned(),
        SaveFormatError::Database(error) => error.to_string(),
    })
}

/// Every profile lists every quality (Radarr's `QualityItemsValidator`).
/// A profile from an older Radarr may lack ones added since: they're
/// added as not allowed, ranked lowest. Returns how many.
fn add_missing_movie_qualities(items: &mut Vec<MovieProfileItem>) -> usize {
    let listed: std::collections::HashSet<i32> = items
        .iter()
        .flat_map(|item| {
            item.quality
                .into_iter()
                .chain(item.items.iter().filter_map(|inner| inner.quality))
        })
        .collect();
    let missing: Vec<MovieProfileItem> = MovieQuality::ALL
        .iter()
        .filter(|quality| !listed.contains(&quality.id))
        .map(|quality| MovieProfileItem {
            id: 0,
            name: None,
            quality: Some(quality.id),
            items: Vec::new(),
            allowed: false,
        })
        .collect();
    let count = missing.len();
    items.splice(0..0, missing);
    count
}

async fn save_profile(
    pool: &PgPool,
    profile: &RadarrQualityProfile,
    existing: Option<i32>,
    formats: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<i32, String> {
    let mut items = profile.items.clone()?;
    let added = add_missing_movie_qualities(&mut items);
    if added > 0 {
        log.done(format!(
            "Movie quality profile {}: {added} qualities it didn't list added, not allowed",
            profile.name
        ));
    }
    let mut format_items = Vec::new();
    for (radarr_format, score) in &profile.format_items {
        match formats.get(radarr_format) {
            Some(format_id) => format_items.push((*format_id, *score)),
            None if *score != 0 => log.done(format!(
                "Movie quality profile {}: the score {score} for a custom format that wasn't imported is dropped",
                profile.name
            )),
            None => {}
        }
    }
    if let Some((_, message)) = validate_movie_profile(&items, profile.cutoff).first() {
        return Err((*message).to_owned());
    }
    let ours = MovieQualityProfileInput {
        name: profile.name.trim().to_owned(),
        upgrade_allowed: profile.upgrade_allowed,
        cutoff: profile.cutoff,
        min_format_score: profile.min_format_score,
        cutoff_format_score: profile.cutoff_format_score,
        min_upgrade_format_score: profile.min_upgrade_format_score.max(1),
        language: profile.language,
        items,
        format_items,
    };
    let saved = match existing {
        Some(id) => movies::update_movie_quality_profile(pool, id, &ours)
            .await
            .map(|_| id),
        None => movies::insert_movie_quality_profile(pool, &ours).await,
    };
    saved.map_err(|error| error.to_string())
}
