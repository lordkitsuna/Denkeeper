//! `FillSeasonPacks` (D257), Denkeeper's own, hourly: each season that
//! has aired whole but lacks episodes its tracker now only offers in the
//! season pack is moved onto that pack, once the wait the season pack
//! option sets is over. Also the pack choices Replace with Season Pack
//! offers.

use std::collections::HashMap;

use chrono::{DateTime, Utc};
use denkeeper_db::commands::{Command, CommandError, HandlerResult};
use denkeeper_db::downloads::{self, SeasonGap, TrackedDownload};
use denkeeper_db::library;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_matching::library::SeriesIdentity;

use crate::search::grab::{GrabRequest, ReleaseSource};
use crate::search::release_search::{
    DecisionOrder, ReleaseDecision, dedupe, memos_for, prioritize, run_search, search_indexers,
    season_searches,
};
use crate::search::release_specs::Mode;
use crate::search::series_judge::SeriesJudge;
use crate::season_packs::fill_settings::{self, FillWait, SeasonPackSettings};
use crate::season_packs::replacement::{self, ReplaceError, StartedBy};
use crate::season_packs::seed_status;

/// The one rejection a pack moving a season onto itself may carry: it
/// upgrades too few of the season's episodes, which is the point.
const NOT_ENOUGH_UPGRADED: &str = "diskNotUpgrade";

/// How long a grab may stay unanswered before its replacement counts as
/// failed: the process stopped while it ran.
const GRAB_ANSWERS_WITHIN: chrono::Duration = chrono::Duration::minutes(15);

/// A season is searched for its pack at most this often.
const SEARCH_EVERY: chrono::Duration = chrono::Duration::days(1);

/// The most seasons one run searches (D260): the trackers' limits, when
/// the option is first turned on in a library with many gaps. The rest
/// wait for the next hourly run.
const SEARCHES_PER_RUN: usize = 5;

/// Whether `decision` may move `season` of `judge`'s series onto itself:
/// a pack of that season holding every episode in `missing`, all its
/// episodes of that season (displayed numbering), rejected for nothing
/// but upgrading too few of them, and losing nothing against any file it
/// replaces ([`SeriesJudge::replaces_without_loss`]).
#[must_use]
pub fn moves_season(
    decision: &ReleaseDecision,
    judge: &SeriesJudge,
    season: i32,
    missing: &[i32],
) -> bool {
    let Some(parsed) = decision.parsed.as_ref() else {
        return false;
    };
    decision.series_id == Some(judge.info.id)
        && parsed.full_season
        && !parsed.is_season_extra
        && !parsed.is_partial_season
        && !decision.episode_ids.is_empty()
        && decision.episode_ids.iter().all(|id| {
            judge
                .episodes
                .get(id)
                .is_some_and(|episode| episode.season_number == season)
        })
        // The whole season, not the part one ordering reads it as.
        && judge
            .episodes
            .values()
            .filter(|episode| episode.season_number == season)
            .all(|episode| decision.episode_ids.contains(&episode.id))
        && missing.iter().all(|id| decision.episode_ids.contains(id))
        && decision
            .rejections
            .iter()
            .all(|rejection| rejection.reason == NOT_ENOUGH_UPGRADED)
        && judge.replaces_without_loss(
            &parsed.quality,
            decision.custom_format_score,
            &decision.languages,
            &decision.episode_ids,
        )
}

/// What a season search found to move a season onto.
pub struct PackChoices {
    pub judge: SeriesJudge,
    /// The packs [`moves_season`] allows, best first.
    pub packs: Vec<ReleaseDecision>,
}

/// Searches `series_id`'s season `season` and keeps the packs that may
/// move it onto themselves, `missing` among their episodes. `None` when
/// the series is gone.
///
/// # Errors
/// The database's.
pub async fn pack_choices(
    pool: &PgPool,
    identities: &[SeriesIdentity],
    queue: &[TrackedDownload],
    series_id: i32,
    season: i32,
    missing: &[i32],
    user_invoked: bool,
) -> Result<Option<PackChoices>, sqlx::Error> {
    let Some(judge) = SeriesJudge::load(pool, series_id, queue).await? else {
        return Ok(None);
    };
    let mut episodes: Vec<_> = judge
        .episodes
        .values()
        .filter(|episode| episode.season_number == season)
        .cloned()
        .collect();
    episodes.sort_by_key(|episode| episode.episode_number);
    if episodes.is_empty() {
        return Ok(Some(PackChoices {
            judge,
            packs: Vec::new(),
        }));
    }
    let indexers = search_indexers(pool, &judge.info.tags, user_invoked).await?;
    let memos = memos_for(&indexers);
    let mode = Mode::Search {
        monitored_only: false,
        user_invoked,
    };
    let mut decisions = Vec::new();
    for search in &season_searches(&judge.info, &episodes) {
        decisions
            .extend(run_search(pool, identities, &judge, &indexers, search, mode, &memos).await);
    }
    let mut packs: Vec<ReleaseDecision> = dedupe(decisions)
        .into_iter()
        .filter(|decision| moves_season(decision, &judge, season, missing))
        .collect();
    prioritize(&mut packs, DecisionOrder::Upstream);
    Ok(Some(PackChoices { judge, packs }))
}

/// The grab of `decision` that moves a season onto it.
#[must_use]
pub fn pack_request(
    decision: ReleaseDecision,
    judge: &SeriesJudge,
    source: ReleaseSource,
) -> GrabRequest {
    GrabRequest {
        series_id: judge.info.id,
        episode_ids: decision.episode_ids.clone(),
        decision,
        declared: false,
        download_client_id: None,
        series_tags: judge.info.tags.clone(),
        recent: false,
        source,
        version_id: None,
    }
}

/// Whether `gap`'s wait is over at `now` under `settings`.
async fn wait_over(
    pool: &PgPool,
    settings: &SeasonPackSettings,
    gap: &SeasonGap,
    now: DateTime<Utc>,
) -> Result<bool, sqlx::Error> {
    Ok(match settings.fill {
        FillWait::Off => false,
        FillWait::NoLimit => true,
        FillWait::After(wait) => {
            chrono::Duration::from_std(wait).is_ok_and(|wait| gap.last_missing_aired + wait <= now)
        }
        FillWait::Seeded => {
            seed_status::season_seeds(pool, gap.series_id, gap.season_number, settings.seed_margin)
                .await?
                .all_done()
        }
    })
}

/// The command: fails the replacements whose grab never answered, then,
/// unless the option is off, moves each season gap whose wait is over
/// onto the best pack found for it.
///
/// # Errors
/// The database's, as the command's failure.
pub async fn fill_season_packs(pool: &PgPool, _command: &Command) -> HandlerResult {
    let database = |error: sqlx::Error| CommandError::new(format!("Database error: {error}"));
    let now = Utc::now();
    replacement::settle_grabbed(pool).await.map_err(database)?;
    for id in downloads::stale_season_replacements(pool, now - GRAB_ANSWERS_WITHIN)
        .await
        .map_err(database)?
    {
        downloads::set_season_replacement_failed(
            pool,
            id,
            "The grab never answered: Denkeeper stopped while it ran",
        )
        .await
        .map_err(database)?;
    }
    let settings = fill_settings::season_pack_settings(pool)
        .await
        .map_err(database)?;
    if settings.fill == FillWait::Off {
        return Ok(Some("Replacing seasons missing episodes is off".to_owned()));
    }
    let gaps = downloads::season_gaps(pool, now - SEARCH_EVERY)
        .await
        .map_err(database)?;
    if gaps.is_empty() {
        return Ok(Some("No season is missing episodes".to_owned()));
    }
    let identities = library::series_identities(pool).await.map_err(database)?;
    let queue = downloads::queue_downloads(pool).await.map_err(database)?;
    let mut waiting = 0;
    let mut replaced = 0;
    let mut searched: HashMap<(i32, i32), usize> = HashMap::new();
    let (mut left, mut searches) = (0, 0);
    for gap in gaps {
        if searches >= SEARCHES_PER_RUN {
            left += 1;
            continue;
        }
        if !wait_over(pool, &settings, &gap, now)
            .await
            .map_err(database)?
        {
            waiting += 1;
            continue;
        }
        downloads::record_season_pack_search(pool, gap.series_id, gap.season_number)
            .await
            .map_err(database)?;
        searches += 1;
        let Some(choices) = pack_choices(
            pool,
            &identities,
            &queue,
            gap.series_id,
            gap.season_number,
            &gap.missing,
            false,
        )
        .await
        .map_err(database)?
        else {
            continue;
        };
        searched.insert((gap.series_id, gap.season_number), choices.packs.len());
        let Some(best) = choices.packs.into_iter().next() else {
            continue;
        };
        let request = pack_request(best, &choices.judge, ReleaseSource::Search);
        match replacement::replace_season(pool, &request, gap.season_number, StartedBy::Automatic)
            .await
        {
            Ok(_) => replaced += 1,
            Err(ReplaceError::Database(error)) => return Err(database(error)),
            Err(error) => tracing::warn!(
                series = %choices.judge.info.title,
                season = gap.season_number,
                %error,
                "season pack not grabbed"
            ),
        }
    }
    let mut message = format!(
        "{replaced} season(s) moved onto their pack; {} searched, {waiting} waiting",
        searched.len()
    );
    if left > 0 {
        message.push_str(&format!("; {left} left for the next run"));
    }
    Ok(Some(message))
}
