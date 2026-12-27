//! Pending releases (upstream's `PendingReleaseService` and
//! `DelaySpecification`; D38): releases a delay profile holds back, or
//! that no client took, kept and judged again at each RSS sync and by
//! `ProcessPendingReleases` every 15 minutes (D192).

use chrono::{DateTime, Utc};
use denkeeper_db::downloads::{self, NewPendingRelease, PendingRelease};
use denkeeper_db::indexers::IndexerRow;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_indexers::{DownloadProtocol, Flavor, IndexerFlags, ReleaseInfo};
use denkeeper_parser::language::Language;
use denkeeper_parser::quality::QualityModel;
use denkeeper_parser::title_parser::parse_title;
use denkeeper_profiles::{ProperDownloadTypes, QualityProfile};
use serde_json::{Value, json};

use crate::client_cache;
use crate::search::release_search::{ReleaseDecision, Source};
use crate::search::series_judge::SeriesJudge;

/// A release as stored with a pending row, the shows' or the movies'
/// (`tmdbId` and `movieLanguages`, D137).
#[must_use]
pub fn release_json(release: &ReleaseInfo) -> Value {
    json!({
        "guid": release.guid,
        "title": release.title,
        "size": release.size,
        "downloadUrl": release.download_url,
        "infoUrl": release.info_url,
        "commentUrl": release.comment_url,
        "publishDate": release.publish_date,
        "languages": release.languages.iter().map(|language| language.id).collect::<Vec<_>>(),
        "tvdbId": release.tvdb_id,
        "tvRageId": release.tvrage_id,
        "tmdbId": release.tmdb_id,
        "movieLanguages": release.movie_languages,
        "imdbId": release.imdb_id,
        "indexerFlags": release.indexer_flags.0,
        "protocol": release.protocol.as_str(),
        "infoHash": release.info_hash,
        "magnetUrl": release.magnet_url,
        "seeders": release.seeders,
        "peers": release.peers,
    })
}

/// A stored release back; `None` when it doesn't read.
#[must_use]
pub fn release_from_json(value: &Value) -> Option<ReleaseInfo> {
    let text = |key: &str| value[key].as_str().map(str::to_owned);
    let int = |key: &str| value[key].as_i64().and_then(|n| i32::try_from(n).ok());
    Some(ReleaseInfo {
        guid: text("guid")?,
        title: text("title")?,
        size: value["size"].as_i64().unwrap_or(0),
        download_url: text("downloadUrl"),
        info_url: text("infoUrl"),
        comment_url: text("commentUrl"),
        publish_date: serde_json::from_value::<DateTime<Utc>>(value["publishDate"].clone()).ok()?,
        languages: value["languages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_i64().and_then(|id| i32::try_from(id).ok()))
            .filter_map(Language::by_id)
            .collect(),
        tvdb_id: int("tvdbId").unwrap_or(0),
        tvrage_id: int("tvRageId").unwrap_or(0),
        tmdb_id: int("tmdbId").unwrap_or(0),
        movie_languages: value["movieLanguages"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|id| id.as_i64().and_then(|id| i32::try_from(id).ok()))
            .collect(),
        imdb_id: text("imdbId"),
        indexer_flags: IndexerFlags(int("indexerFlags").unwrap_or(0)),
        protocol: match value["protocol"].as_str()? {
            "torrent" => DownloadProtocol::Torrent,
            _ => DownloadProtocol::Usenet,
        },
        info_hash: text("infoHash"),
        magnet_url: text("magnetUrl"),
        seeders: int("seeders"),
        peers: int("peers"),
    })
}

/// The pending releases to judge again, with their indexer as a source:
/// those of indexers that are gone or backing off are left out (upstream's
/// `FilterBlockedIndexers`).
pub async fn pending_sources(
    pool: &PgPool,
    available: &[IndexerRow],
) -> Result<Vec<(Source, ReleaseInfo)>, sqlx::Error> {
    let held = downloads::pending_releases(pool).await?;
    Ok(held_sources(
        held.iter()
            .map(|pending| (pending.indexer_id, &pending.release)),
        available,
        // A pushed release from an indexer Sonarr doesn't have (D76).
        Source::pushed,
        |row| {
            let minimum_seeders = client_cache::indexer(
                row.id,
                &row.definition.implementation,
                &row.definition.settings,
            )
            .ok()
            .filter(|indexer| indexer.flavor() == Flavor::Torznab)
            .map(|indexer| indexer.settings().minimum_seeders);
            Source {
                minimum_seeders,
                ..Source::of(row)
            }
        },
    ))
}

/// Held releases with their indexer as a source, as each library's
/// `GetPending` reads them; `held` gives each one's indexer id and stored
/// release. One that doesn't read is skipped; those of indexers not in
/// `available` (gone or backing off) are left out (upstream's
/// `FilterBlockedIndexers`); a pushed one of no indexer is kept, its
/// source made by `pushed` from the indexer name stored with it.
pub fn held_sources<'a, S>(
    held: impl IntoIterator<Item = (Option<i32>, &'a Value)>,
    available: &[IndexerRow],
    pushed: impl Fn(&str) -> S,
    source: impl Fn(&IndexerRow) -> S,
) -> Vec<(S, ReleaseInfo)> {
    let mut found = Vec::new();
    for (indexer_id, stored) in held {
        let Some(release) = release_from_json(stored) else {
            continue;
        };
        let source = match indexer_id {
            None => pushed(stored["indexer"].as_str().unwrap_or_default()),
            Some(id) => match available.iter().find(|row| row.id == id) {
                Some(row) => source(row),
                None => continue,
            },
        };
        found.push((source, release));
    }
    found
}

/// Upstream's `DelaySpecification`: `None` when the release may go now,
/// else the minutes it still waits for.
#[must_use]
pub fn delay_wait(
    judge: &SeriesJudge,
    decision: &ReleaseDecision,
    quality: &QualityModel,
    propers: ProperDownloadTypes,
    now: DateTime<Utc>,
) -> Option<i64> {
    let profile = &judge.delay_profile;
    let protocol = decision.release.protocol.as_str();
    let delay = i64::from(profile.delay_for(protocol));
    if delay == 0 {
        return None;
    }
    let preferred = protocol == profile.preferred_protocol;
    let quality_profile: &QualityProfile = &judge.profile;
    if preferred && propers == ProperDownloadTypes::PreferAndUpgrade {
        // A better revision of the quality a file already has goes now.
        let better_revision = decision.episode_ids.iter().any(|id| {
            judge
                .episodes
                .get(id)
                .and_then(|episode| episode.episode_file_id)
                .and_then(|file| judge.file_quality(file))
                .is_some_and(|current| {
                    quality_profile.compare_qualities(quality.quality.id, current.quality.id, false)
                        == std::cmp::Ordering::Equal
                        && quality.revision > current.revision
                })
        });
        if better_revision {
            return None;
        }
    }
    if profile.bypass_if_highest_quality
        && preferred
        && quality_profile.last_allowed_quality().is_some_and(|best| {
            quality_profile.compare_qualities(quality.quality.id, best.id, false)
                != std::cmp::Ordering::Less
        })
    {
        return None;
    }
    if profile.bypass_if_above_custom_format_score
        && preferred
        && decision.custom_format_score >= profile.minimum_custom_format_score
    {
        return None;
    }
    // The oldest release held for these episodes has waited long enough:
    // whatever is best now goes.
    let oldest = judge
        .pending
        .iter()
        .filter(|pending| {
            pending
                .episode_ids
                .iter()
                .any(|id| decision.episode_ids.contains(id))
        })
        .map(|pending| (now - pending.publish_date).num_minutes())
        .max();
    if oldest.is_some_and(|age| age > delay) {
        return None;
    }
    let age = (now - decision.release.publish_date).num_minutes();
    (age < delay).then_some(delay - age)
}

/// Upstream's `PendingSpecification` test: one of `pending` (a series'
/// held releases) holds one of `episode_ids`. Fallbacks don't count, as
/// upstream's `GetPendingQueue` leaves them out.
#[must_use]
pub fn overlaps(pending: &[PendingRelease], episode_ids: &[i32]) -> bool {
    pending
        .iter()
        .filter(|pending| pending.reason != "fallback")
        .any(|pending| {
            pending
                .episode_ids
                .iter()
                .any(|id| episode_ids.contains(id))
        })
}

/// Holds a release (upstream's `PendingReleaseService.Add`).
pub async fn hold(
    pool: &PgPool,
    decision: &ReleaseDecision,
    reason: &str,
) -> Result<(), sqlx::Error> {
    let Some(series_id) = decision.series_id else {
        return Ok(());
    };
    let mut release = release_json(&decision.release);
    // Kept for a pushed release whose indexer Sonarr doesn't have (D76).
    release["indexer"] = Value::from(decision.indexer.as_str());
    let mut connection = pool.acquire().await?;
    downloads::hold_release(
        &mut connection,
        &NewPendingRelease {
            series_id,
            indexer_id: (decision.indexer_id > 0).then_some(decision.indexer_id),
            title: &decision.release.title,
            publish_date: decision.release.publish_date,
            reason,
            episode_ids: &decision.episode_ids,
            release: &release,
        },
    )
    .await
}

fn same_release(pending: &PendingRelease, decision: &ReleaseDecision) -> bool {
    pending.title == decision.release.title
        && same_publish_date(pending.publish_date, decision.release.publish_date)
        && pending.indexer_id.unwrap_or(0) == decision.indexer_id
}

/// Upstream's `RemoveRejected`: held releases now rejected for good go.
pub async fn drop_rejected(
    pool: &PgPool,
    rejected: &[&ReleaseDecision],
) -> Result<(), sqlx::Error> {
    if rejected.is_empty() {
        return Ok(());
    }
    let ids: Vec<i32> = downloads::pending_releases(pool)
        .await?
        .iter()
        .filter(|pending| {
            rejected
                .iter()
                .any(|decision| same_release(pending, decision))
        })
        .map(|pending| pending.id)
        .collect();
    if !ids.is_empty() {
        tracing::debug!(count = ids.len(), "pending releases now rejected; removed");
        downloads::delete_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

/// Upstream's `RemoveGrabbed`: after a grab, held releases for any of its
/// episodes at the same quality or lower go; better ones stay to be judged
/// again.
pub async fn drop_grabbed(
    pool: &PgPool,
    judge: &SeriesJudge,
    episode_ids: &[i32],
    grabbed: &QualityModel,
) -> Result<(), sqlx::Error> {
    let ids: Vec<i32> = downloads::series_pending_releases(pool, judge.info.id)
        .await?
        .iter()
        .filter(|pending| {
            pending
                .episode_ids
                .iter()
                .any(|id| episode_ids.contains(id))
        })
        .filter(|pending| {
            parse_title(&pending.title).is_none_or(|parsed| {
                judge.profile.compare_models(grabbed, &parsed.quality) != std::cmp::Ordering::Less
            })
        })
        .map(|pending| pending.id)
        .collect();
    if !ids.is_empty() {
        downloads::delete_pending_releases(pool, &ids).await?;
    }
    Ok(())
}

/// A held release's publish date against the release judged again: the
/// stored column keeps microseconds (PostgreSQL's `timestamptz`) while the
/// release kept with it may carry nanoseconds, so they compare to the
/// microsecond. Without that a release dated to the nanosecond (a push,
/// say) never matched its held row, and wasn't dropped when rejected.
pub(crate) fn same_publish_date(stored: DateTime<Utc>, judged: DateTime<Utc>) -> bool {
    stored.timestamp_micros() == judged.timestamp_micros()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_date_matches_to_the_microsecond() {
        let stored: DateTime<Utc> = "2026-12-27T07:36:09.825400Z".parse().unwrap();
        let judged: DateTime<Utc> = "2026-12-27T07:36:09.825400020Z".parse().unwrap();
        assert!(
            same_publish_date(stored, judged),
            "nanoseconds the column can't keep don't count"
        );
        let later: DateTime<Utc> = "2026-12-27T07:36:09.825401Z".parse().unwrap();
        assert!(
            !same_publish_date(stored, later),
            "a microsecond apart is another date"
        );
    }

    #[test]
    fn releases_survive_storage() {
        let release = ReleaseInfo {
            guid: "g".to_owned(),
            title: "Show.S01E01.1080p.WEB-DL-GRP".to_owned(),
            size: 1 << 30,
            download_url: Some("magnet:?xt=urn:btih:abc".to_owned()),
            info_url: None,
            comment_url: None,
            publish_date: "2026-12-08T10:00:00Z".parse().unwrap(),
            languages: vec![Language::ENGLISH],
            tvdb_id: 5,
            tvrage_id: 0,
            tmdb_id: 0,
            movie_languages: Vec::new(),
            imdb_id: Some("tt1".to_owned()),
            indexer_flags: IndexerFlags(9),
            protocol: DownloadProtocol::Torrent,
            info_hash: Some("abc".to_owned()),
            magnet_url: Some("magnet:?xt=urn:btih:abc".to_owned()),
            seeders: Some(9),
            peers: Some(12),
        };
        assert_eq!(release_from_json(&release_json(&release)), Some(release));
    }

    fn held(reason: &str, episode_ids: &[i32]) -> PendingRelease {
        let at: DateTime<Utc> = "2026-12-08T10:00:00Z".parse().unwrap();
        PendingRelease {
            id: 1,
            series_id: 1,
            indexer_id: Some(1),
            title: "Show.S01E01.1080p.WEB-DL-GRP".to_owned(),
            publish_date: at,
            added: at,
            reason: reason.to_owned(),
            episode_ids: episode_ids.to_vec(),
            release: Value::Null,
        }
    }

    /// Sonarr's `PendingSpecification`: a held release sharing an episode.
    #[test]
    fn a_held_release_for_an_episode_overlaps() {
        let pending = [held("delay", &[1, 2])];
        assert!(overlaps(&pending, &[2, 3]), "episode 2 is held");
        assert!(!overlaps(&pending, &[3]), "nothing held for episode 3");
        assert!(
            overlaps(&[held("downloadClientUnavailable", &[3])], &[3]),
            "held for a client too"
        );
        assert!(
            !overlaps(&[held("fallback", &[3])], &[3]),
            "fallbacks aren't in upstream's pending queue"
        );
    }
}

/// Why a held release couldn't be grabbed now.
#[derive(Debug)]
pub enum GrabNowError {
    /// The release's indexer is gone or its stored release unreadable.
    Unavailable(String),
    /// The release is no longer held: an RSS sync or
    /// `ProcessPendingReleases` grabbed or dropped it meanwhile.
    NotHeld,
    Grab(crate::search::grab::GrabError),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for GrabNowError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

/// Upstream's `QueueActionController.Grab`: the held release is downloaded
/// now, whatever its delay. It is judged again for its series as at an RSS
/// sync to rebuild what the grab records (quality, formats), but its
/// rejections don't stop it, as upstream's `DownloadReport` doesn't check;
/// it keeps the episodes it was held for. Afterwards it, and held
/// releases for its episodes at its quality or lower, go.
///
/// # Errors
/// [`GrabNowError`].
pub async fn grab_now(pool: &PgPool, pending: &PendingRelease) -> Result<(), GrabNowError> {
    use std::collections::HashMap;

    use crate::search::grab::{GrabRequest, RECENT_EPISODE_WINDOW, ReleaseSource, grab};
    use crate::search::release_search::{DecisionContext, decide};
    use crate::search::release_specs::Mode;

    // An RSS sync or `ProcessPendingReleases` judging the held releases
    // would grab this one too, from what it read: a second job.
    let _judging = crate::search::rss_sync::pending_lock().lock().await;
    if !downloads::series_pending_releases(pool, pending.series_id)
        .await?
        .iter()
        .any(|held| held.id == pending.id)
    {
        return Err(GrabNowError::NotHeld);
    }
    let source = match pending.indexer_id {
        Some(indexer_id) => Source::of(
            &denkeeper_db::indexers::indexer(pool, denkeeper_profiles::Library::Series, indexer_id)
                .await?
                .ok_or_else(|| {
                    GrabNowError::Unavailable("the release's indexer no longer exists".to_owned())
                })?,
        ),
        None => Source::pushed(pending.release["indexer"].as_str().unwrap_or_default()),
    };
    let release = release_from_json(&pending.release)
        .ok_or_else(|| GrabNowError::Unavailable("the held release can't be read".to_owned()))?;
    let queue = downloads::queue_downloads(pool).await?;
    let judge = SeriesJudge::load(pool, pending.series_id, &queue)
        .await?
        .ok_or_else(|| GrabNowError::Unavailable("the series no longer exists".to_owned()))?;
    let identities = denkeeper_db::library::series_identities(pool).await?;
    let target = identities
        .iter()
        .find(|identity| identity.id == pending.series_id);
    let judges: HashMap<i32, &SeriesJudge> = HashMap::from([(judge.info.id, &judge)]);
    let context = DecisionContext {
        identities: &identities,
        target,
        judges: &judges,
        search: None,
        mode: Mode::Rss,
        pushed: false,
        now: Utc::now(),
        indexer_settings: denkeeper_db::client_settings::indexer_settings(pool).await?,
    };
    let decision = decide(&context, source, release);
    let two_weeks_ago = Utc::now() - RECENT_EPISODE_WINDOW;
    let recent = pending.episode_ids.iter().any(|id| {
        judge
            .episodes
            .get(id)
            .and_then(denkeeper_db::library::EpisodeView::aired_at)
            .is_some_and(|aired| aired >= two_weeks_ago)
    });
    let quality = decision.parsed.as_ref().map(|parsed| parsed.quality);
    let request = GrabRequest {
        decision,
        series_id: pending.series_id,
        episode_ids: pending.episode_ids.clone(),
        declared: false,
        download_client_id: None,
        series_tags: judge.info.tags.clone(),
        recent,
        source: ReleaseSource::Rss,
        version_id: None,
    };
    grab(pool, &request).await.map_err(GrabNowError::Grab)?;
    downloads::delete_pending_releases(pool, &[pending.id]).await?;
    if let Some(quality) = quality {
        drop_grabbed(pool, &judge, &pending.episode_ids, &quality).await?;
    }
    tracing::info!(title = %pending.title, "held release grabbed now");
    Ok(())
}
