//! One Lidarr import, start to finish (D177, 19l): the dry run, and
//! unless only that was asked for, the settings, the providers and the
//! artists in the music library.
//! Each item is written on its own; one that fails is reported and the
//! rest go on, so a re-run picks up where a failure stopped. The command
//! line and the `ImportLidarr` command run this.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use denkeeper_db::music::{
    self, MusicMetadataProfileInput, MusicQualityDefinitionInput, MusicQualityProfileInput,
    MusicReleaseProfile, MusicRootFolderSettings,
};
use denkeeper_db::profiles::{self, SaveFormatError};
use denkeeper_db::sqlx::PgPool;
use denkeeper_db::{library, profiles::DelayProfile};
use denkeeper_profiles::Library;
use denkeeper_profiles::custom_format::CustomFormat;
use denkeeper_profiles::music_profiles::{add_missing_qualities, validate_music_profile};

use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, Registry};
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;

use super::lidarr_library::{apply_music_exclusions, apply_music_library, stage_music_library};
use super::lidarr_model::{LidarrData, LidarrQualityProfile, read_lidarr};
use super::lidarr_plan::{LidarrPlan, MusicExisting, plan_lidarr_import};
use super::lidarr_providers::{apply_music_lists_and_rules, apply_music_providers};
use crate::commands::{ImportArguments, end_import, start_import};
use crate::import_job::import_progress::ImportProgress;
use crate::sonarr_import::apply_settings::ImportLog;
use crate::sonarr_import::dry_run::ImportError;
use crate::sonarr_import::import_plan::{Action, release_profile_key, remote_path_key};
use crate::sonarr_import::sonarr_model::SonarrCustomFormat;
use crate::sonarr_import::sqlite_reader::{Program, SonarrDatabase};

/// What an import found and did.
#[derive(Debug, Clone)]
pub struct LidarrReport {
    pub plan: LidarrPlan,
    /// `None` for a dry run.
    pub log: Option<ImportLog>,
    /// Artists staged for the background job (D194).
    pub staged: usize,
}

impl LidarrReport {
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
                        "{} artists to add from MusicBrainz: they're being added in the background, a few at a time.\n",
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

/// Lidarr's ids to Denkeeper's, for what later steps refer to.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct LidarrIds {
    pub tags: HashMap<i32, i32>,
    pub custom_formats: HashMap<i32, i32>,
    pub quality_profiles: HashMap<i32, i32>,
    pub metadata_profiles: HashMap<i32, i32>,
}

/// Reads `lidarr_db` with `sqlite_command`, plans, and applies the plan
/// unless `dry_run_only`: the settings, then the library (artists come
/// from MusicBrainz, so they need `musicbrainz`).
///
/// # Errors
/// The database can't be read, or the music library's can't.
pub async fn run_lidarr_import(
    pool: &PgPool,
    musicbrainz: Option<&MusicBrainzClient>,
    lidarr_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
) -> Result<LidarrReport, ImportError> {
    run_lidarr_import_with(
        pool,
        musicbrainz,
        lidarr_db,
        sqlite_command,
        dry_run_only,
        &ImportProgress::untracked(),
    )
    .await
}

/// [`run_lidarr_import`], reporting to `progress`. With a tracked run,
/// the artists are staged in it for the background job instead of added
/// (D194); the caller queues the job.
///
/// # Errors
/// The database can't be read, or the music library's can't.
pub async fn run_lidarr_import_with(
    pool: &PgPool,
    musicbrainz: Option<&MusicBrainzClient>,
    lidarr_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
    progress: &ImportProgress,
) -> Result<LidarrReport, ImportError> {
    let database = SonarrDatabase::open(lidarr_db, sqlite_command).await?;
    database.expect_program(Program::Lidarr).await?;
    let data = read_lidarr(&database).await?;
    progress
        .stage("planning", "Comparing with what Denkeeper has")
        .await;
    let mut existing = music_existing(pool).await?;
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
    let plan = plan_lidarr_import(&data, &existing);
    if dry_run_only {
        return Ok(LidarrReport {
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
    let ids = apply_music_settings(pool, &data, &plan, &mut log).await?;
    let indexer_ids = apply_music_providers(pool, &data, &plan, &ids, &mut log).await?;
    apply_release_profiles(pool, &data, &plan, &ids, &indexer_ids, &mut log).await;
    apply_music_lists_and_rules(pool, &data, &plan, &ids, &mut log).await?;
    let mut staged = 0;
    match progress.run_id() {
        None => apply_music_library(pool, musicbrainz, &data, &plan, &ids, &mut log).await?,
        Some(run_id) => {
            let artists =
                stage_music_library(pool, musicbrainz.is_some(), &data, &plan, &ids, &mut log)
                    .await?;
            let items: Vec<(String, serde_json::Value)> = artists
                .iter()
                .map(|artist| {
                    (
                        artist.name.clone(),
                        serde_json::to_value(artist).unwrap_or_default(),
                    )
                })
                .collect();
            denkeeper_db::imports::stage_items(pool, run_id, &items).await?;
            staged = items.len();
            apply_music_exclusions(pool, &data, &plan, &mut log).await;
        }
    }
    tracing::info!(failures = log.failures, staged, "Lidarr import finished");
    Ok(LidarrReport {
        plan,
        log: Some(log),
        staged,
    })
}

/// Registers `ImportLidarr` (`path`, `dryRun`, as `ImportSonarr`'s): the
/// import run by the worker, its report the command's message, as
/// `ImportRadarr` (D176). Long running, so exclusive commands wait.
pub fn register(
    registry: &mut Registry,
    pool: PgPool,
    musicbrainz: Option<Arc<MusicBrainzClient>>,
) {
    let flags = commands::CommandFlags {
        is_long_running: true,
        ..commands::CommandFlags::default()
    };
    registry.register("ImportLidarr", flags, move |command| {
        let pool = pool.clone();
        let musicbrainz = musicbrainz.clone();
        async move { import_lidarr(&pool, musicbrainz.as_deref(), &command).await }
    });
}

async fn import_lidarr(
    pool: &PgPool,
    musicbrainz: Option<&MusicBrainzClient>,
    command: &Command,
) -> HandlerResult {
    let arguments: ImportArguments = serde_json::from_value(command.body.clone())
        .map_err(|error| CommandError::new(format!("ImportLidarr needs a path: {error}")))?;
    let progress = start_import(pool, "lidarr", &arguments, command).await?;
    let result = run_lidarr_import_with(
        pool,
        musicbrainz,
        Path::new(&arguments.path),
        "sqlite3",
        arguments.dry_run,
        &progress,
    )
    .await
    .map(|report| (report.text(), report.staged));
    end_import(pool, &progress, "Lidarr", result).await
}

/// What the music library already has, as the plan compares it.
///
/// # Errors
/// The database's.
pub async fn music_existing(pool: &PgPool) -> Result<MusicExisting, denkeeper_db::sqlx::Error> {
    let tags = library::tags(pool).await?;
    let artists = music::artist_views(pool, None).await?;
    let used: Vec<i32> = music::music_delay_profiles(pool)
        .await?
        .into_iter()
        .flat_map(|profile| profile.tags)
        .collect();
    let others = library::root_folders(pool)
        .await?
        .into_iter()
        .chain(library::movie_root_folders(pool).await?)
        .map(|folder| crate::disk::clean_path(&folder.path))
        .collect();
    Ok(MusicExisting {
        tag_labels: tags.iter().map(|tag| tag.label.clone()).collect(),
        root_folders: music::music_root_folders(pool)
            .await?
            .into_iter()
            .map(|folder| crate::disk::clean_path(&folder.path))
            .collect(),
        other_root_folders: others,
        definitions: music::music_quality_definitions(pool)
            .await?
            .into_iter()
            .map(|row| {
                (
                    row.quality,
                    (row.title, row.min_size, row.max_size, row.preferred_size),
                )
            })
            .collect(),
        custom_formats: profiles::formats_in(pool, Library::Music)
            .await?
            .into_iter()
            .map(|format| format.name)
            .collect(),
        quality_profiles: music::music_quality_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| profile.name)
            .collect(),
        metadata_profiles: music::music_metadata_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| profile.name)
            .collect(),
        delay_profile_tags: tags
            .iter()
            .filter(|tag| used.contains(&tag.id))
            .map(|tag| tag.label.to_lowercase())
            .collect(),
        release_profiles: music::music_release_profiles(pool)
            .await?
            .iter()
            .map(|profile| release_profile_key(None, &profile.required, &profile.ignored))
            .collect(),
        artist_foreign_ids: artists
            .iter()
            .map(|artist| artist.foreign_artist_id.clone())
            .collect(),
        artist_paths: artists
            .iter()
            .map(|artist| crate::disk::clean_path(&artist.path))
            .collect(),
        excluded_foreign_ids: music::music_exclusions(pool)
            .await?
            .into_iter()
            .map(|exclusion| exclusion.foreign_id)
            .collect(),
        indexers: denkeeper_db::indexers::indexers(pool, Library::Music)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        download_clients: denkeeper_db::downloads::download_clients(pool, Library::Music)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        connections: denkeeper_db::connections::connections(pool, Library::Music)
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
        import_lists: music::music_import_lists(pool)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        metadata: denkeeper_db::metadata::metadata_consumers(pool, Library::Music)
            .await?
            .into_iter()
            .map(|row| row.definition.implementation)
            .collect(),
        auto_tags: library::auto_tags_in(pool, Library::Music)
            .await?
            .into_iter()
            .map(|row| row.name)
            .collect(),
    })
}

/// Writes the settings the plan creates or updates: tags, quality
/// definitions, custom formats, quality and metadata profiles, root
/// folders (their defaults naming the profiles), naming and delay
/// profiles (release profiles come after the indexers).
///
/// # Errors
/// The database's, where nothing can go on.
pub async fn apply_music_settings(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    log: &mut ImportLog,
) -> Result<LidarrIds, ImportError> {
    let mut ids = LidarrIds::default();

    // Tags are shared by every library: every Lidarr tag maps to one.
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

    apply_definitions(pool, data, log).await?;

    let existing_formats = profiles::formats_in(pool, Library::Music).await?;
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
                    "Music custom format {} {}",
                    format.name,
                    replaced_or_created(existing)
                ));
            }
            Err(reason) => log.failed(format!("music custom format {}: {reason}", format.name)),
        }
    }

    let existing_profiles = music::music_quality_profiles(pool).await?;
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
                    "Music quality profile {} {}",
                    profile.name,
                    replaced_or_created(existing)
                ));
            }
            Err(reason) => log.failed(format!("music quality profile {}: {reason}", profile.name)),
        }
    }

    apply_metadata_profiles(pool, data, plan, &mut ids, log).await?;
    apply_root_folders(pool, data, plan, &ids, log).await?;

    if let (Some(naming), Some(item)) = (&data.naming, plan.naming.first())
        && item.action == Action::Update
    {
        match music::save_music_naming_config(pool, naming).await {
            Ok(()) => log.done("Music naming settings updated".to_owned()),
            Err(error) => log.failed(format!("music naming settings: {error}")),
        }
    }

    apply_delay_profiles(pool, data, plan, &ids, log).await;
    Ok(ids)
}

fn replaced_or_created(existing: Option<i32>) -> &'static str {
    if existing.is_some() {
        "replaced"
    } else {
        "created"
    }
}

/// Lidarr's titles and sizes over the music's definitions.
async fn apply_definitions(
    pool: &PgPool,
    data: &LidarrData,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let definitions = music::music_quality_definitions(pool).await?;
    let changed: Vec<MusicQualityDefinitionInput> = data
        .quality_definitions
        .iter()
        .filter_map(|lidarr| {
            let ours = definitions
                .iter()
                .find(|row| row.quality == lidarr.quality_id)?;
            let title = if lidarr.title.trim().is_empty() {
                ours.title.clone()
            } else {
                lidarr.title.clone()
            };
            ((
                title.as_str(),
                lidarr.min_size,
                lidarr.max_size,
                lidarr.preferred_size,
            ) != (
                ours.title.as_str(),
                ours.min_size,
                ours.max_size,
                ours.preferred_size,
            ))
                .then_some(MusicQualityDefinitionInput {
                    id: ours.id,
                    title,
                    min_size: lidarr.min_size,
                    max_size: lidarr.max_size,
                    preferred_size: lidarr.preferred_size,
                })
        })
        .collect();
    if !changed.is_empty() {
        match music::update_music_quality_definitions(pool, &changed).await {
            Ok(count) => log.done(format!("Music quality definitions: {count} updated")),
            Err(error) => log.failed(format!("music quality definitions: {error}")),
        }
    }
    Ok(())
}

async fn save_format(
    pool: &PgPool,
    format: &SonarrCustomFormat,
    existing: Option<i32>,
) -> Result<i32, String> {
    let specifications = format
        .specifications
        .iter()
        .map(|specification| specification.to_specification_in(Library::Music))
        .collect::<Result<Vec<_>, _>>()?;
    let ours = CustomFormat {
        id: existing.unwrap_or(0),
        name: format.name.clone(),
        include_when_renaming: format.include_when_renaming,
        specifications,
    };
    let saved = match existing {
        Some(id) => profiles::update_format_in(pool, Library::Music, &ours)
            .await
            .map(|_| id),
        None => profiles::insert_format_in(pool, Library::Music, &ours).await,
    };
    saved.map_err(|error| match error {
        SaveFormatError::NameTaken => "a format with this name already exists".to_owned(),
        SaveFormatError::Database(error) => error.to_string(),
    })
}

async fn save_profile(
    pool: &PgPool,
    profile: &LidarrQualityProfile,
    existing: Option<i32>,
    formats: &HashMap<i32, i32>,
    log: &mut ImportLog,
) -> Result<i32, String> {
    let mut items = profile.items.clone()?;
    // Each where the defaults rank it: DSD last, not below Unknown
    // (D192).
    let added = add_missing_qualities(&mut items);
    if added > 0 {
        log.done(format!(
            "Music quality profile {}: {added} qualities it didn't list added, not allowed",
            profile.name
        ));
    }
    let mut format_items = Vec::new();
    for (lidarr_format, score) in &profile.format_items {
        match formats.get(lidarr_format) {
            Some(format_id) => format_items.push((*format_id, *score)),
            None if *score != 0 => log.done(format!(
                "Music quality profile {}: the score {score} for a custom format that wasn't imported is dropped",
                profile.name
            )),
            None => {}
        }
    }
    if let Some((_, message)) = validate_music_profile(&items, profile.cutoff).first() {
        return Err((*message).to_owned());
    }
    let ours = MusicQualityProfileInput {
        name: profile.name.trim().to_owned(),
        upgrade_allowed: profile.upgrade_allowed,
        cutoff: profile.cutoff,
        min_format_score: profile.min_format_score,
        cutoff_format_score: profile.cutoff_format_score,
        items,
        format_items,
    };
    let saved = match existing {
        Some(id) => music::update_music_quality_profile(pool, id, &ours)
            .await
            .map(|_| id),
        None => music::insert_music_quality_profile(pool, &ours).await,
    };
    saved.map_err(|error| error.to_string())
}

async fn apply_metadata_profiles(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &mut LidarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let existing_profiles = music::music_metadata_profiles(pool).await?;
    for (profile, item) in data.metadata_profiles.iter().zip(&plan.metadata_profiles) {
        let existing = existing_profiles
            .iter()
            .find(|ours| ours.name.eq_ignore_ascii_case(profile.name.trim()))
            .map(|ours| ours.id);
        if item.action == Action::Skip {
            if let Some(id) = existing {
                ids.metadata_profiles.insert(profile.id, id);
            }
            continue;
        }
        let (Ok(primary), Ok(secondary), Ok(statuses)) = (
            &profile.primary_album_types,
            &profile.secondary_album_types,
            &profile.release_statuses,
        ) else {
            continue;
        };
        let ours = MusicMetadataProfileInput {
            name: profile.name.trim().to_owned(),
            primary_album_types: primary.clone(),
            secondary_album_types: secondary.clone(),
            // Lidarr has four statuses; Unknown follows Official (D191).
            release_statuses: denkeeper_profiles::music_profiles::with_every_status(
                statuses.clone(),
            ),
        };
        let saved = match existing {
            Some(id) => music::update_music_metadata_profile(pool, id, &ours)
                .await
                .map(|_| id),
            None => music::insert_music_metadata_profile(pool, &ours).await,
        };
        match saved {
            Ok(id) => {
                ids.metadata_profiles.insert(profile.id, id);
                log.done(format!(
                    "Music metadata profile {} {}",
                    ours.name,
                    replaced_or_created(existing)
                ));
            }
            Err(error) => log.failed(format!("music metadata profile {}: {error}", ours.name)),
        }
    }
    Ok(())
}

/// Root folders with Lidarr's defaults; a default profile that didn't
/// come is the music's first.
async fn apply_root_folders(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let first_quality = music::music_quality_profiles(pool)
        .await?
        .iter()
        .map(|profile| profile.id)
        .min()
        .unwrap_or(0);
    let first_metadata = music::music_metadata_profiles(pool)
        .await?
        .iter()
        .map(|profile| profile.id)
        .min()
        .unwrap_or(0);
    for (folder, item) in data.root_folders.iter().zip(&plan.root_folders) {
        if item.action != Action::Create {
            continue;
        }
        let mut default_tags: Vec<i32> = folder
            .default_tags
            .iter()
            .filter_map(|tag| ids.tags.get(tag).copied())
            .collect();
        default_tags.sort_unstable();
        default_tags.dedup();
        let settings = MusicRootFolderSettings {
            name: folder.name.trim().to_owned(),
            default_metadata_profile_id: ids
                .metadata_profiles
                .get(&folder.default_metadata_profile_id)
                .copied()
                .unwrap_or(first_metadata),
            default_quality_profile_id: ids
                .quality_profiles
                .get(&folder.default_quality_profile_id)
                .copied()
                .unwrap_or(first_quality),
            default_monitor_option: folder.default_monitor_option.to_owned(),
            default_new_item_monitor_option: folder.default_new_item_monitor_option.to_owned(),
            default_tags,
        };
        match music::insert_music_root_folder(pool, &item.name, &settings).await {
            Ok(_) => log.done(format!("Music root folder {} added", item.name)),
            Err(library::AddRootFolderError::Exists(_)) => {}
            Err(library::AddRootFolderError::Database(error)) => {
                log.failed(format!("music root folder {}: {error}", item.name));
            }
        }
    }
    Ok(())
}

/// Delay profiles in Lidarr's order: added ones go after the music's own.
async fn apply_delay_profiles(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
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
        let ours = DelayProfile {
            id: if default {
                profiles::DEFAULT_DELAY_PROFILE
            } else {
                0
            },
            // Lidarr requires one; a row with neither keeps usenet on.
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
            music::update_music_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        } else {
            music::insert_music_delay_profile(pool, &ours)
                .await
                .map(|_| ())
        };
        match saved {
            Ok(()) => log.done(format!(
                "Music delay profile {} {}",
                item.name,
                if default { "updated" } else { "created" }
            )),
            Err(error) => log.failed(format!("music delay profile {}: {error}", item.name)),
        }
    }
}

/// Release profiles, after the indexers: one limited to an indexer that
/// didn't come is added disabled and for any indexer.
async fn apply_release_profiles(
    pool: &PgPool,
    data: &LidarrData,
    plan: &LidarrPlan,
    ids: &LidarrIds,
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
        let ours = MusicReleaseProfile {
            id: 0,
            enabled: profile.enabled && indexer.is_some(),
            required: profile.required.clone(),
            ignored: profile.ignored.clone(),
            indexer_id: indexer.unwrap_or(0),
            tags,
        };
        if profile.enabled && indexer.is_none() {
            log.done(format!(
                "Music {}: its indexer didn't come; added disabled",
                item.name.to_lowercase()
            ));
        }
        match music::insert_music_release_profile(pool, &ours).await {
            Ok(_) => log.done(format!("Music {} created", item.name.to_lowercase())),
            Err(error) => log.failed(format!("music {}: {error}", item.name.to_lowercase())),
        }
    }
}
