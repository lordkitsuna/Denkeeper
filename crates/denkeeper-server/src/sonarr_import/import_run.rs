//! One import, start to finish (D35): the dry run, and unless only that was
//! asked for, the settings, indexers and download clients, then the series.
//! The command line and the Settings page both run this.

use std::path::Path;

use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;

use super::apply_library::apply_library;
use super::apply_providers::apply_providers;
use super::apply_settings::{ImportLog, apply_settings};
use super::dry_run::{ImportError, dry_run};
use super::import_plan::ImportPlan;

/// What an import found and did.
#[derive(Debug, Clone)]
pub struct ImportReport {
    pub plan: ImportPlan,
    /// `None` for a dry run.
    pub log: Option<ImportLog>,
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
/// unless `dry_run_only`.
pub async fn run_import(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    denkeeper_db: &Path,
    sqlite_command: &str,
    dry_run_only: bool,
) -> Result<ImportReport, ImportError> {
    let (data, plan) = dry_run(pool, tmdb, denkeeper_db, sqlite_command).await?;
    if dry_run_only {
        return Ok(ImportReport { plan, log: None });
    }
    let mut log = ImportLog::default();
    let ids = apply_settings(pool, &data, &plan, &mut log).await?;
    apply_providers(pool, &data, &plan, &ids, &mut log).await?;
    apply_library(pool, tmdb, &data, &plan, &ids, &mut log).await?;
    tracing::info!(failures = log.failures, "Sonarr import finished");
    Ok(ImportReport {
        plan,
        log: Some(log),
    })
}
