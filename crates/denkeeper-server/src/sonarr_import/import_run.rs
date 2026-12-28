//! One import, start to finish (D35): the dry run, and unless only that was
//! asked for, the settings, indexers and download clients, then the series.
//! The command line and the Settings page both run this; the page's
//! import stages the series for the background job instead (D194).

use std::path::Path;

use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;

use super::apply_library::{apply_library, stage_library};
use super::apply_providers::apply_providers;
use super::apply_settings::apply_settings;
use super::dry_run::dry_run_with;
use super::import_plan::ImportPlan;
use crate::import_job::import_progress::ImportProgress;
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;

/// What an import found and did.
#[derive(Debug, Clone)]
pub struct ImportReport {
    pub plan: ImportPlan,
    /// `None` for a dry run.
    pub log: Option<ImportLog>,
    /// Series staged for the background job (D194), not added yet.
    pub staged: usize,
    /// Those series (title and payload), for the caller to stage in the
    /// run with its stage, in one transaction
    /// ([`crate::import_job::library_job::after_import`]).
    pub items: Vec<(String, serde_json::Value)>,
}

impl ImportReport {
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
                        "{} series to add from TMDB: they're being added in the background, a few at a time.\n",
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

/// Reads `denkeeper_db` with `sqlite_command`, plans, and applies the plan
/// unless `dry_run_only`, adding the series there and then (the command
/// line).
pub async fn run_import(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    denkeeper_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
) -> Result<ImportReport, ImportError> {
    run_import_with(
        pool,
        tmdb,
        denkeeper_db,
        sqlite_command,
        dry_run_only,
        &ImportProgress::untracked(),
    )
    .await
}

/// [`run_import`], reporting to `progress`. With a tracked run, the
/// series are returned to be staged in it for the background job
/// instead of added (D194); the caller stages them and queues the job.
pub async fn run_import_with(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    denkeeper_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
    progress: &ImportProgress,
) -> Result<ImportReport, ImportError> {
    let (data, plan) = dry_run_with(pool, tmdb, denkeeper_db, sqlite_command, progress).await?;
    if dry_run_only {
        return Ok(ImportReport {
            plan,
            log: None,
            staged: 0,
            items: Vec::new(),
        });
    }
    progress
        .stage(
            "settings",
            "Settings, profiles, indexers and download clients",
        )
        .await;
    let mut log = ImportLog::default();
    let ids = apply_settings(pool, &data, &plan, &mut log).await?;
    apply_providers(pool, &data, &plan, &ids, &mut log).await?;
    let mut items = Vec::new();
    if progress.run_id().is_some() {
        let series = stage_library(pool, tmdb.is_some(), &data, &plan, &ids, &mut log).await?;
        items = series
            .iter()
            .map(|series| {
                (
                    series.series.title.clone(),
                    serde_json::to_value(series).unwrap_or_default(),
                )
            })
            .collect();
    } else {
        apply_library(pool, tmdb, &data, &plan, &ids, &mut log).await?;
    }
    let staged = items.len();
    tracing::info!(failures = log.failures, staged, "Sonarr import finished");
    Ok(ImportReport {
        plan,
        log: Some(log),
        staged,
        items,
    })
}
