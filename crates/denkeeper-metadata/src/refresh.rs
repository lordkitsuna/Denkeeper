//! Series refresh from TMDB: metadata, episodes, orderings, external ids.
//!
//! Everything is fetched first, then written in one transaction per series, so
//! a TMDB failure halfway leaves the library as it was and no transaction waits
//! on the network.

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::NaiveDate;
use denkeeper_db::constraint;
use denkeeper_db::library::{
    self, AppliedAdd, ExternalProvider, NewEpisode, NewOrdering, NewOrderingEntry,
    OrderingProvider, OrderingSeason, SeriesMetadata, SeriesStatus, TmdbEpisode,
};
use denkeeper_db::sqlx::{self, PgConnection, PgPool};
use serde_json::{Value, json};

use crate::tmdb::models::{Episode, EpisodeGroup, SeasonDetails, TvDetails};
use crate::tmdb::{TmdbClient, TmdbError};

/// TMDB serves original-size images here; `remoteUrl` in API v5 `MediaCover`.
pub(crate) const IMAGE_BASE: &str = "https://image.tmdb.org/t/p/original";

/// What a refresh changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RefreshReport {
    pub episodes_added: usize,
    pub episodes_updated: usize,
    pub episodes_removed: usize,
    /// Gone from TMDB but kept because a file holds them; they show without
    /// numbers until a user or the re-link decides (D13).
    pub episodes_kept_with_files: Vec<i32>,
    /// Episodes TMDB re-created under a new id at the same aired number:
    /// kept, with their history and choices, under the new id.
    pub episodes_rekeyed: Vec<i32>,
    /// Aired-order seasons TMDB answered with no episodes while we had
    /// some: their episodes were kept, numbers and all, not deleted.
    pub empty_seasons_kept: Vec<i32>,
    /// TMDB answered with no episodes at all while the series had some:
    /// every episode was kept.
    pub empty_show_kept: bool,
    pub orderings: usize,
    /// External ids another series already has, left off this one.
    pub external_ids_skipped: Vec<String>,
    /// The add choices this refresh applied, on a series' first refresh (D18).
    pub applied_add: Option<AppliedAdd>,
    /// Set when TMDB withdrew the display ordering and another is shown.
    pub display_ordering_replaced: Option<DisplayOrderingChange>,
    /// Episode groups TMDB lists but answers 404 for: skipped, their
    /// orderings kept as stored.
    pub episode_groups_skipped: Vec<String>,
}

/// A display ordering TMDB withdrew, and the one shown in its place: an
/// episode group of the same kind when TMDB lists one, else TMDB's aired
/// order. File names follow the new one (D14).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayOrderingChange {
    /// The withdrawn ordering's kind (`dvd`, `absolute`, ...).
    pub old_kind: String,
    /// The withdrawn ordering's TMDB episode group id.
    pub old_group: Option<String>,
    /// The episode group now shown; `None` for TMDB's aired order.
    pub new_group: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum RefreshError {
    #[error("series {0} not found")]
    SeriesNotFound(i32),
    #[error("series {0} has no TMDB id")]
    NoTmdbId(i32),
    #[error("series {series_id} has an invalid TMDB id {value:?}")]
    BadTmdbId { series_id: i32, value: String },
    /// TMDB answers 404 for the series itself: it was marked `deleted` and
    /// nothing else was written (upstream's `RefreshSeriesService`, which
    /// marks it and fails the refresh).
    #[error("series {series_id} is no longer on TMDB (id {tmdb_id}); marked deleted")]
    GoneFromTmdb { series_id: i32, tmdb_id: i64 },
    #[error(transparent)]
    Tmdb(#[from] TmdbError),
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

/// Everything TMDB says about a series, fetched before any write.
struct Fetched {
    details: TvDetails,
    seasons: Vec<SeasonDetails>,
    groups: Vec<EpisodeGroup>,
    /// Groups TMDB lists but answers 404 for.
    skipped_groups: Vec<String>,
}

/// Refreshes one series from TMDB.
pub async fn refresh_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    series_id: i32,
) -> Result<RefreshReport, RefreshError> {
    let tmdb_id = library::series_external_id(pool, series_id, ExternalProvider::Tmdb)
        .await?
        .ok_or(RefreshError::NoTmdbId(series_id))?;
    let tmdb_id = tmdb_id
        .parse::<i64>()
        .map_err(|_| RefreshError::BadTmdbId {
            series_id,
            value: tmdb_id,
        })?;
    let details = match tmdb.tv_details(tmdb_id).await {
        Ok(details) => details,
        Err(TmdbError::NotFound(_)) => {
            // As upstream: marked, and the refresh fails. The status alone,
            // so episodes and files stay; the next good refresh sets
            // TMDB's status again.
            library::set_series_status(pool, series_id, SeriesStatus::Deleted).await?;
            tracing::warn!(
                series_id,
                tmdb_id,
                "series no longer on TMDB; marked deleted"
            );
            return Err(RefreshError::GoneFromTmdb { series_id, tmdb_id });
        }
        Err(error) => return Err(error.into()),
    };
    let fetched = fetch(tmdb, tmdb_id, details).await?;

    let mut transaction = pool.begin().await?;
    let report = write(&mut transaction, series_id, &fetched).await?;
    transaction.commit().await?;
    tracing::info!(
        series_id,
        added = report.episodes_added,
        updated = report.episodes_updated,
        removed = report.episodes_removed,
        kept = report.episodes_kept_with_files.len(),
        orderings = report.orderings,
        "series refreshed from TMDB"
    );
    Ok(report)
}

/// The seasons and episode groups `details` lists. A season TMDB answers
/// 404 for fails the fetch: without it its episodes would read as removed.
/// A group answering 404 is skipped (its ordering stays as stored), so one
/// broken group doesn't fail every refresh of the series.
async fn fetch(tmdb: &TmdbClient, tmdb_id: i64, details: TvDetails) -> Result<Fetched, TmdbError> {
    let mut seasons = Vec::with_capacity(details.seasons.len());
    for season in &details.seasons {
        seasons.push(tmdb.season(tmdb_id, season.season_number).await?);
    }
    let mut groups = Vec::new();
    let mut skipped_groups = Vec::new();
    if let Some(list) = &details.episode_groups {
        for summary in &list.results {
            match tmdb.episode_group(&summary.id).await {
                Ok(group) => groups.push(group),
                Err(TmdbError::NotFound(_)) => {
                    tracing::warn!(
                        tmdb_id,
                        group = %summary.id,
                        "episode group TMDB lists answers 404; skipped"
                    );
                    skipped_groups.push(summary.id.clone());
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(Fetched {
        details,
        seasons,
        groups,
        skipped_groups,
    })
}

async fn write(
    connection: &mut PgConnection,
    series_id: i32,
    fetched: &Fetched,
) -> Result<RefreshReport, RefreshError> {
    let mut report = RefreshReport {
        episode_groups_skipped: fetched.skipped_groups.clone(),
        ..RefreshReport::default()
    };
    let details = &fetched.details;

    let metadata = series_metadata(details, &fetched.seasons);
    if !library::update_series_metadata(connection, series_id, &metadata).await? {
        return Err(RefreshError::SeriesNotFound(series_id));
    }
    write_external_ids(connection, series_id, details, &mut report).await?;

    // New seasons and episodes are monitored by the series' choice
    // (upstream's `UpdateSeasons` and `GetMonitoredStatus`), unless its add
    // choices are pending, which set them all below.
    let new_items = library::new_items_monitored(connection, series_id).await?;
    let mut added = Vec::new();

    // Episodes, matched on TMDB's episode id; one TMDB re-created under a new
    // id takes over the stored episode at its aired number.
    let stored = library::tmdb_episodes(connection, series_id).await?;
    let mut known: HashMap<&str, i32> = HashMap::with_capacity(stored.len());
    for episode in &stored {
        known.insert(episode.tmdb_id.as_str(), episode.id);
    }
    let rekeyed = rekeys(&stored, &fetched.seasons);
    let is_ended = metadata.status == Some(SeriesStatus::Ended);
    let last_regular = last_regular_episode(&fetched.seasons);
    let mut ours: HashMap<i64, i32> = HashMap::new();
    for season in &fetched.seasons {
        for episode in &season.episodes {
            let new = new_episode(episode, is_ended && last_regular == Some(episode.id));
            let tmdb_episode = episode.id.to_string();
            let id = match (known.get(tmdb_episode.as_str()), rekeyed.get(&episode.id)) {
                (Some(&id), _) => {
                    library::update_episode(connection, id, &new).await?;
                    report.episodes_updated += 1;
                    id
                }
                (None, Some(old)) => {
                    tracing::info!(
                        series_id,
                        episode_id = old.id,
                        old_tmdb_id = %old.tmdb_id,
                        new_tmdb_id = episode.id,
                        "TMDB re-created the episode under a new id; re-keyed"
                    );
                    library::set_episode_external_id(connection, old.id, "tmdb", &tmdb_episode)
                        .await?;
                    library::update_episode(connection, old.id, &new).await?;
                    report.episodes_updated += 1;
                    report.episodes_rekeyed.push(old.id);
                    old.id
                }
                (None, None) => {
                    let id = library::insert_episode(connection, series_id, &new).await?;
                    library::set_episode_external_id(connection, id, "tmdb", &tmdb_episode).await?;
                    report.episodes_added += 1;
                    added.push(id);
                    id
                }
            };
            ours.insert(episode.id, id);
        }
    }
    let mut taken: HashSet<i32> = ours.values().copied().collect();

    // An empty answer is not a removal (TMDB serves partial ones): what an
    // empty season, or a show with no episodes at all, would delete stays,
    // with its aired numbers. Upstream deletes; here history goes with the
    // episode.
    let empty = kept_from_empty_answer(&stored, &fetched.seasons);
    let mut kept_entries = Vec::new();
    let mut kept_seasons = BTreeSet::new();
    let mut kept = 0_usize;
    for episode in empty.episodes {
        if !taken.insert(episode.id) {
            continue;
        }
        kept += 1;
        if let Ok(tmdb_id) = episode.tmdb_id.parse::<i64>() {
            ours.insert(tmdb_id, episode.id);
        }
        if let (Some(season), Some(number)) = (episode.season_number, episode.episode_number) {
            kept_seasons.insert(season);
            kept_entries.push((episode.id, season, number));
        }
    }
    if kept > 0 {
        report.empty_seasons_kept = kept_seasons.iter().copied().collect();
        report.empty_show_kept = empty.whole_show;
        tracing::warn!(
            series_id,
            seasons = ?report.empty_seasons_kept,
            whole_show = empty.whole_show,
            episodes = kept,
            "TMDB answered with no episodes where the series has some; kept them"
        );
    }

    // What TMDB no longer lists: neither matched, re-keyed nor kept.
    let mut gone = Vec::new();
    for episode in &stored {
        if !taken.contains(&episode.id) {
            gone.push(episode.id);
        }
    }
    let removed = library::delete_episodes_without_files(connection, &gone).await?;
    report.episodes_removed = removed.len();
    for id in gone {
        if !removed.contains(&id) {
            tracing::warn!(
                series_id,
                episode_id = id,
                "episode gone from TMDB but a file holds it; kept"
            );
            report.episodes_kept_with_files.push(id);
        }
    }

    // Orderings: TMDB's aired order, then one per episode group.
    let mut current = HashSet::new();
    let official = library::upsert_ordering(
        connection,
        series_id,
        &NewOrdering {
            provider: OrderingProvider::Tmdb,
            kind: "official".to_owned(),
            provider_ref: None,
            name: "TMDB aired order".to_owned(),
        },
    )
    .await?;
    current.insert(official);
    let mut entries = Vec::new();
    for season in &fetched.seasons {
        for episode in &season.episodes {
            if let Some(&episode_id) = ours.get(&episode.id) {
                entries.push(NewOrderingEntry {
                    ordering_id: official,
                    episode_id,
                    part: 0,
                    season_number: episode.season_number,
                    episode_number: episode.episode_number,
                    absolute_number: None,
                });
            }
        }
    }
    for &(episode_id, season_number, episode_number) in &kept_entries {
        entries.push(NewOrderingEntry {
            ordering_id: official,
            episode_id,
            part: 0,
            season_number,
            episode_number,
            absolute_number: None,
        });
    }
    library::replace_entries(connection, official, &entries).await?;
    let mut seasons = Vec::with_capacity(details.seasons.len());
    for season in &details.seasons {
        seasons.push(OrderingSeason {
            season_number: season.season_number,
            title: season.name.clone(),
            images: season
                .poster_path
                .iter()
                .map(|path| cover("poster", path))
                .collect(),
        });
    }
    // A kept season TMDB no longer lists keeps its stored row (and the
    // user's monitoring of it).
    let listed: HashSet<i32> = seasons.iter().map(|season| season.season_number).collect();
    for season in library::ordering_seasons(&mut *connection, official).await? {
        if kept_seasons.contains(&season.season_number) && !listed.contains(&season.season_number) {
            seasons.push(season);
        }
    }
    library::sync_ordering_seasons(connection, official, &seasons, new_items).await?;

    let mut written = Vec::with_capacity(fetched.groups.len());
    for group in &fetched.groups {
        let ordering_id = library::upsert_ordering(
            connection,
            series_id,
            &NewOrdering {
                provider: OrderingProvider::Tmdb,
                kind: EpisodeGroup::kind(group.group_type).to_owned(),
                provider_ref: Some(group.id.clone()),
                name: group.name.clone().unwrap_or_else(|| group.id.clone()),
            },
        )
        .await?;
        current.insert(ordering_id);
        written.push((ordering_id, group));
        let (entries, seasons) = group_entries(ordering_id, group, &ours);
        library::replace_entries(connection, ordering_id, &entries).await?;
        library::sync_ordering_seasons(connection, ordering_id, &seasons, new_items).await?;
    }

    let mut has_display = false;
    let mut withdrawn_display = None;
    for ordering in library::orderings_of(connection, series_id).await? {
        let skipped = ordering
            .provider_ref
            .as_ref()
            .is_some_and(|group| fetched.skipped_groups.contains(group));
        if ordering.provider == OrderingProvider::Tmdb
            && !current.contains(&ordering.id)
            && !skipped
        {
            library::delete_ordering(connection, ordering.id).await?;
            if ordering.is_display {
                withdrawn_display = Some(ordering);
            }
        } else if ordering.is_display {
            has_display = true;
        }
    }
    if let Some(old) = withdrawn_display {
        // Another group of the same kind (TMDB's first) rather than a silent
        // fall to aired order, which would renumber and rename everything.
        let same_kind = written
            .iter()
            .find(|(_, group)| EpisodeGroup::kind(group.group_type) == old.kind);
        let (display, new_group) = match same_kind {
            Some((ordering_id, group)) => (*ordering_id, Some(group.id.clone())),
            None => (official, None),
        };
        library::set_display_ordering(connection, series_id, display).await?;
        tracing::warn!(
            series_id,
            old_kind = %old.kind,
            old_group = old.provider_ref.as_deref().unwrap_or(""),
            new_group = new_group.as_deref().unwrap_or("TMDB aired order"),
            "the display ordering is gone from TMDB; another one is displayed"
        );
        report.display_ordering_replaced = Some(DisplayOrderingChange {
            old_kind: old.kind,
            old_group: old.provider_ref,
            new_group,
        });
    } else if !has_display {
        library::set_display_ordering(connection, series_id, official).await?;
    }
    report.orderings = current.len();
    if new_items.is_some() {
        library::monitor_added_episodes(connection, series_id, &added).await?;
    }

    // A new series: the user's choices now that its episodes exist (D18).
    let today = chrono::Utc::now().date_naive();
    report.applied_add = library::apply_pending_add(connection, series_id, today).await?;
    if let Some(applied) = &report.applied_add {
        tracing::info!(
            series_id,
            monitored_episodes = applied.monitored_episodes,
            seasons = ?applied.monitored_seasons,
            "applied the choices made when the series was added"
        );
    }
    Ok(report)
}

/// Stored episodes an empty TMDB answer would otherwise delete.
struct EmptyAnswer<'a> {
    /// TMDB listed no episode at all.
    whole_show: bool,
    episodes: Vec<&'a TmdbEpisode>,
}

/// The stored episodes of each season TMDB answers with no episodes (by
/// their aired season), or every stored one when TMDB answers with no
/// episodes at all. Some may still be listed elsewhere; the caller skips
/// those.
fn kept_from_empty_answer<'a>(
    stored: &'a [TmdbEpisode],
    seasons: &[SeasonDetails],
) -> EmptyAnswer<'a> {
    let whole_show = !stored.is_empty() && seasons.iter().all(|season| season.episodes.is_empty());
    let mut empty = HashSet::new();
    for season in seasons {
        if season.episodes.is_empty() {
            empty.insert(season.season_number);
        }
    }
    let mut episodes = Vec::new();
    for episode in stored {
        if whole_show
            || episode
                .season_number
                .is_some_and(|season| empty.contains(&season))
        {
            episodes.push(episode);
        }
    }
    EmptyAnswer {
        whole_show,
        episodes,
    }
}

/// Pairs each fetched episode whose TMDB id is unknown with the stored
/// episode TMDB no longer lists at the same aired season and episode number,
/// keyed by the new TMDB id. TMDB re-creates episodes under new ids (anime
/// restructures do); upstream's `RefreshEpisodeService` matches episodes on
/// those numbers alone. Without this the stored episode would be deleted,
/// its history with it, or kept for its file beside a new missing copy.
/// Each stored episode pairs once, the lowest id first.
fn rekeys<'a>(
    stored: &'a [TmdbEpisode],
    seasons: &[SeasonDetails],
) -> HashMap<i64, &'a TmdbEpisode> {
    let mut fetched = HashSet::new();
    for season in seasons {
        for episode in &season.episodes {
            fetched.insert(episode.id.to_string());
        }
    }
    let mut gone: HashMap<(i32, i32), &TmdbEpisode> = HashMap::new();
    for episode in stored {
        if fetched.contains(&episode.tmdb_id) {
            continue;
        }
        if let (Some(season), Some(number)) = (episode.season_number, episode.episode_number) {
            gone.entry((season, number)).or_insert(episode);
        }
    }
    let known: HashSet<&str> = stored
        .iter()
        .map(|episode| episode.tmdb_id.as_str())
        .collect();
    let mut paired = HashMap::new();
    for season in seasons {
        for episode in &season.episodes {
            if known.contains(episode.id.to_string().as_str()) {
                continue;
            }
            if let Some(old) = gone.remove(&(episode.season_number, episode.episode_number)) {
                paired.insert(episode.id, old);
            }
        }
    }
    paired
}

/// Sets TVDB, IMDb and TVRage ids from TMDB (D13). An id another series
/// already has is skipped, inside a savepoint so the refresh goes on.
async fn write_external_ids(
    connection: &mut PgConnection,
    series_id: i32,
    details: &TvDetails,
    report: &mut RefreshReport,
) -> Result<(), RefreshError> {
    use denkeeper_db::sqlx::Connection;

    let Some(ids) = &details.external_ids else {
        return Ok(());
    };
    let wanted = [
        (ExternalProvider::Tvdb, ids.tvdb_id.map(|id| id.to_string())),
        (ExternalProvider::Imdb, ids.imdb_id.clone()),
        (
            ExternalProvider::TvRage,
            ids.tvrage_id.map(|id| id.to_string()),
        ),
    ];
    for (provider, value) in wanted {
        let Some(value) = value.filter(|value| !value.is_empty() && value != "0") else {
            continue;
        };
        let mut savepoint = connection.begin().await?;
        match library::set_series_external_id(&mut savepoint, series_id, provider, &value).await {
            Ok(()) => savepoint.commit().await?,
            Err(error) if constraint::violates(&error, constraint::SERIES_EXTERNAL_ID_TAKEN) => {
                savepoint.rollback().await?;
                tracing::warn!(series_id, provider = provider.as_str(), %value, "external id belongs to another series; skipped");
                report
                    .external_ids_skipped
                    .push(format!("{}:{value}", provider.as_str()));
            }
            Err(error) => return Err(RefreshError::Database(error)),
        }
    }
    Ok(())
}

/// Entries and seasons of an episode group ordering. Group seasons are numbered
/// by their `order`, episodes by position; an absolute group also numbers
/// episodes across seasons. An episode TMDB lists twice keeps its first place.
/// A season whose `order` repeats an earlier one (TMDB allows it) is numbered
/// past the group's highest, so season numbers stay unique.
fn group_entries(
    ordering_id: i32,
    group: &EpisodeGroup,
    ours: &HashMap<i64, i32>,
) -> (Vec<NewOrderingEntry>, Vec<OrderingSeason>) {
    let absolute = EpisodeGroup::kind(group.group_type) == "absolute";
    let mut sorted: Vec<_> = group.groups.iter().collect();
    sorted.sort_by_key(|season| season.order);
    let mut entries = Vec::new();
    let mut seasons = Vec::new();
    let mut placed = HashSet::new();
    let mut running = 0;
    let mut used = HashSet::new();
    let mut highest = sorted.last().map_or(0, |season| season.order);
    for season in sorted {
        let season_number = if used.insert(season.order) {
            season.order
        } else {
            highest += 1;
            used.insert(highest);
            highest
        };
        seasons.push(OrderingSeason {
            season_number,
            title: season.name.clone(),
            // TMDB's episode groups have no season posters.
            images: Vec::new(),
        });
        let mut episodes: Vec<_> = season.episodes.iter().collect();
        episodes.sort_by_key(|episode| episode.order);
        for episode in episodes {
            let Some(&episode_id) = ours.get(&episode.id) else {
                continue;
            };
            if !placed.insert(episode_id) {
                continue;
            }
            // Specials (season 0) don't take an absolute number.
            let absolute_number = (absolute && season_number > 0).then(|| {
                running += 1;
                running
            });
            entries.push(NewOrderingEntry {
                ordering_id,
                episode_id,
                part: 0,
                season_number,
                episode_number: episode.order + 1,
                absolute_number,
            });
        }
    }
    (entries, seasons)
}

/// The series fields TMDB's details give, before seasons are fetched.
#[must_use]
pub fn metadata_from_details(details: &TvDetails) -> SeriesMetadata {
    series_metadata(details, &[])
}

pub(crate) fn series_metadata(details: &TvDetails, seasons: &[SeasonDetails]) -> SeriesMetadata {
    let title = details
        .name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| format!("TMDB {}", details.id));
    let first_aired = parse_date(details.first_air_date.as_deref());
    let mut genres = Vec::new();
    for genre in &details.genres {
        if let Some(name) = &genre.name {
            genres.push(name.clone());
        }
    }
    let mut images = Vec::new();
    if let Some(path) = &details.poster_path {
        images.push(json!({"coverType": "poster", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    if let Some(path) = &details.backdrop_path {
        images.push(json!({"coverType": "fanart", "remoteUrl": format!("{IMAGE_BASE}{path}")}));
    }
    let ratings = details
        .vote_average
        .map(|value| json!({"votes": details.vote_count.unwrap_or(0), "value": value}));
    let runtime = details.episode_run_time.first().copied().or_else(|| {
        seasons
            .iter()
            .flat_map(|season| season.episodes.iter())
            .find_map(|episode| episode.runtime)
    });
    SeriesMetadata {
        actors: actors(details),
        sort_title: sort_title(&title),
        clean_title: clean_title(&title),
        original_title: details.original_name.clone(),
        status: details.status.as_deref().map(series_status),
        overview: details.overview.clone().filter(|text| !text.is_empty()),
        network: details
            .networks
            .first()
            .and_then(|network| network.name.clone()),
        year: first_aired.map(|date| chrono::Datelike::year(&date)),
        runtime,
        first_aired,
        last_aired: parse_date(details.last_air_date.as_deref()),
        genres,
        original_country: details.origin_country.first().cloned(),
        original_language: details.original_language.clone(),
        images: Value::Array(images),
        ratings,
        title,
    }
}

/// The most actors kept: TMDB lists everyone who was ever in the series.
const MOST_ACTORS: usize = 50;

/// A `MediaCover` of TMDB's image at `path`.
fn cover(cover_type: &str, path: &str) -> Value {
    json!({"coverType": cover_type, "remoteUrl": format!("{IMAGE_BASE}{path}")})
}

/// Upstream's `Actor`s from TMDB's cast across seasons, in billing order:
/// each with the role they played most (D73).
fn actors(details: &TvDetails) -> Vec<Value> {
    let Some(credits) = &details.aggregate_credits else {
        return Vec::new();
    };
    let mut cast: Vec<_> = credits
        .cast
        .iter()
        .filter(|member| member.name.as_deref().is_some_and(|name| !name.is_empty()))
        .collect();
    cast.sort_by_key(|member| member.order.unwrap_or(i32::MAX));
    cast.into_iter()
        .take(MOST_ACTORS)
        .map(|member| {
            let character = member
                .roles
                .iter()
                .max_by_key(|role| role.episode_count.unwrap_or(0))
                .and_then(|role| role.character.clone())
                .unwrap_or_default();
            let images: Vec<Value> = member
                .profile_path
                .iter()
                .map(|path| cover("headshot", path))
                .collect();
            json!({"name": member.name, "character": character, "images": images})
        })
        .collect()
}

/// TMDB status text → API v5 `SeriesStatusType`.
fn series_status(status: &str) -> SeriesStatus {
    match status {
        "Ended" | "Canceled" => SeriesStatus::Ended,
        "In Production" | "Planned" | "Pilot" => SeriesStatus::Upcoming,
        _ => SeriesStatus::Continuing,
    }
}

fn new_episode(episode: &Episode, is_series_finale: bool) -> NewEpisode {
    let finale_type = match episode.episode_type.as_deref() {
        Some("finale") if is_series_finale => Some("series"),
        Some("finale") => Some("season"),
        Some("mid_season") => Some("midseason"),
        _ => None,
    };
    NewEpisode {
        title: episode.name.clone().filter(|name| !name.is_empty()),
        overview: episode.overview.clone().filter(|text| !text.is_empty()),
        air_date: parse_date(episode.air_date.as_deref()),
        // TMDB has dates but no air times; the UTC moment stays unknown.
        air_date_utc: None,
        runtime: episode.runtime,
        finale_type: finale_type.map(str::to_owned),
        images: episode
            .still_path
            .iter()
            .map(|path| cover("screenshot", path))
            .collect(),
        ratings: episode
            .vote_average
            .filter(|_| episode.vote_count.unwrap_or(0) > 0)
            .map(|value| json!({"votes": episode.vote_count.unwrap_or(0), "value": value})),
    }
}

/// TMDB id of the last episode of the last regular (non-zero) season.
fn last_regular_episode(seasons: &[SeasonDetails]) -> Option<i64> {
    let season = seasons
        .iter()
        .filter(|season| season.season_number > 0)
        .max_by_key(|season| season.season_number)?;
    season
        .episodes
        .iter()
        .max_by_key(|episode| episode.episode_number)
        .map(|episode| episode.id)
}

pub(crate) fn parse_date(text: Option<&str>) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(text?.trim(), "%Y-%m-%d").ok()
}

/// Lowercase without a leading article, for sorting. Approximates Sonarr's
/// `SeriesTitleNormalizer`; the parser step ports the exact rules.
pub(crate) fn sort_title(title: &str) -> String {
    let lower = title.to_lowercase();
    for article in ["the ", "a ", "an "] {
        if let Some(rest) = lower.strip_prefix(article) {
            return rest.to_owned();
        }
    }
    lower
}

/// Letters and digits only, lowercase, for matching release names. Approximates
/// Sonarr's `Parser.CleanSeriesTitle`; the parser step ports the exact rules.
pub(crate) fn clean_title(title: &str) -> String {
    let mut clean = String::with_capacity(title.len());
    for character in title.chars() {
        if character.is_alphanumeric() {
            clean.extend(character.to_lowercase());
        }
    }
    clean
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tmdb::models::{GroupEpisode, GroupSeason};

    #[test]
    fn statuses_map_to_api_v5() {
        assert_eq!(series_status("Returning Series"), SeriesStatus::Continuing);
        assert_eq!(series_status("Canceled"), SeriesStatus::Ended);
        assert_eq!(series_status("Planned"), SeriesStatus::Upcoming);
    }

    #[test]
    fn titles_are_normalized() {
        assert_eq!(sort_title("The Office"), "office");
        assert_eq!(
            clean_title("Kim Possible: The Movie!"),
            "kimpossiblethemovie"
        );
    }

    fn stored(id: i32, tmdb_id: &str, numbers: Option<(i32, i32)>) -> TmdbEpisode {
        TmdbEpisode {
            id,
            tmdb_id: tmdb_id.to_owned(),
            season_number: numbers.map(|(season, _)| season),
            episode_number: numbers.map(|(_, episode)| episode),
        }
    }

    fn season(number: i32, episodes: &[(i64, i32)]) -> SeasonDetails {
        let episodes: Vec<_> = episodes
            .iter()
            .map(|(id, episode)| json!({"id": id, "season_number": number, "episode_number": episode}))
            .collect();
        serde_json::from_value(json!({"season_number": number, "episodes": episodes}))
            .expect("a season")
    }

    #[test]
    fn a_new_tmdb_id_takes_over_the_gone_episode_at_its_number() {
        let stored = [
            stored(1, "101", Some((1, 1))),
            stored(2, "102", Some((1, 2))),
            // Kept for its file earlier: no aired number, never paired.
            stored(3, "103", None),
            stored(4, "104", Some((1, 4))),
        ];
        // 102 re-created as 202 at 1x02; 104 gone with nothing at 1x04; 205
        // is new at 1x05; 101 is still there.
        let seasons = [season(1, &[(101, 1), (202, 2), (205, 5)])];
        let paired = rekeys(&stored, &seasons);
        let shape: Vec<_> = paired.iter().map(|(new, old)| (*new, old.id)).collect();
        assert_eq!(shape, vec![(202, 2)]);
    }

    #[test]
    fn a_still_listed_episode_is_never_taken_over() {
        // TMDB renumbered 101 to 1x02 and put a new 201 at its old 1x01.
        let stored = [stored(1, "101", Some((1, 1)))];
        let seasons = [season(1, &[(201, 1), (101, 2)])];
        assert!(rekeys(&stored, &seasons).is_empty(), "101 is matched by id");
    }

    #[test]
    fn an_empty_season_keeps_its_episodes_and_an_empty_show_all() {
        let stored = [
            stored(1, "101", Some((1, 1))),
            stored(2, "201", Some((2, 1))),
            stored(3, "103", None),
        ];
        let partial = [season(1, &[(101, 1)]), season(2, &[])];
        let empty = kept_from_empty_answer(&stored, &partial);
        assert!(!empty.whole_show, "season 1 has episodes");
        let ids: Vec<_> = empty.episodes.iter().map(|episode| episode.id).collect();
        assert_eq!(ids, vec![2], "season 2's");

        let empty = kept_from_empty_answer(&stored, &[]);
        assert!(empty.whole_show, "no season at all");
        assert_eq!(empty.episodes.len(), 3, "every one");

        let nothing_stored = kept_from_empty_answer(&[], &[]);
        assert!(!nothing_stored.whole_show, "a new series keeps nothing");
    }

    #[test]
    fn absolute_groups_number_across_seasons_and_skip_repeats_and_specials() {
        let group = EpisodeGroup {
            id: "g".to_owned(),
            name: None,
            group_type: 2,
            groups: vec![
                GroupSeason {
                    name: Some("Part 2".to_owned()),
                    order: 2,
                    episodes: vec![GroupEpisode { id: 30, order: 0 }],
                },
                GroupSeason {
                    name: Some("Part 1".to_owned()),
                    order: 1,
                    episodes: vec![
                        GroupEpisode { id: 20, order: 1 },
                        GroupEpisode { id: 10, order: 0 },
                        GroupEpisode { id: 10, order: 2 },
                    ],
                },
                GroupSeason {
                    name: None,
                    order: 0,
                    episodes: vec![GroupEpisode { id: 40, order: 0 }],
                },
            ],
        };
        let ours = HashMap::from([(10, 1), (20, 2), (30, 3), (40, 4)]);
        let (entries, seasons) = group_entries(9, &group, &ours);
        let shape: Vec<_> = entries
            .iter()
            .map(|e| {
                (
                    e.episode_id,
                    e.season_number,
                    e.episode_number,
                    e.absolute_number,
                )
            })
            .collect();
        assert_eq!(
            shape,
            vec![
                (4, 0, 1, None),
                (1, 1, 1, Some(1)),
                (2, 1, 2, Some(2)),
                (3, 2, 1, Some(3))
            ]
        );
        assert_eq!(seasons.len(), 3);
    }

    #[test]
    fn a_repeated_season_order_is_numbered_past_the_highest() {
        // Monogatari's "Order by original author" lists order 2 twice.
        let season = |name: &str, order, id| GroupSeason {
            name: Some(name.to_owned()),
            order,
            episodes: vec![GroupEpisode { id, order: 0 }],
        };
        let group = EpisodeGroup {
            id: "g".to_owned(),
            name: None,
            group_type: 6,
            groups: vec![
                season("One", 1, 10),
                season("Two", 2, 20),
                season("Three", 3, 30),
                season("Two again", 2, 40),
            ],
        };
        let ours = HashMap::from([(10, 1), (20, 2), (30, 3), (40, 4)]);
        let (entries, seasons) = group_entries(9, &group, &ours);
        let numbers: Vec<_> = seasons
            .iter()
            .map(|s| (s.season_number, s.title.clone().unwrap_or_default()))
            .collect();
        assert_eq!(
            numbers,
            vec![
                (1, "One".to_owned()),
                (2, "Two".to_owned()),
                (4, "Two again".to_owned()),
                (3, "Three".to_owned())
            ]
        );
        let shape: Vec<_> = entries
            .iter()
            .map(|e| (e.episode_id, e.season_number, e.episode_number))
            .collect();
        assert_eq!(shape, vec![(1, 1, 1), (2, 2, 1), (4, 4, 1), (3, 3, 1)]);
    }
}
