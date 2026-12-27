//! Adding a series once its TMDB details are known (upstream's
//! `AddSeriesService`): the API's add (D18) and the import list sync (D47)
//! share it.
//!
//! One transaction writes the series, its first metadata, the user's
//! choices and pending add, and queues its refresh; the refresh applies the
//! choices once the episodes exist (`library::apply_pending_add`).

use denkeeper_db::commands::command_names;
use denkeeper_db::commands::{self, CommandFlags, NewCommand, Priority, Trigger};
use denkeeper_db::library::{
    self, ExternalProvider, MetadataProvider, NewSeries, PendingAdd, SeriesChoices, SeriesType,
};
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::tmdb::models::TvDetails;
use serde_json::json;

use crate::disk;
use crate::naming_inputs;

/// What a new series gets besides TMDB's metadata.
#[derive(Debug, Clone)]
pub(crate) struct AddChoices {
    /// The series folder; empty for the root folder plus the series folder
    /// format.
    pub path: String,
    pub root_folder_path: String,
    /// A TVDB id the caller knows, for the folder name when TMDB has none.
    pub tvdb_id: i64,
    pub series_type: SeriesType,
    pub quality_profile_id: i32,
    pub monitored: bool,
    pub season_folder: bool,
    /// `all` or `none`.
    pub monitor_new_items: String,
    pub use_scene_numbering: bool,
    pub tags: Vec<i32>,
    pub pending: PendingAdd,
    /// The refresh's trigger and priority.
    pub trigger: Trigger,
}

#[derive(Debug)]
pub(crate) enum AddError {
    /// A series with this TMDB id is in the library.
    Exists,
    /// Upstream's path rules refuse the folder: code, message, path.
    Path(&'static str, String, String),
    Database(sqlx::Error),
}

impl From<sqlx::Error> for AddError {
    fn from(error: sqlx::Error) -> Self {
        Self::Database(error)
    }
}

impl std::fmt::Display for AddError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AddError::Exists => formatter.write_str("This series has already been added"),
            AddError::Path(_, message, _) => formatter.write_str(message),
            AddError::Database(error) => write!(formatter, "database error: {error}"),
        }
    }
}

/// The added series: its id, title and path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Added {
    pub series_id: i32,
    pub title: String,
    pub path: String,
}

/// The path the series gets: `choices.path`, or the series folder under the
/// root folder.
async fn series_path(
    pool: &PgPool,
    details: &TvDetails,
    title: &str,
    year: Option<i32>,
    choices: &AddChoices,
) -> Result<String, sqlx::Error> {
    if !choices.path.trim().is_empty() {
        return Ok(disk::clean_path(&choices.path));
    }
    let root = disk::clean_path(&choices.root_folder_path);
    let tvdb_id = details
        .external_ids
        .as_ref()
        .and_then(|ids| ids.tvdb_id)
        .filter(|id| *id > 0)
        .unwrap_or(choices.tvdb_id);
    let series = naming_inputs::new_series(title, year, choices.series_type, tvdb_id, details.id);
    let folder = naming_inputs::series_folder(pool, &series).await?;
    Ok(if root == "/" {
        format!("/{folder}")
    } else {
        format!("{root}/{folder}")
    })
}

/// Upstream's path rules for a series path, first failure only.
pub(crate) fn path_failure(
    raw: &str,
    roots: &[library::RootFolder],
    series_paths: &[String],
) -> Option<(&'static str, String)> {
    if !disk::is_valid_path(raw) {
        return Some(("PathValidator", format!("Invalid Path: '{raw}'")));
    }
    let path = disk::clean_path(raw);
    if roots.iter().any(|folder| folder.path == path) {
        return Some((
            "RootFolderValidator",
            format!("Path '{path}' is already configured as a root folder"),
        ));
    }
    if series_paths.contains(&path) {
        return Some((
            "SeriesPathValidator",
            format!("Path '{path}' is already configured for another series"),
        ));
    }
    if series_paths
        .iter()
        .any(|existing| disk::is_parent_path(&path, existing))
    {
        return Some((
            "SeriesAncestorValidator",
            format!("Path '{path}' is an ancestor of an existing series"),
        ));
    }
    if let Some((relation, folder)) = disk::system_folder(&path) {
        return Some((
            "SystemFolderValidator",
            format!("Path '{path}' is {relation} system folder {folder}"),
        ));
    }
    None
}

/// Upstream's `AddSeriesValidator`, on the path the series will get.
async fn final_path_failure(pool: &PgPool, path: &str) -> Result<Option<AddError>, sqlx::Error> {
    let roots = library::root_folders(pool).await?;
    let series_paths: Vec<String> = library::series_paths(pool)
        .await?
        .iter()
        .map(|path| disk::clean_path(path))
        .collect();
    Ok(path_failure(path, &roots, &series_paths)
        .map(|(code, message)| AddError::Path(code, message, path.to_owned())))
}

fn unique_violation(error: &sqlx::Error) -> bool {
    error
        .as_database_error()
        .is_some_and(|db| db.is_unique_violation())
}

/// Adds the series and queues its refresh.
pub(crate) async fn add_series(
    pool: &PgPool,
    details: &TvDetails,
    choices: &AddChoices,
) -> Result<Added, AddError> {
    let tmdb_id = details.id.to_string();
    if library::series_by_external_id(pool, ExternalProvider::Tmdb, &tmdb_id)
        .await?
        .is_some()
    {
        return Err(AddError::Exists);
    }
    let metadata = denkeeper_metadata::metadata_from_details(details);
    let path = series_path(pool, details, &metadata.title, metadata.year, choices).await?;
    if let Some(failure) = final_path_failure(pool, &path).await? {
        return Err(failure);
    }

    let mut transaction = pool.begin().await?;
    let series_id = library::insert_series(
        &mut transaction,
        &NewSeries {
            title: metadata.title.clone(),
            sort_title: metadata.sort_title.clone(),
            clean_title: metadata.clean_title.clone(),
            title_slug: denkeeper_metadata::title_slug(&metadata.title),
            path: path.clone(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: choices.series_type,
            quality_profile_id: choices.quality_profile_id,
            monitored: choices.monitored,
            season_folder: choices.season_folder,
        },
    )
    .await?;
    match library::set_series_external_id(
        &mut transaction,
        series_id,
        ExternalProvider::Tmdb,
        &tmdb_id,
    )
    .await
    {
        Ok(()) => {}
        // Another add of the same series won the race.
        Err(error) if unique_violation(&error) => return Err(AddError::Exists),
        Err(error) => return Err(error.into()),
    }
    library::update_series_metadata(&mut transaction, series_id, &metadata).await?;
    library::set_series_choices(
        &mut transaction,
        series_id,
        &SeriesChoices {
            monitor_new_items: choices.monitor_new_items.clone(),
            use_scene_numbering: choices.use_scene_numbering,
            tags: choices.tags.clone(),
        },
    )
    .await?;
    library::set_pending_add(&mut transaction, series_id, &choices.pending).await?;
    // Upstream's SeriesAddedHandler: refresh the new series. Long running,
    // as `RefreshSeries` is registered.
    let refresh = NewCommand {
        name: command_names::REFRESH_SERIES.to_owned(),
        body: json!({"seriesIds": [series_id], "isNewSeries": true}),
        priority: Priority::Normal,
        trigger: choices.trigger,
        flags: CommandFlags {
            is_long_running: true,
            ..CommandFlags::default()
        },
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    };
    commands::push_in(&mut transaction, &refresh).await?;
    transaction.commit().await?;
    tracing::info!(series_id, title = %metadata.title, %path, "series added");
    Ok(Added {
        series_id,
        title: metadata.title,
        path,
    })
}
