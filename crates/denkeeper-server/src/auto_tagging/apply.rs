//! Applying the auto tagging rules to stored series (D122): upstream's
//! `SeriesService.UpdateAutoTaggingTags`, run after a refresh and after a
//! series is edited, alone or in bulk.

use denkeeper_db::library;
use denkeeper_db::sqlx::{self, PgPool};

use crate::auto_tagging::rules::{AutoTagRule, SeriesFacts, tag_changes};

/// Adds and removes the rules' tags on `series_ids`; the number of series
/// whose tags changed. Nothing is read beyond the rules when there are
/// none. A rule whose stored conditions no longer read is skipped.
///
/// # Errors
/// The database's.
pub async fn apply_auto_tags(pool: &PgPool, series_ids: &[i32]) -> Result<usize, sqlx::Error> {
    let rows = library::auto_tags(pool).await?;
    if rows.is_empty() || series_ids.is_empty() {
        return Ok(0);
    }
    let rules: Vec<AutoTagRule> = rows
        .iter()
        .filter_map(|row| {
            let rule = AutoTagRule::read(row);
            if rule.is_none() {
                tracing::warn!(auto_tag = row.id, "auto tagging rule unreadable, skipped");
            }
            rule
        })
        .collect();
    let mut changed = 0;
    for view in library::series_views(pool, Some(series_ids)).await? {
        let (add, remove) = tag_changes(&rules, &SeriesFacts::of(&view));
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        if library::change_series_tags(pool, view.id, &add, &remove).await? {
            tracing::debug!(series_id = view.id, ?add, ?remove, "auto tags updated");
            changed += 1;
        }
    }
    Ok(changed)
}
