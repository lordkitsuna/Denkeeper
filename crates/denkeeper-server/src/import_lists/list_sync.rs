//! `ImportListSync` (upstream's `ImportListSyncCommand` and
//! `ImportListSyncService.ProcessListItems`): the lists' items are matched
//! to TMDB series; new ones are added with their list's options, ones in
//! the library are tagged, excluded ones are left.

use std::collections::{BTreeSet, HashMap};

use denkeeper_db::commands::{Command, CommandError, HandlerResult, Trigger};
use denkeeper_db::import_lists::{self, ExclusionRow, ImportListRow, LibrarySeries};
use denkeeper_db::library::{MonitorType, PendingAdd, SeasonChoice, SeriesType};
use denkeeper_db::sqlx::PgPool;
use denkeeper_metadata::musicbrainz::mb_client::MusicBrainzClient;
use denkeeper_metadata::tmdb::{TmdbClient, TmdbError};
use serde_json::Value;

use crate::folders::Folders;
use crate::import_lists::list_fetch::{self, Due, ListedItem};
use crate::import_lists::{library_clean, list_tags};
use crate::series_adding::{self, AddChoices, AddError};

const NO_TMDB_KEY: &str =
    "No TMDB API key configured: set [metadata] tmdb_api_key or DENKEEPER_TMDB_API_KEY";

fn database(error: denkeeper_db::sqlx::Error) -> CommandError {
    CommandError::new(format!("Database error: {error}"))
}

/// The command's `name` argument in any letter case: `definitionId`
/// names a show list, `movieDefinitionId` a movie list (D161),
/// `musicDefinitionId` a music list (D177); each is synced now, alone.
fn argument_id(body: &Value, name: &str) -> Option<i32> {
    body.as_object()?
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .and_then(|(_, value)| value.as_i64())
        .and_then(|id| i32::try_from(id).ok())
        .filter(|id| *id > 0)
}

/// Runs `ImportListSync`: Sonarr's, Radarr's and Lidarr's command share
/// the name, so one run syncs every library's lists unless the body
/// names one list (D161, D177). The music lists need MusicBrainz, the
/// others TMDB.
///
/// # Errors
/// Without TMDB when no music list synced either, or on a database
/// error.
pub async fn import_list_sync(
    pool: &PgPool,
    tmdb: Option<&TmdbClient>,
    musicbrainz: Option<&MusicBrainzClient>,
    folders: &Folders,
    command: &Command,
) -> HandlerResult {
    let show_id = argument_id(&command.body, "definitionId");
    let movie_id = argument_id(&command.body, "movieDefinitionId");
    let music_id = argument_id(&command.body, "musicDefinitionId");
    let music = match musicbrainz {
        Some(client) if show_id.is_none() && movie_id.is_none() => {
            crate::music_import_lists::sync_music_lists(pool, client, music_id).await?
        }
        _ => None,
    };
    let (shows, movies) = if music_id.is_some() {
        (None, None)
    } else if tmdb.is_none() && music.is_some() {
        // The music lists synced; only the others need TMDB.
        tracing::warn!("{NO_TMDB_KEY}: the shows' and movies' lists aren't synced");
        (None, None)
    } else {
        let tmdb = tmdb.ok_or_else(|| CommandError::new(NO_TMDB_KEY.to_owned()))?;
        let shows = if movie_id.is_some() {
            None
        } else {
            sync_shows(pool, tmdb, show_id).await?
        };
        let movies = if show_id.is_some() {
            None
        } else {
            crate::movie_import_lists::sync_movie_lists(pool, folders, tmdb, movie_id).await?
        };
        (shows, movies)
    };
    let mut found = 0;
    let mut parts = Vec::new();
    if let Some((items, added)) = shows {
        found += items;
        parts.push(format!("Series added: {added}"));
    }
    if let Some(movies) = movies {
        found += movies.found;
        parts.push(format!("Movies added: {}", movies.added));
    }
    if let Some(music) = music {
        found += music.found;
        parts.push(format!(
            "Artists added: {}, Albums added: {}",
            music.artists_added, music.albums_added
        ));
    }
    Ok(Some(if parts.is_empty() {
        "No import lists with automatic add enabled".to_owned()
    } else {
        format!(
            "Import List Sync Completed. Items found: {found}, {}",
            parts.join(", ")
        )
    }))
}

/// The shows' lists: the one `definition_id` names, or every list with
/// automatic add. `None` when there is none; else the items found and the
/// series added.
async fn sync_shows(
    pool: &PgPool,
    tmdb: &TmdbClient,
    definition_id: Option<i32>,
) -> Result<Option<(usize, usize)>, CommandError> {
    let lists = import_lists::import_lists(pool).await.map_err(database)?;
    // Upstream's `SyncList` fetches the one list whatever its automatic
    // add; `SyncAll` only lists with it on (`ProcessListItems` skips the
    // other items either way).
    let (chosen, due): (Vec<ImportListRow>, Due) = match definition_id {
        Some(id) => (
            lists.iter().filter(|row| row.id == id).cloned().collect(),
            Due::Now,
        ),
        None => (
            lists
                .iter()
                .filter(|row| row.definition.enable_automatic_add)
                .cloned()
                .collect(),
            Due::ByInterval,
        ),
    };
    if chosen.is_empty() {
        return Ok(None);
    }
    let items = list_fetch::fetch(pool, &chosen, due)
        .await
        .map_err(database)?;
    let added = process(pool, tmdb, &lists, &items).await?;
    list_tags::remove_tags_from_series_not_on_lists(pool, &lists)
        .await
        .map_err(database)?;
    library_clean::try_clean_library(pool, &lists)
        .await
        .map_err(database)?;
    Ok(Some((items.len(), added)))
}

/// A series to add, from the first list that has it.
struct Pending {
    list: ImportListRow,
    tmdb_id: i64,
    tvdb_id: i32,
    title: String,
    seasons: Vec<SeasonChoice>,
    tags: BTreeSet<i32>,
}

/// The library series an item is, by any id both have.
fn in_library<'a>(
    library: &'a [LibrarySeries],
    tvdb_id: i32,
    tmdb_id: i64,
    imdb_id: Option<&str>,
) -> Option<&'a LibrarySeries> {
    library.iter().find(|series| {
        (tvdb_id > 0 && series.tvdb_id == Some(tvdb_id))
            || (tmdb_id > 0 && series.tmdb_id.map(i64::from) == Some(tmdb_id))
            || imdb_id.is_some_and(|id| !id.is_empty() && series.imdb_id.as_deref() == Some(id))
    })
}

fn is_excluded(exclusions: &[ExclusionRow], tvdb_id: i32, tmdb_id: i64) -> bool {
    exclusions.iter().any(|exclusion| {
        (tvdb_id > 0 && exclusion.tvdb_id == Some(tvdb_id))
            || (tmdb_id > 0 && exclusion.tmdb_id.map(i64::from) == Some(tmdb_id))
    })
}

/// The TMDB series an item is: its TMDB id, else TMDB's match for its
/// TVDB, then its IMDb id. `None` when TMDB knows none.
async fn tmdb_id(
    tmdb: &TmdbClient,
    item: &denkeeper_importlists::ImportListItem,
) -> Result<Option<i64>, TmdbError> {
    if item.tmdb_id > 0 {
        return Ok(Some(i64::from(item.tmdb_id)));
    }
    let mut lookups: Vec<(String, &str)> = Vec::new();
    if item.tvdb_id > 0 {
        lookups.push((item.tvdb_id.to_string(), "tvdb_id"));
    }
    if let Some(imdb) = item.imdb_id.as_deref().filter(|id| !id.trim().is_empty()) {
        lookups.push((imdb.trim().to_owned(), "imdb_id"));
    }
    for (id, source) in lookups {
        match tmdb.find(&id, source).await {
            Ok(found) => {
                if let Some(first) = found.tv_results.first() {
                    return Ok(Some(first.id));
                }
            }
            Err(TmdbError::NotFound(_)) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(None)
}

/// How long TMDB's "no series" for an item stands before it is asked
/// again: lists are fetched as often as every 5 minutes (D47).
const LOOKUP_RETRY: chrono::Duration = chrono::Duration::days(1);

/// A TMDB answer this run, for the same ids on another list.
struct Answer {
    tvdb_id: i32,
    imdb_id: Option<String>,
    tmdb_id: Option<i64>,
}

/// The TMDB series an item is: given by the list, matched earlier (kept
/// with the stored items), answered this run for another list, or asked
/// now. A match or a miss is stored; a miss isn't asked again for
/// [`LOOKUP_RETRY`]. `None` when there is no match (logged).
///
/// # Errors
/// The database's.
async fn matched(
    pool: &PgPool,
    tmdb: &TmdbClient,
    listed: &ListedItem,
    answers: &mut Vec<Answer>,
) -> Result<Option<i64>, CommandError> {
    let item = &listed.item;
    let title = &item.title;
    let stored = &listed.stored;
    if stored.tmdb_id > 0 {
        return Ok(Some(i64::from(stored.tmdb_id)));
    }
    if stored
        .tmdb_lookup_failed_at
        .is_some_and(|failed| failed + LOOKUP_RETRY > chrono::Utc::now())
    {
        tracing::debug!(%title, "Rejected, TMDB knew no series for it recently");
        return Ok(None);
    }
    let imdb_id = item.imdb_id.clone().filter(|id| !id.trim().is_empty());
    let earlier = answers
        .iter()
        .find(|answer| answer.tvdb_id == item.tvdb_id && answer.imdb_id == imdb_id);
    let found = match earlier {
        Some(answer) => answer.tmdb_id,
        None => match tmdb_id(tmdb, item).await {
            Ok(found) => {
                answers.push(Answer {
                    tvdb_id: item.tvdb_id,
                    imdb_id: imdb_id.clone(),
                    tmdb_id: found,
                });
                match found.and_then(|id| i32::try_from(id).ok()) {
                    Some(id) => {
                        import_lists::set_item_tmdb_id(pool, item.tvdb_id, imdb_id.as_deref(), id)
                            .await
                            .map_err(database)?;
                    }
                    None => {
                        import_lists::set_item_lookup_failed(
                            pool,
                            item.tvdb_id,
                            imdb_id.as_deref(),
                        )
                        .await
                        .map_err(database)?;
                    }
                }
                found
            }
            Err(error) => {
                // Not stored: TMDB failing says nothing about the item.
                tracing::warn!(%title, %error, "TMDB failed matching a list item");
                return Ok(None);
            }
        },
    };
    if found.is_none() {
        tracing::debug!(%title, "Rejected, unable to find the series on TMDB");
    }
    Ok(found)
}

/// Upstream's `ProcessListItems`; returns how many series were added.
async fn process(
    pool: &PgPool,
    tmdb: &TmdbClient,
    lists: &[ImportListRow],
    items: &[ListedItem],
) -> Result<usize, CommandError> {
    if items.is_empty() {
        tracing::info!("No list items to process");
        return Ok(0);
    }
    tracing::info!(count = items.len(), "Processing list items");
    let exclusions = import_lists::exclusions(pool).await.map_err(database)?;
    let library = import_lists::library_series(pool).await.map_err(database)?;
    let mut pending: Vec<Pending> = Vec::new();
    let mut tags_for_existing: HashMap<i32, BTreeSet<i32>> = HashMap::new();
    let mut answers: Vec<Answer> = Vec::new();
    for listed in items {
        let Some(list) = lists.iter().find(|row| row.id == listed.import_list_id) else {
            continue;
        };
        if !list.definition.enable_automatic_add {
            continue;
        }
        let item = &listed.item;
        let title = &item.title;
        let known = in_library(
            &library,
            item.tvdb_id,
            listed.stored.tmdb_id.max(item.tmdb_id).into(),
            item.imdb_id.as_deref(),
        );
        if let Some(series) = known {
            queue_tags(list, series.id, &mut tags_for_existing);
            tracing::debug!(%title, "Rejected, series exists in database");
            continue;
        }
        if is_excluded(&exclusions, item.tvdb_id, item.tmdb_id.into()) {
            tracing::debug!(%title, "Rejected due to list exclusion");
            continue;
        }
        let tmdb_id = match matched(pool, tmdb, listed, &mut answers).await? {
            Some(id) => id,
            None => continue,
        };
        if let Some(series) = in_library(&library, 0, tmdb_id, None) {
            queue_tags(list, series.id, &mut tags_for_existing);
            continue;
        }
        if is_excluded(&exclusions, 0, tmdb_id) {
            tracing::debug!(%title, "Rejected due to list exclusion");
            continue;
        }
        if let Some(known) = pending.iter_mut().find(|known| known.tmdb_id == tmdb_id) {
            known.tags.extend(list.definition.tags.iter().copied());
            continue;
        }
        pending.push(Pending {
            list: list.clone(),
            tmdb_id,
            tvdb_id: item.tvdb_id,
            title: title.clone(),
            seasons: item
                .seasons
                .iter()
                .map(|season| SeasonChoice {
                    season_number: season.season_number,
                    monitored: season.monitored,
                })
                .collect(),
            tags: list.definition.tags.iter().copied().collect(),
        });
    }
    let mut added = 0;
    for series in &pending {
        if add(pool, tmdb, &exclusions, series).await {
            added += 1;
        }
    }
    list_tags::tag_existing(pool, &library, &tags_for_existing)
        .await
        .map_err(database)?;
    tracing::info!(items = items.len(), added, "Import List Sync Completed");
    Ok(added)
}

/// Upstream's `QueueTagsOnPendingSeries`.
fn queue_tags(list: &ImportListRow, series_id: i32, queued: &mut HashMap<i32, BTreeSet<i32>>) {
    if list.definition.tag_existing == "none" || list.definition.tags.is_empty() {
        return;
    }
    queued
        .entry(series_id)
        .or_default()
        .extend(list.definition.tags.iter().copied());
}

fn choices(series: &Pending) -> AddChoices {
    let options = &series.list.definition;
    let monitor = if series.seasons.is_empty() {
        denkeeper_api::parse_monitor(&options.should_monitor).unwrap_or(MonitorType::All)
    } else {
        // Seasons from the list decide; upstream then skips the rules.
        MonitorType::Skip
    };
    AddChoices {
        path: String::new(),
        root_folder_path: options.root_folder_path.clone(),
        tvdb_id: series.tvdb_id.max(0).into(),
        series_type: denkeeper_api::parse_series_type(&options.series_type)
            .unwrap_or(SeriesType::Standard),
        quality_profile_id: options.quality_profile_id,
        monitored: options.should_monitor != "none",
        season_folder: options.season_folder,
        monitor_new_items: options.monitor_new_items.clone(),
        use_scene_numbering: false,
        tags: series.tags.iter().copied().collect(),
        pending: PendingAdd {
            monitor,
            ignore_episodes_with_files: false,
            ignore_episodes_without_files: false,
            search_for_missing_episodes: options.search_for_missing_episodes,
            search_for_cutoff_unmet_episodes: false,
            seasons: series.seasons.clone(),
            season_type: "official".to_owned(),
        },
        trigger: Trigger::Unspecified,
    }
}

/// Adds one series; `false` when it wasn't (logged).
async fn add(
    pool: &PgPool,
    tmdb: &TmdbClient,
    exclusions: &[ExclusionRow],
    series: &Pending,
) -> bool {
    let title = &series.title;
    let details = match tmdb.tv_details(series.tmdb_id).await {
        Ok(details) => details,
        Err(error) => {
            tracing::warn!(%title, tmdb_id = series.tmdb_id, %error, "TMDB failed for a list item");
            return false;
        }
    };
    let tvdb_id = details
        .external_ids
        .as_ref()
        .and_then(|ids| ids.tvdb_id)
        .and_then(|id| i32::try_from(id).ok())
        .unwrap_or(0);
    if is_excluded(exclusions, tvdb_id, 0) {
        tracing::debug!(%title, "Rejected due to list exclusion");
        return false;
    }
    match series_adding::add_series(pool, &details, &choices(series)).await {
        Ok(added) => {
            tracing::info!(list = %series.list.definition.name, title = %added.title, "series added from import list");
            true
        }
        Err(AddError::Exists) => false,
        Err(error) => {
            tracing::warn!(list = %series.list.definition.name, %title, %error, "could not add a list's series");
            false
        }
    }
}
