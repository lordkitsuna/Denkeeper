//! A season's move onto its season pack (D257), start to end: the
//! replacement is written with the season's single downloads, then the
//! pack is grabbed; its import replaces the season's files even where
//! they are of the same quality; and once it has, each single is removed
//! from its client when it has seeded its indexer's seed time and the
//! margin, never before, and never one whose goal or seed time isn't
//! known.

use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_download::{DownloadClient, RemoveData};
use denkeeper_profiles::Library;

use crate::search::grab::{self, GrabError, GrabRequest};
use crate::season_packs::fill_settings;
use crate::season_packs::seed_status::{self, Seeding};

/// Who started a replacement, as stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartedBy {
    /// The season pack option.
    Automatic,
    /// Replace with Season Pack.
    Manual,
}

impl StartedBy {
    fn as_str(self) -> &'static str {
        match self {
            Self::Automatic => "automatic",
            Self::Manual => "manual",
        }
    }
}

/// Why a replacement didn't start or its grab failed.
#[derive(Debug, thiserror::Error)]
pub enum ReplaceError {
    #[error("A replacement of this season is already under way")]
    UnderWay,
    #[error(transparent)]
    Grab(#[from] GrabError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Replaces `season` of the request's series by the request's release, a
/// season pack: the replacement and the season's torrents are written in
/// one transaction, then the pack is grabbed. A grab that fails (or is
/// only planned, in dry run mode) fails the replacement with why. Returns
/// the replacement's id.
///
/// # Errors
/// [`ReplaceError::UnderWay`], the grab's, or the database's.
pub async fn replace_season(
    pool: &PgPool,
    request: &GrabRequest,
    season: i32,
    started_by: StartedBy,
) -> Result<i32, ReplaceError> {
    let mut transaction = pool.begin().await?;
    let started = downloads::start_season_replacement(
        &mut transaction,
        request.series_id,
        season,
        started_by.as_str(),
        &request.decision.release.title,
    )
    .await?;
    let Some(id) = started else {
        return Err(ReplaceError::UnderWay);
    };
    transaction.commit().await?;
    match grab::grab(pool, request).await {
        Ok(download_id) => {
            downloads::set_season_replacement_grabbed(pool, id, &download_id).await?;
            tracing::info!(
                series_id = request.series_id,
                season,
                release = %request.decision.release.title,
                "season pack grabbed to replace the season"
            );
            Ok(id)
        }
        Err(error) => {
            downloads::set_season_replacement_failed(pool, id, &error.to_string()).await?;
            Err(error.into())
        }
    }
}

/// The grabbed replacement `tracked` is the pack of, if any. Its import
/// judges each file as any import does (D260): a file of the same
/// quality and score replaces the season's, a worse one is skipped and
/// its episode keeps its file and its single, judged against the library
/// as it is at import, not as it was at the grab.
///
/// # Errors
/// The database's.
pub async fn replacement_of(
    pool: &PgPool,
    tracked: &TrackedDownload,
) -> Result<Option<i32>, sqlx::Error> {
    let Some(series_id) = tracked.series_id else {
        return Ok(None);
    };
    Ok(
        downloads::grabbed_season_replacement(pool, series_id, &tracked.view.download_id)
            .await?
            .map(|replacement| replacement.id),
    )
}

/// How long a grabbed pack may go untracked before its replacement fails.
const TRACKED_WITHIN: chrono::TimeDelta = chrono::TimeDelta::days(1);

/// Settles each grabbed replacement by its pack's download (D260):
/// imported (by its poll, Manual Import or Import Anyway) makes it
/// imported; failed, ignored, gone from its client, waiting for removal
/// (nothing in it was as good as the season's files), or untracked a day
/// after the grab makes it failed, its singles left alone. Returns how
/// many it settled.
///
/// # Errors
/// The database's.
pub async fn settle_grabbed(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let now = chrono::Utc::now();
    let packs = downloads::grabbed_packs(pool).await?;
    let mut settled = 0;
    let mut seen = std::collections::HashSet::new();
    for pack in &packs {
        if !seen.insert(pack.replacement_id) {
            continue;
        }
        let rows: Vec<_> = packs
            .iter()
            .filter(|row| row.replacement_id == pack.replacement_id)
            .collect();
        let state = |wanted: &[&str]| {
            rows.iter().any(|row| {
                row.state
                    .as_deref()
                    .is_some_and(|state| wanted.contains(&state))
            })
        };
        let failed = if state(&["imported"]) {
            downloads::set_season_replacement_imported(pool, pack.replacement_id).await?;
            settled += 1;
            continue;
        } else if state(&["awaitingRemoval"]) {
            "The pack imported nothing: no file in it was as good as the season's"
        } else if rows.iter().any(|row| row.state.is_some())
            && rows
                .iter()
                .all(|row| row.gone || matches!(row.state.as_deref(), Some("failed" | "ignored")))
        {
            "The pack's download failed or left its client"
        } else if rows.iter().all(|row| row.state.is_none())
            && pack.grabbed_at + TRACKED_WITHIN < now
        {
            "The pack never showed up in its client"
        } else {
            continue;
        };
        downloads::set_season_replacement_failed(pool, pack.replacement_id, failed).await?;
        settled += 1;
    }
    Ok(settled)
}

/// The poll's step for the series' copy of a client: each single an
/// imported replacement waits on is removed with its data (kept when
/// another torrent the client lists shares its files, a cross-seed) once
/// it has seeded its indexer's seed time and the margin; one the client no
/// longer lists is done. Nothing is asked of the client when no single
/// waits on it. In dry run mode (D178) the removal is planned. A refusal
/// is logged and tried again at the next poll.
///
/// # Errors
/// The database's.
pub(crate) async fn remove_seeded_singles(
    pool: &PgPool,
    library: Library,
    client_id: i32,
    connection: &DownloadClient,
) -> Result<(), sqlx::Error> {
    if library != Library::Series {
        return Ok(());
    }
    let singles = downloads::replaced_singles_of_client(pool, client_id).await?;
    if singles.is_empty() {
        return Ok(());
    }
    let items = match connection.items().await {
        Ok(items) => items,
        Err(error) => {
            tracing::warn!(%error, "replaced singles: the client couldn't be read");
            return Ok(());
        }
    };
    let margin = fill_settings::season_pack_settings(pool).await?.seed_margin;
    let goals = seed_status::seed_goals(pool).await?;
    for single in singles {
        let item = items
            .iter()
            .find(|item| item.download_id.eq_ignore_ascii_case(&single.download_id));
        let Some(item) = item.filter(|_| !single.gone) else {
            downloads::set_replaced_single_removed(
                pool,
                single.replacement_id,
                single.tracked_download_id,
            )
            .await?;
            continue;
        };
        let goal = goals.of(single.indexer.as_deref(), &single.title);
        if seed_status::seeding(item.seeding_time, goal, margin) != Seeding::Met {
            continue;
        }
        let planned = crate::dry_run::Planned {
            library: Some(library),
            kind: crate::dry_run::PlannedKind::RemoveDownload,
            subject: &single.title,
            source: "",
            target: "",
        };
        if crate::dry_run::instead(pool, &planned).await {
            continue;
        }
        // A torrent sharing its files (a cross-seed) keeps them seeding.
        let data = if items.iter().any(|other| {
            !other.download_id.eq_ignore_ascii_case(&single.download_id)
                && !item.output_path.is_empty()
                && other.output_path == item.output_path
        }) {
            RemoveData::Keep
        } else {
            RemoveData::Delete
        };
        match connection.remove(&single.download_id, data).await {
            Ok(()) => {
                tracing::info!(
                    title = %single.title,
                    "single replaced by its season pack removed once seeded"
                );
                downloads::set_replaced_single_removed(
                    pool,
                    single.replacement_id,
                    single.tracked_download_id,
                )
                .await?;
            }
            Err(error) => tracing::warn!(
                title = %single.title,
                %error,
                "single replaced by its season pack not removed"
            ),
        }
    }
    Ok(())
}
