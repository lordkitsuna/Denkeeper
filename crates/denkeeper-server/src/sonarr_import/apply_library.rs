//! Applying the plan's series (D35, step 11d): each is added with Sonarr's
//! settings and refreshed from TMDB, then gets Sonarr's season and episode
//! monitoring and its files, through the episodes `episode_match` pairs.
//!
//! Sonarr's TMDB id can be stale (TMDB merges duplicates); when TMDB no
//! longer has it, the series is found again by its TVDB, then IMDb, id.
//!
//! A series is one unit: if adding or refreshing it fails, the log says so
//! and the next goes on. An import from the page stages its series
//! ([`stage_library`]) and the background job adds them ([`add_staged`],
//! D194); the command line adds them there and then.

use denkeeper_db::library::{
    self, Coverage, ExternalProvider, ImportedFile, MetadataProvider, NewSeries, SeriesChoices,
    SeriesType,
};
use std::collections::HashMap;

use denkeeper_db::commands::command_names;
use denkeeper_db::imports::{ClaimedItem, ItemStep};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::lookup_series;
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use denkeeper_parser::language::Language;
use denkeeper_parser::quality::{Quality, QualityModel, Revision};

use super::apply_settings::IdMap;
use super::episode_match::match_episodes;
use super::import_plan::ImportPlan;
use super::sonarr_model::{
    SonarrData, SonarrEpisode, SonarrEpisodeFile, SonarrSeries, SonarrSeriesType,
};
use crate::import_job::library_job::{ItemPlace, ItemResult};
use crate::upstream_import::import_error::ImportError;
use crate::upstream_import::import_log::ImportLog;
use crate::upstream_import::plan_item::Action;

/// One series staged for adding (D194, 22c): Sonarr's, the TMDB series it
/// becomes, its quality profile here, its episodes and files as Sonarr
/// has them, and Sonarr's tags as Denkeeper's.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StagedSeries {
    pub series: SonarrSeries,
    pub tmdb_id: i64,
    pub quality_profile_id: i32,
    pub episodes: Vec<SonarrEpisode>,
    pub files: Vec<SonarrEpisodeFile>,
    pub tags: HashMap<i32, i32>,
}

/// Adds every series the plan creates, one after another. Without TMDB
/// nothing can be added.
pub async fn apply_library(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let staged = stage_library(pool, tmdb.is_some(), data, plan, ids, log).await?;
    let Some(tmdb) = tmdb else {
        return Ok(());
    };
    for series in staged {
        add_staged_series(pool, tmdb, series, ItemPlace::INLINE)
            .await
            .into_log(log);
    }
    Ok(())
}

/// The series the plan creates, each with what adding it needs. Without
/// TMDB (`has_tmdb` false) there are none, and the log says why; a
/// series whose profile wasn't imported gets the first, and the log says
/// so.
///
/// # Errors
/// The database's.
pub async fn stage_library(
    pool: &PgPool,
    has_tmdb: bool,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) -> Result<Vec<StagedSeries>, ImportError> {
    let creates: Vec<_> = plan
        .series
        .iter()
        .filter(|series| series.item.action == Action::Create)
        .collect();
    if creates.is_empty() {
        return Ok(Vec::new());
    }
    if !has_tmdb {
        log.failed(format!(
            "{} series: adding needs a TMDB key ([metadata] tmdb_api_key)",
            creates.len()
        ));
        return Ok(Vec::new());
    }
    let fallback_profile = denkeeper_db::profiles::quality_profiles(pool)
        .await?
        .first()
        .map(|profile| (profile.id, profile.name.clone()));
    let mut staged = Vec::new();
    for planned in creates {
        let (Some(series), Some(tmdb_id)) = (
            data.series
                .iter()
                .find(|series| series.id == planned.sonarr_id),
            planned.tmdb_id,
        ) else {
            continue;
        };
        let profile = match series
            .quality_profile_id
            .and_then(|id| ids.quality_profiles.get(&id))
        {
            Some(id) => *id,
            None => match &fallback_profile {
                Some((id, name)) => {
                    log.done(format!(
                        "{}: its quality profile wasn't imported; using {name}",
                        series.title
                    ));
                    *id
                }
                None => {
                    log.failed(format!("{}: there is no quality profile", series.title));
                    continue;
                }
            },
        };
        staged.push(StagedSeries {
            series: series.clone(),
            tmdb_id,
            quality_profile_id: profile,
            episodes: data
                .episodes
                .iter()
                .filter(|episode| episode.series_id == series.id)
                .cloned()
                .collect(),
            files: data
                .episode_files
                .iter()
                .filter(|file| file.series_id == series.id)
                .cloned()
                .collect(),
            tags: ids.tags.clone(),
        });
    }
    Ok(staged)
}

/// Adds one series staged by [`stage_library`] and kept as JSON: the
/// background job's unit. An item an earlier try added goes on from the
/// step it reached, on the series that try made; one already in
/// Denkeeper otherwise (added outside this import) is left as it is.
pub async fn add_staged(pool: &PgPool, tmdb: &TmdbClient, item: &ClaimedItem) -> ItemResult {
    let staged: StagedSeries = match serde_json::from_value(item.payload.clone()) {
        Ok(staged) => staged,
        Err(error) => return ItemResult::failed(format!("its staged data is unreadable: {error}")),
    };
    let place = ItemPlace::of(item);
    if place.step == ItemStep::Finished {
        return ItemResult::done(format!(
            "{}: an earlier try finished adding it",
            staged.series.title
        ));
    }
    if place.resumed().is_none() {
        match library::series_by_external_id(
            pool,
            ExternalProvider::Tmdb,
            &staged.tmdb_id.to_string(),
        )
        .await
        {
            Ok(Some(_)) => {
                return ItemResult::done(format!(
                    "{}: already in Denkeeper (added outside this import); rescan it for files it lacks",
                    staged.series.title
                ));
            }
            Ok(None) => {}
            Err(error) => return ItemResult::failed(format!("{}: {error}", staged.series.title)),
        }
    }
    add_staged_series(pool, tmdb, staged, place).await
}

/// Adds one staged series from `place`'s step; its log lines and
/// failures.
async fn add_staged_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    staged: StagedSeries,
    place: ItemPlace,
) -> ItemResult {
    let data = SonarrData {
        episodes: staged.episodes,
        episode_files: staged.files,
        ..SonarrData::default()
    };
    let ids = IdMap {
        tags: staged.tags,
        ..IdMap::default()
    };
    let target = SeriesToAdd {
        series: &staged.series,
        tmdb_id: staged.tmdb_id,
        quality_profile_id: staged.quality_profile_id,
    };
    let mut log = ImportLog::default();
    if let Err(reason) = add_series(pool, tmdb, &data, &ids, &target, place, &mut log).await {
        log.failed(format!("{}: {reason}", staged.series.title));
    }
    ItemResult::from_log(log)
}

/// The TMDB series a Sonarr series' TVDB or IMDb id leads to, and which id
/// found it.
async fn find_again(tmdb: &TmdbClient, series: &SonarrSeries) -> Option<(i64, &'static str)> {
    let terms = [
        series.tvdb_id.map(|id| (format!("tvdb:{id}"), "TVDB")),
        series
            .imdb_id
            .as_ref()
            .map(|id| (format!("imdb:{id}"), "IMDb")),
    ];
    for (term, by) in terms.into_iter().flatten() {
        if let Ok(candidates) = lookup_series(tmdb, &term).await
            && let Some(candidate) = candidates.first()
        {
            return Some((candidate.tmdb_id, by));
        }
    }
    None
}

/// One series to add: Sonarr's, the TMDB series it becomes, and the
/// quality profile it gets here.
struct SeriesToAdd<'a> {
    series: &'a SonarrSeries,
    tmdb_id: i64,
    quality_profile_id: i32,
}

/// Adds the series, or goes on with the one an earlier try made
/// (`place`), then fills it in ([`fill_series`]).
async fn add_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    data: &SonarrData,
    ids: &IdMap,
    target: &SeriesToAdd<'_>,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<(), String> {
    let (series_id, title) = match place.resumed() {
        Some(series_id) => (series_id, target.series.title.clone()),
        None => match insert_series(pool, tmdb, ids, target, place, log).await? {
            Some(added) => added,
            None => return Ok(()),
        },
    };
    fill_series(
        pool,
        tmdb,
        data,
        target.series,
        (series_id, &title),
        place,
        log,
    )
    .await
}

/// The series from TMDB, stored with Sonarr's settings and, in the same
/// transaction, as the item's step. Its id and TMDB's title; `None`
/// (logged) when the series TMDB has now is in Denkeeper already.
async fn insert_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    ids: &IdMap,
    target: &SeriesToAdd<'_>,
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<Option<(i32, String)>, String> {
    let SeriesToAdd {
        series,
        tmdb_id,
        quality_profile_id,
    } = *target;
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    let details = match tmdb.tv_details(tmdb_id).await {
        Ok(details) => details,
        Err(TmdbError::NotFound(_)) => {
            let (found, by) = find_again(tmdb, series).await.ok_or_else(|| {
                format!("TMDB has no series {tmdb_id}, and none with its TVDB or IMDb id")
            })?;
            if library::series_by_external_id(pool, ExternalProvider::Tmdb, &found.to_string())
                .await
                .map_err(database)?
                .is_some()
            {
                log.done(format!(
                    "{}: TMDB no longer has {tmdb_id}; {found}, found by its {by} id, is in Denkeeper already: left as it is",
                    series.title
                ));
                return Ok(None);
            }
            log.done(format!(
                "{}: TMDB no longer has {tmdb_id}; using {found}, found by its {by} id",
                series.title
            ));
            tmdb.tv_details(found)
                .await
                .map_err(|error| format!("TMDB: {error}"))?
        }
        Err(error) => return Err(format!("TMDB: {error}")),
    };
    let metadata = denkeeper_metadata::metadata_from_details(&details);

    let mut transaction = pool.begin().await.map_err(database)?;
    let series_id = library::insert_series(
        &mut transaction,
        &NewSeries {
            title: metadata.title.clone(),
            sort_title: metadata.sort_title.clone(),
            clean_title: metadata.clean_title.clone(),
            title_slug: denkeeper_metadata::title_slug(&metadata.title),
            path: series.path.clone(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: match series.series_type {
                SonarrSeriesType::Standard => SeriesType::Standard,
                SonarrSeriesType::Daily => SeriesType::Daily,
                SonarrSeriesType::Anime => SeriesType::Anime,
            },
            quality_profile_id,
            monitored: series.monitored,
            season_folder: series.season_folder,
        },
    )
    .await
    .map_err(database)?;
    library::set_series_external_id(
        &mut transaction,
        series_id,
        ExternalProvider::Tmdb,
        &details.id.to_string(),
    )
    .await
    .map_err(database)?;
    library::update_series_metadata(&mut transaction, series_id, &metadata)
        .await
        .map_err(database)?;
    library::set_series_choices(
        &mut transaction,
        series_id,
        &SeriesChoices {
            monitor_new_items: if series.monitor_new_seasons {
                "all"
            } else {
                "none"
            }
            .to_owned(),
            use_scene_numbering: false,
            tags: series
                .tags
                .iter()
                .filter_map(|tag| ids.tags.get(tag).copied())
                .collect(),
        },
    )
    .await
    .map_err(database)?;
    if let Some(added) = series.added {
        library::set_series_added(&mut *transaction, series_id, added)
            .await
            .map_err(database)?;
    }
    place
        .mark_added(&mut transaction, series_id)
        .await
        .map_err(database)?;
    transaction.commit().await.map_err(database)?;
    Ok(Some((series_id, metadata.title)))
}

/// An added series' episodes from TMDB, then Sonarr's season and episode
/// monitoring and its files, then its first refresh queued with the
/// item's last step. Each part can run again: a try that stopped or
/// failed after the series went in goes on from here.
async fn fill_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    data: &SonarrData,
    series: &SonarrSeries,
    (series_id, title): (i32, &str),
    place: ItemPlace,
    log: &mut ImportLog,
) -> Result<(), String> {
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();
    if place.resumed().is_some()
        && library::series_library(pool, series_id)
            .await
            .map_err(database)?
            .is_none()
    {
        log.done(format!(
            "{title}: deleted from Denkeeper since an earlier try added it; not added again"
        ));
        return Ok(());
    }
    // Episodes and orderings, as an added series gets them.
    denkeeper_metadata::refresh_series(pool, tmdb, series_id)
        .await
        .map_err(|error| {
            format!(
                "added, but refreshing from TMDB failed ({error}); its monitoring and files come when the import is run again"
            )
        })?;
    let Some(ours) = library::series_library(pool, series_id)
        .await
        .map_err(database)?
    else {
        return Err("added, but it vanished before its episodes were read".to_owned());
    };

    let mut connection = pool.acquire().await.map_err(database)?;
    for (season, monitored) in &series.seasons {
        library::set_season_monitored(&mut connection, series_id, *season, *monitored)
            .await
            .map_err(database)?;
    }
    drop(connection);
    let theirs: Vec<_> = data
        .episodes
        .iter()
        .filter(|episode| episode.series_id == series.id)
        .collect();
    let matches = match_episodes(&theirs, &ours);
    for monitored in [true, false] {
        let episode_ids: Vec<i32> = theirs
            .iter()
            .filter(|episode| episode.monitored == monitored)
            .filter_map(|episode| matches.matched.get(&episode.id).copied())
            .collect();
        library::set_episodes_monitored(pool, &episode_ids, monitored)
            .await
            .map_err(database)?;
    }

    // Files an earlier try stored already.
    let stored: std::collections::HashSet<String> = library::series_files(pool, series_id)
        .await
        .map_err(database)?
        .into_iter()
        .map(|file| file.relative_path)
        .collect();
    let mut linked = 0;
    let mut left = 0;
    let mut failed = 0;
    let files: Vec<&SonarrEpisodeFile> = data
        .episode_files
        .iter()
        .filter(|file| file.series_id == series.id)
        .collect();
    for file in &files {
        let held: Vec<Option<i32>> = theirs
            .iter()
            .filter(|episode| episode.episode_file_id == Some(file.id))
            .map(|episode| matches.matched.get(&episode.id).copied())
            .collect();
        let (Some(relative_path), false, true) = (
            &file.relative_path,
            held.is_empty(),
            held.iter().all(Option::is_some),
        ) else {
            left += 1;
            continue;
        };
        if stored.contains(relative_path) {
            linked += 1;
            continue;
        }
        let coverage: Vec<Coverage> = held
            .into_iter()
            .flatten()
            .map(|episode_id| Coverage {
                episode_id,
                part: 0,
            })
            .collect();
        let item = format!("{title}: file {relative_path}");
        let imported = ImportedFile {
            series_id,
            relative_path: relative_path.clone(),
            size: file.size,
            scene_name: file.scene_name.clone(),
            release_group: file.release_group.clone(),
            original_file_path: file.original_file_path.clone(),
            release_type: file.release_type.clone(),
            indexer_flags: file.indexer_flags,
            // Sonarr doesn't keep a file's indexer.
            indexer: None,
            quality: file_quality(file, &item, log),
            languages: file_languages(file, &item, log),
            // Sonarr's own model isn't copied; a later read fills it.
            media_info: None,
            coverage,
        };
        match store_file(pool, &imported, file.date_added).await {
            Ok(()) => linked += 1,
            Err(error) => {
                failed += 1;
                log.failed(format!(
                    "{item}: storing it failed ({error}); the rescan after its refresh finds it without Sonarr's quality and dates"
                ));
            }
        }
    }

    let mut line = format!(
        "{title} added: {} of {} episodes matched",
        matches.matched.len(),
        theirs.len()
    );
    // Matches by number are the usual case; the others are named.
    let others: Vec<String> = [
        (matches.by_title, "by title"),
        (matches.by_absolute, "by absolute number"),
        (matches.by_air_date, "by air date"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, how)| format!("{count} {how}"))
    .collect();
    if !others.is_empty() {
        line.push_str(&format!(" ({})", others.join(", ")));
    }
    line.push_str(&format!(", {linked} of {} files linked", files.len()));
    if left > 0 {
        line.push_str(&format!(
            "; rescan it to pick up the other {left} from disk"
        ));
    }
    if failed > 0 {
        line.push_str(&format!("; {failed} failed to store"));
    }
    // The rest of an added series' first refresh (covers, scene
    // numbering, auto tags, metadata files and the rescan), as Sonarr's
    // `SeriesAddedHandler` queues it and the Radarr and Lidarr imports
    // do; queued once its episodes and files are in, so the worker's
    // refresh and scan can't race the matching above, and with the
    // item's last step.
    let refresh = crate::command_queue::queued(
        command_names::REFRESH_SERIES,
        serde_json::json!({"seriesIds": [series_id], "isNewSeries": true}),
    );
    let mut transaction = pool.begin().await.map_err(database)?;
    denkeeper_db::commands::push_in(&mut transaction, &refresh)
        .await
        .map_err(database)?;
    place
        .mark_finished(&mut transaction)
        .await
        .map_err(database)?;
    transaction.commit().await.map_err(database)?;
    log.done(line);
    Ok(())
}

/// Stores one of Sonarr's files with its added date, all or nothing.
async fn store_file(
    pool: &PgPool,
    file: &ImportedFile,
    date_added: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<(), denkeeper_db::sqlx::Error> {
    let mut transaction = pool.begin().await?;
    // Nothing replaced: the series was added just now.
    let id = library::replace_episode_files(&mut transaction, &[], file).await?;
    if let Some(date_added) = date_added {
        library::set_episode_file_date_added(&mut *transaction, id, date_added).await?;
    }
    // The coverage's series check is deferred to here (G2).
    transaction.commit().await
}

/// Sonarr's file languages as Denkeeper stores them: `{id, name}` each,
/// as the API shows them. An id Denkeeper doesn't know is left out, with
/// a warning for `item`.
fn file_languages(file: &SonarrEpisodeFile, item: &str, log: &mut ImportLog) -> serde_json::Value {
    let mut languages = Vec::new();
    for id in &file.languages {
        match Language::by_id(*id) {
            Some(language) => languages.push(language),
            None => log.warned(item, "language", id, "not one Denkeeper knows; left out"),
        }
    }
    serde_json::to_value(languages).unwrap_or_default()
}

/// Sonarr's file quality as Denkeeper stores it: the quality model's
/// JSON; one Denkeeper doesn't know becomes Unknown, with a warning for
/// `item`.
fn file_quality(file: &SonarrEpisodeFile, item: &str, log: &mut ImportLog) -> serde_json::Value {
    let quality = Quality::by_id(file.quality_id).unwrap_or_else(|| {
        log.warned(
            item,
            "quality",
            file.quality_id,
            "not one Denkeeper knows; stored as Unknown",
        );
        Quality::UNKNOWN
    });
    let mut model = QualityModel::new(quality);
    model.revision = Revision {
        version: file.revision_version,
        real: file.revision_real,
        is_repack: file.revision_is_repack,
    };
    serde_json::to_value(model).unwrap_or_default()
}
