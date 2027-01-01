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

use crate::import::import_decision::UpgradeCheck;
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

/// How `tracked`'s import judges upgrades: the pack of a replacement
/// replaces the season's files as the user asked for, so the
/// not-an-upgrade checks are passed over (the pack was picked no worse
/// than any file it replaces); every other download as always. With the
/// replacement's id.
///
/// # Errors
/// The database's.
pub async fn import_upgrades(
    pool: &PgPool,
    tracked: &TrackedDownload,
) -> Result<(UpgradeCheck, Option<i32>), sqlx::Error> {
    let Some(series_id) = tracked.series_id else {
        return Ok((UpgradeCheck::Required, None));
    };
    let replacement =
        downloads::grabbed_season_replacement(pool, series_id, &tracked.view.download_id).await?;
    Ok(match replacement {
        Some(replacement) => (UpgradeCheck::Overridden, Some(replacement.id)),
        None => (UpgradeCheck::Required, None),
    })
}

/// The poll's step for the series' copy of a client: each single an
/// imported replacement waits on is removed with its data once it has
/// seeded its indexer's seed time and the margin; one the client no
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
        let goal = single
            .indexer
            .as_ref()
            .and_then(|name| goals.get(name).copied().flatten());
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
        match connection
            .remove(&single.download_id, RemoveData::Delete)
            .await
        {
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
