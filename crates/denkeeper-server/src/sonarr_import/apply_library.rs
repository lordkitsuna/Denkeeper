//! Applying the plan's series (D35, step 11d): each is added with Sonarr's
//! settings and refreshed from TMDB, then gets Sonarr's season and episode
//! monitoring and its files, through the episodes `episode_match` pairs.
//!
//! Sonarr's TMDB id can be stale (TMDB merges duplicates); when TMDB no
//! longer has it, the series is found again by its TVDB, then IMDb, id.
//!
//! A series is one unit: if adding or refreshing it fails, the log says so
//! and the next goes on.

use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisodeFile, NewSeries, SeriesChoices,
    SeriesType,
};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::lookup_series;
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use denkeeper_parser::quality::{Quality, QualityModel, Revision};

use super::apply_settings::{IdMap, ImportLog};
use super::dry_run::ImportError;
use super::episode_match::match_episodes;
use super::import_plan::{Action, ImportPlan};
use super::sonarr_model::{SonarrData, SonarrEpisodeFile, SonarrSeries, SonarrSeriesType};

/// Adds every series the plan creates. Without TMDB nothing can be added.
pub async fn apply_library(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    data: &SonarrData,
    plan: &ImportPlan,
    ids: &IdMap,
    log: &mut ImportLog,
) -> Result<(), ImportError> {
    let creates: Vec<_> = plan
        .series
        .iter()
        .filter(|series| series.item.action == Action::Create)
        .collect();
    if creates.is_empty() {
        return Ok(());
    }
    let Some(tmdb) = tmdb else {
        log.failed(format!(
            "{} series: adding needs a TMDB key ([metadata] tmdb_api_key)",
            creates.len()
        ));
        return Ok(());
    };
    let fallback_profile = denkeeper_db::profiles::quality_profiles(pool)
        .await?
        .first()
        .map(|profile| (profile.id, profile.name.clone()));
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
        let target = SeriesToAdd {
            series,
            tmdb_id,
            quality_profile_id: profile,
        };
        if let Err(reason) = add_series(pool, tmdb, data, ids, &target, log).await {
            log.failed(format!("{}: {reason}", series.title));
        }
    }
    Ok(())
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

async fn add_series(
    pool: &PgPool,
    tmdb: &TmdbClient,
    data: &SonarrData,
    ids: &IdMap,
    target: &SeriesToAdd<'_>,
    log: &mut ImportLog,
) -> Result<(), String> {
    let SeriesToAdd {
        series,
        tmdb_id,
        quality_profile_id,
    } = *target;
    let details = match tmdb.tv_details(tmdb_id).await {
        Ok(details) => details,
        Err(TmdbError::NotFound(_)) => {
            let (found, by) = find_again(tmdb, series).await.ok_or_else(|| {
                format!("TMDB has no series {tmdb_id}, and none with its TVDB or IMDb id")
            })?;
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
    let database = |error: denkeeper_db::sqlx::Error| error.to_string();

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
    transaction.commit().await.map_err(database)?;

    // Episodes and orderings, as an added series gets them.
    denkeeper_metadata::refresh_series(pool, tmdb, series_id)
        .await
        .map_err(|error| {
            format!("added, but refreshing from TMDB failed ({error}); refresh it to finish")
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

    let mut linked = 0;
    let mut left = 0;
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
        let coverage: Vec<Coverage> = held
            .into_iter()
            .flatten()
            .map(|episode_id| Coverage {
                episode_id,
                part: 0,
            })
            .collect();
        let mut connection = pool.acquire().await.map_err(database)?;
        match library::insert_episode_file(
            &mut connection,
            &NewEpisodeFile {
                series_id,
                relative_path: relative_path.clone(),
                size: file.size,
                scene_name: file.scene_name.clone(),
                release_group: file.release_group.clone(),
                quality: file_quality(file),
            },
            &coverage,
        )
        .await
        {
            Ok(_) => linked += 1,
            Err(_) => left += 1,
        }
    }

    let mut line = format!(
        "{} added: {} of {} episodes matched",
        metadata.title,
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
    log.done(line);
    Ok(())
}

/// Sonarr's file quality as Denkeeper stores it: the quality model's JSON.
fn file_quality(file: &SonarrEpisodeFile) -> serde_json::Value {
    let mut model = QualityModel::new(Quality::by_id(file.quality_id).unwrap_or(Quality::UNKNOWN));
    model.revision = Revision {
        version: file.revision_version,
        real: file.revision_real,
        is_repack: file.revision_is_repack,
    };
    serde_json::to_value(model).unwrap_or_default()
}
