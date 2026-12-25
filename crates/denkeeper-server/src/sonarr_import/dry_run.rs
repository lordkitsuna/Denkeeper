//! The dry run (D35): reads the Sonarr database, finds each series' TMDB
//! id, compares with what Denkeeper has, and returns the plan. Writes
//! nothing.

use std::collections::HashMap;
use std::path::Path;

use denkeeper_db::library::{self, ExternalProvider};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::lookup_series;
use denkeeper_metadata::tmdb::TmdbClient;

use super::import_plan::{Existing, ImportPlan, Resolved, plan_import};
use super::sonarr_model::{SonarrData, SonarrSeries, read_sonarr};
use super::sqlite_reader::{Program, ReadError, SonarrDatabase};
use crate::import_job::import_progress::ImportProgress;

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error(transparent)]
    Read(#[from] ReadError),
    #[error("Denkeeper's database: {0}")]
    Database(#[from] denkeeper_db::sqlx::Error),
}

/// Reads `denkeeper_db` with `sqlite_command` and plans the import into
/// `pool`'s library. Returns what was read too, for applying the plan.
pub async fn dry_run(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    denkeeper_db: &Path,
    sqlite_command: &str,
) -> Result<(SonarrData, ImportPlan), ImportError> {
    dry_run_with(
        pool,
        tmdb,
        denkeeper_db,
        sqlite_command,
        &ImportProgress::untracked(),
    )
    .await
}

/// [`dry_run`], reporting to `progress` (D194).
pub async fn dry_run_with(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    denkeeper_db: &Path,
    sqlite_command: &str,
    progress: &ImportProgress,
) -> Result<(SonarrData, ImportPlan), ImportError> {
    let database = SonarrDatabase::open(denkeeper_db, sqlite_command).await?;
    database.expect_program(Program::Sonarr).await?;
    let data = read_sonarr(&database).await?;
    progress
        .stage("planning", "Comparing with what Denkeeper has")
        .await;
    let mut existing = existing(pool).await?;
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
    let resolved = resolve_series(tmdb, &data.series, progress).await;
    let plan = plan_import(&data, &existing, &resolved);
    Ok((data, plan))
}

/// What Denkeeper already has, as the plan compares it.
pub async fn existing(pool: &PgPool) -> Result<Existing, denkeeper_db::sqlx::Error> {
    Ok(Existing {
        tag_labels: library::tags(pool)
            .await?
            .into_iter()
            .map(|tag| tag.label)
            .collect(),
        root_folders: library::root_folders(pool)
            .await?
            .into_iter()
            .map(|folder| folder.path)
            .collect(),
        quality_titles: denkeeper_db::profiles::quality_definitions(pool)
            .await?
            .into_iter()
            .map(|definition| (definition.quality.id, definition.title))
            .collect(),
        custom_formats: denkeeper_db::profiles::custom_formats(pool)
            .await?
            .into_iter()
            .map(|format| format.name)
            .collect(),
        quality_profiles: denkeeper_db::profiles::quality_profiles(pool)
            .await?
            .into_iter()
            .map(|profile| profile.name)
            .collect(),
        series_tmdb_ids: library::external_ids(pool, ExternalProvider::Tmdb)
            .await?
            .iter()
            .filter_map(|id| id.parse().ok())
            .collect(),
        indexers: denkeeper_db::indexers::indexers(pool, denkeeper_profiles::Library::Series)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        download_clients: denkeeper_db::downloads::download_clients(
            pool,
            denkeeper_profiles::Library::Series,
        )
        .await?
        .into_iter()
        .map(|row| row.definition.name)
        .collect(),
        import_lists: denkeeper_db::import_lists::import_lists(pool)
            .await?
            .into_iter()
            .map(|row| row.definition.name)
            .collect(),
        excluded_tvdb_ids: denkeeper_db::import_lists::exclusions(pool)
            .await?
            .into_iter()
            .filter_map(|row| row.tvdb_id)
            .collect(),
        connections: denkeeper_db::connections::connections(
            pool,
            denkeeper_profiles::Library::Series,
        )
        .await?
        .into_iter()
        .map(|row| row.definition.name)
        .collect(),
        delay_profile_tags: {
            let used: Vec<i32> = denkeeper_db::profiles::delay_profiles(pool)
                .await?
                .into_iter()
                .flat_map(|profile| profile.tags)
                .collect();
            library::tags(pool)
                .await?
                .into_iter()
                .filter(|tag| used.contains(&tag.id))
                .map(|tag| tag.label.to_lowercase())
                .collect()
        },
        remote_path_mappings: denkeeper_db::downloads::remote_path_mappings(pool)
            .await?
            .iter()
            .map(|row| super::import_plan::remote_path_key(&row.host, &row.remote_path))
            .collect(),
        mapped_local_folders: std::collections::BTreeSet::new(),
        release_profiles: denkeeper_db::profiles::release_profiles(pool)
            .await?
            .iter()
            .map(|profile| {
                super::import_plan::release_profile_key(
                    profile.name.as_deref(),
                    &profile.required,
                    &profile.ignored,
                )
            })
            .collect(),
    })
}

/// Each series' TMDB id: Sonarr's own when it has one, else found on TMDB
/// from its TVDB id (one request each, paced by the client). Failures are
/// reasons, not errors: the plan skips that series and says why.
pub async fn resolve_series(
    tmdb: Option<&TmdbClient>,
    series: &[SonarrSeries],
    progress: &ImportProgress,
) -> HashMap<i32, Resolved> {
    let mut resolved = HashMap::new();
    let missing = series.iter().filter(|show| show.tmdb_id.is_none()).count();
    let mut looked_up = 0;
    for show in series {
        if show.tmdb_id.is_none() {
            looked_up += 1;
            progress
                .current(&format!(
                    "Finding {} on TMDB ({looked_up} of {missing} without a TMDB id)",
                    show.title
                ))
                .await;
        }
        let outcome = match (show.tmdb_id, show.tvdb_id, tmdb) {
            (Some(id), _, _) => Ok(i64::from(id)),
            (None, None, _) => Err("Sonarr has neither a TMDB nor a TVDB id for it".to_owned()),
            (None, Some(_), None) => {
                Err("finding it on TMDB needs a TMDB key ([metadata] tmdb_api_key)".to_owned())
            }
            (None, Some(tvdb), Some(tmdb)) => {
                match lookup_series(tmdb, &format!("tvdb:{tvdb}")).await {
                    Ok(candidates) => candidates
                        .first()
                        .map(|candidate| candidate.tmdb_id)
                        .ok_or_else(|| format!("TMDB has no series with TVDB id {tvdb}")),
                    Err(error) => Err(format!("looking up TVDB id {tvdb} on TMDB failed: {error}")),
                }
            }
        };
        resolved.insert(show.id, outcome);
    }
    resolved
}
