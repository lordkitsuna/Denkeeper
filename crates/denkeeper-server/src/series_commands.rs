//! The shows' commands (upstream's `RefreshSeriesCommand`,
//! `RescanSeriesCommand`, `RenameSeriesCommand`, `MoveSeriesCommand` and
//! `DownloadedEpisodesScanCommand`): their registration and the refresh,
//! rescan and rename handlers, with what a refresh does after it (the add
//! notice and searches, scene numbering, covers and metadata files).

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, Command, CommandError, HandlerResult, Registry};
use denkeeper_db::library::{self, MetadataProvider};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::xem::XemClient;
use serde::Deserialize;
use serde_json::Value;

use crate::commands::{CommandContext, DISK, DISK_LONG_RUNNING, LONG_RUNNING, NO_TMDB_KEY};
use crate::folders::Folders;

/// The shows' refresh, rescan, rename, move and download scan.
pub(crate) fn register(registry: &mut Registry, context: &CommandContext) {
    // Sonarr's `RefreshSeriesCommand`.
    context.register(
        registry,
        command_names::REFRESH_SERIES,
        LONG_RUNNING,
        |context, command| async move {
            refresh(
                &context.pool,
                &context.folders,
                context.tmdb.as_deref(),
                context.xem.as_deref(),
                &command,
            )
            .await
        },
    );
    // Upstream's `RescanSeriesCommand`: one series, or all (D28).
    context.register(
        registry,
        command_names::RESCAN_SERIES,
        LONG_RUNNING,
        |context, command| async move {
            rescan(
                &context.pool,
                &context.folders,
                context.tmdb.as_deref(),
                &command,
            )
            .await
        },
    );
    // Upstream's `RenameSeriesCommand` (D44).
    context.register(
        registry,
        command_names::RENAME_SERIES,
        DISK,
        |context, command| async move { rename_series(&context.pool, &command).await },
    );
    // Upstream's `MoveSeriesCommand`, queued by a series PUT with
    // `moveFiles=true` (D49).
    context.register(
        registry,
        command_names::MOVE_SERIES,
        DISK,
        |context, command| async move {
            crate::import::series_folder::move_series(&context.pool, &command).await
        },
    );
    // Upstream's `DownloadedEpisodesScanCommand` (D68), as scripts send it.
    context.register(
        registry,
        command_names::DOWNLOADED_EPISODES_SCAN,
        DISK_LONG_RUNNING,
        |context, command| async move {
            crate::import::manual_import::run_downloaded_episodes_scan(
                &context.pool,
                &context.folders,
                &command,
            )
            .await
        },
    );
}

/// `RefreshSeriesCommand`'s arguments: `seriesIds`, or the older single
/// `seriesId`, in any letter case. Neither means every series.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RefreshArguments {
    #[serde(default)]
    series_ids: Vec<i32>,
    #[serde(default)]
    series_id: Option<i32>,
}

fn series_to_refresh(body: &Value) -> Result<Vec<i32>, CommandError> {
    let arguments = denkeeper_api::case_insensitive::from_value::<RefreshArguments>(body.clone())
        .map_err(|error| {
        CommandError::new(format!("Invalid RefreshSeries arguments: {error}"))
    })?;
    let mut ids = arguments.series_ids;
    if ids.is_empty() {
        ids.extend(arguments.series_id.filter(|id| *id > 0));
    }
    Ok(ids)
}

/// Upstream's `RefreshSeriesCommand`: the series named, or those due, and
/// what follows each refresh. One series failing doesn't stop the others.
/// Covers are kept in `folders`.
async fn refresh(
    pool: &PgPool,
    folders: &Folders,
    tmdb: Option<&TmdbClient>,
    xem: Option<&XemClient>,
    command: &Command,
) -> HandlerResult {
    let Some(tmdb) = tmdb else {
        return Err(CommandError::new(NO_TMDB_KEY.to_owned()));
    };
    let mut ids = series_to_refresh(&command.body)?;
    // Every series: a user's refresh fetches all, a scheduled one those
    // upstream's `ShouldRefreshSeries` picks; the rest are tagged and
    // scanned as after a refresh (D156).
    let mut skipped = Vec::new();
    if ids.is_empty() {
        let now = chrono::Utc::now();
        for facts in library::series_refresh_facts(pool, MetadataProvider::Tmdb)
            .await
            .map_err(|error| CommandError::new(format!("Could not list series: {error}")))?
        {
            if command.trigger == commands::Trigger::Manual
                || crate::refresh_rules::should_refresh_series(&facts, now)
            {
                ids.push(facts.id);
            } else {
                skipped.push(facts.id);
            }
        }
    }
    for id in &skipped {
        tracing::debug!(series_id = id, "skipping refresh of series");
        if let Err(error) = crate::auto_tagging::apply::apply_auto_tags(pool, &[*id]).await {
            tracing::warn!(series_id = id, %error, "auto tags not applied");
        }
        let rescan = crate::media_settings::media_management(pool)
            .await
            .is_ok_and(|media| {
                crate::commands::rescan_after_refresh(&media.rescan_after_refresh, command.trigger)
            });
        if !rescan {
            continue;
        }
        if let Err(error) = scan_series_locked(pool, *id).await {
            tracing::warn!(series_id = id, %error, "series scan failed");
            continue;
        }
        // Upstream's `MetadataService.CreateAfterSeriesScan` on the
        // scan's `SeriesScannedEvent` (D71), as for a refreshed series.
        if let Err(error) =
            crate::metadata_files::write_series(pool, folders, *id, Some(tmdb)).await
        {
            tracing::warn!(series_id = id, %error, "metadata files not written");
        }
    }
    // One series failing doesn't stop the others; the command fails at the end
    // if any did, naming them.
    let mut failures = Vec::new();
    for id in &ids {
        // A new series (its add choices pending) is scanned after its
        // refresh whatever the settings, then has its add completed.
        let adding = library::has_pending_add(pool, *id)
            .await
            .unwrap_or_else(|error| {
                tracing::warn!(series_id = id, %error, "pending add unreadable");
                false
            });
        let refreshed = denkeeper_metadata::refresh_series(pool, tmdb, *id).await;
        // Upstream's `UpdateTags` after a refresh, failed or not (D122).
        if let Err(error) = crate::auto_tagging::apply::apply_auto_tags(pool, &[*id]).await {
            tracing::warn!(series_id = id, %error, "auto tags not applied");
        }
        if let Err(error) = refreshed {
            tracing::warn!(series_id = id, %error, "series refresh failed");
            failures.push(format!("series {id}: {error}"));
            continue;
        }
        // Upstream's `XemService` on `SeriesUpdatedEvent` (D77).
        if let Some(xem) = xem
            && let Err(error) =
                denkeeper_metadata::xem::update_scene_numbering(pool, xem, *id).await
        {
            tracing::warn!(series_id = id, %error, "scene numbering not updated");
        }
        // Upstream's `RescanSeries` after a refresh: always for a new
        // series, else as "Rescan Series Folder after Refresh" says (D93).
        let rescan = adding
            || match crate::media_settings::media_management(pool).await {
                Ok(media) => crate::commands::rescan_after_refresh(
                    &media.rescan_after_refresh,
                    command.trigger,
                ),
                Err(error) => {
                    tracing::warn!(%error, "media management settings unreadable");
                    true
                }
            };
        if !rescan {
            tracing::debug!(
                series_id = id,
                "rescan after refresh skipped by the settings"
            );
        } else if let Err(error) = scan_series_locked(pool, *id).await {
            tracing::warn!(series_id = id, %error, "series scan failed");
        }
        // The add completed after the scan, as upstream's
        // `SeriesScannedHandler`: a scan that failed or was skipped
        // leaves the files as recorded, and the add is completed anyway
        // (upstream's `SeriesScanSkippedEvent`), so it never stays pending.
        if adding && let Err(error) = complete_add(pool, *id).await {
            tracing::warn!(series_id = id, %error, "series add not completed");
        }
        // Upstream's `MediaCoverService` on `SeriesUpdatedEvent` (D67).
        match library::series_views(pool, Some(&[*id])).await {
            Ok(views) => {
                if let Some(view) = views.first() {
                    crate::media_cover::ensure_covers(tmdb, folders.covers(), *id, &view.images)
                        .await;
                }
            }
            Err(error) => tracing::warn!(series_id = id, %error, "covers not checked"),
        }
        // Upstream's `MetadataService.CreateAfterSeriesScan` (D71).
        if let Err(error) =
            crate::metadata_files::write_series(pool, folders, *id, Some(tmdb)).await
        {
            tracing::warn!(series_id = id, %error, "metadata files not written");
        }
    }
    if failures.is_empty() {
        return Ok(Some("Completed".to_owned()));
    }
    Err(CommandError {
        message: format!(
            "Refreshed {} of {} series",
            ids.len() - failures.len(),
            ids.len()
        ),
        detail: Some(failures.join("\n")),
    })
}

/// Upstream's `SeriesScannedHandler` for a new series, after its first
/// refresh and scan: the add choices applied and cleared, connections'
/// `SeriesAdd` notice (upstream's `SeriesAddCompletedEvent`) and the
/// searches asked for queued, in one transaction, so a crash or a second
/// refresh can neither apply the choices again nor tell or search twice.
/// Nothing when there is no add left to complete (another refresh did it).
///
/// # Errors
/// The database's; the add stays pending for the next refresh.
async fn complete_add(pool: &PgPool, series_id: i32) -> Result<(), denkeeper_db::sqlx::Error> {
    use crate::notifications::notice_builder;
    let today = chrono::Utc::now().date_naive();
    let mut transaction = pool.begin().await?;
    let Some(applied) = library::apply_pending_add(&mut transaction, series_id, today).await?
    else {
        return Ok(());
    };
    let notice = notice_builder::series_notice(
        &mut transaction,
        denkeeper_notifications::Event::SeriesAdd,
        series_id,
        &[],
    )
    .await?;
    notice_builder::queue(&mut transaction, &notice).await?;
    for search in post_add_searches(
        series_id,
        applied.search_for_missing_episodes,
        applied.search_for_cutoff_unmet_episodes,
    ) {
        commands::push_in(&mut transaction, &search).await?;
    }
    transaction.commit().await?;
    tracing::info!(
        series_id,
        monitored_episodes = applied.monitored_episodes,
        seasons = ?applied.monitored_seasons,
        "applied the choices made when the series was added"
    );
    Ok(())
}

/// Sonarr's `SeriesScannedHandler` for a new series: both searches are
/// one `SeriesSearch`, else `MissingEpisodeSearch` or
/// `CutoffUnmetEpisodeSearch` for the series (D153).
fn post_add_searches(
    series_id: i32,
    missing: bool,
    cutoff_unmet: bool,
) -> Vec<commands::NewCommand> {
    let name = match (missing, cutoff_unmet) {
        (true, true) => command_names::SERIES_SEARCH,
        (true, false) => command_names::MISSING_EPISODE_SEARCH,
        (false, true) => command_names::CUTOFF_UNMET_EPISODE_SEARCH,
        (false, false) => return Vec::new(),
    };
    let body = serde_json::json!({"seriesId": series_id});
    vec![crate::commands::follow_up(name, body)]
}

/// A refresh's scan of one series, holding the disk lock for it: a
/// refresh isn't a disk command, and its scan beside a move or rename
/// half done would forget a file it can't see at its recorded place
/// (D182). Not for a handler that holds the lock already.
async fn scan_series_locked(
    pool: &PgPool,
    series_id: i32,
) -> Result<crate::import::disk_scan::ScanResult, denkeeper_db::sqlx::Error> {
    let _disk = denkeeper_db::commands::DISK_ACCESS.lock().await;
    crate::import::disk_scan::scan_series(pool, series_id).await
}

/// Scans one series' folder (the `RescanSeries` work for one series).
///
/// # Errors
/// A database error.
pub async fn rescan_series(
    pool: &PgPool,
    series_id: i32,
) -> Result<crate::import::disk_scan::ScanResult, denkeeper_db::sqlx::Error> {
    crate::import::disk_scan::scan_series(pool, series_id).await
}

/// Upstream's `RescanSeriesCommand`: the series named, or every series,
/// each with its metadata files after the scan (their images from
/// `folders`' covers).
async fn rescan(
    pool: &PgPool,
    folders: &Folders,
    tmdb: Option<&TmdbClient>,
    command: &Command,
) -> HandlerResult {
    let database =
        |error: denkeeper_db::sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let mut ids = series_to_refresh(&command.body)?;
    if ids.is_empty() {
        ids = library::series_ids_by_provider(pool, MetadataProvider::Tmdb)
            .await
            .map_err(database)?;
    }
    let (mut added, mut removed) = (0, 0);
    for id in ids {
        // Not beside a rename or move half done (D181); one series at a
        // time, as a refresh's scan, so a scan of every series doesn't
        // keep imports, deletes and the recycle bin waiting (D267).
        let result = scan_series_locked(pool, id).await.map_err(database)?;
        added += result.added;
        removed += result.removed;
        // Upstream's `MetadataService.CreateAfterSeriesScan` (D71).
        crate::metadata_files::write_series(pool, folders, id, tmdb)
            .await
            .map_err(database)?;
    }
    Ok(Some(format!("{added} file(s) found, {removed} removed")))
}

/// Upstream's message is the last series' count.
async fn rename_series(pool: &PgPool, command: &Command) -> HandlerResult {
    let ids = series_to_refresh(&command.body)?;
    let mut message = None;
    for id in ids {
        let result = crate::import::rename::rename_series_files(pool, id, None)
            .await
            .map_err(|error| CommandError::new(format!("Database error: {error}")))?;
        if let Some(result) = result {
            message = Some(format!(
                "{} episode files renamed for {}",
                result.renamed, result.title
            ));
        }
    }
    Ok(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use denkeeper_db::commands::Trigger;
    use serde_json::json;

    #[test]
    fn searches_after_an_add_follow_the_choices() {
        let names = |missing, cutoff| -> Vec<String> {
            post_add_searches(7, missing, cutoff)
                .into_iter()
                .map(|command| {
                    assert_eq!(command.body, json!({"seriesId": 7}));
                    assert_eq!(command.trigger, Trigger::Unspecified);
                    command.name
                })
                .collect()
        };
        assert_eq!(names(true, true), ["SeriesSearch"]);
        assert_eq!(names(true, false), ["MissingEpisodeSearch"]);
        assert_eq!(names(false, true), ["CutoffUnmetEpisodeSearch"]);
        assert!(
            names(false, false).is_empty(),
            "no search chosen queues none"
        );
    }

    #[test]
    fn series_ids_come_from_either_upstream_spelling() {
        assert_eq!(
            series_to_refresh(&json!({"seriesIds": [3, 1]})).unwrap(),
            vec![3, 1]
        );
        assert_eq!(series_to_refresh(&json!({"SeriesId": 7})).unwrap(), vec![7]);
        assert_eq!(
            series_to_refresh(&json!({"seriesId": 0})).unwrap(),
            Vec::<i32>::new()
        );
        assert_eq!(series_to_refresh(&json!({})).unwrap(), Vec::<i32>::new());
        assert!(
            series_to_refresh(&json!({"seriesIds": "all"})).is_err(),
            "seriesIds must be a list"
        );
    }
}
