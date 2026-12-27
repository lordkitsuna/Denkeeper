//! Writing the enabled consumers' files (upstream's `MetadataService`; D71)
//! and keeping them in `extra_files` with `kind = 'metadata'`, so an
//! unchanged NFO isn't written again and an episode's NFO follows its
//! renames. A file that can't be written is logged and left; only database
//! errors stop the work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use denkeeper_db::library::{
    self, EpisodeFilter, EpisodeView, ExtraFile, NewExtraFile, SeriesStatus, SeriesView, StoredFile,
};
use denkeeper_db::metadata;
use denkeeper_db::sqlx::{self, PgPool};
use denkeeper_metadata::tmdb::TmdbClient;
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::kodi::{self, Actor, CONSUMER, EpisodeDetails, KodiSettings, SERIES_NFO, Show, ShowIds};
use crate::folders::Folders;

/// Upstream's `MetadataType` names, as stored.
const SERIES_METADATA: &str = "SeriesMetadata";
const SERIES_IMAGE: &str = "SeriesImage";
const SEASON_IMAGE: &str = "SeasonImage";
const EPISODE_METADATA: &str = "EpisodeMetadata";
const EPISODE_IMAGE: &str = "EpisodeImage";
/// The series images there are: the covers kept under `MediaCover/` (D67).
/// TMDB has no banners.
const SERIES_IMAGES: [&str; 2] = ["poster.jpg", "fanart.jpg"];

/// Everything the files are written from, read once.
struct Context {
    settings: KodiSettings,
    series: SeriesView,
    folder: PathBuf,
    tag_labels: Vec<String>,
    named_seasons: Vec<(i32, String)>,
    /// Season numbers with their poster's URL (D73).
    season_posters: Vec<(i32, String)>,
    files: Vec<StoredFile>,
    episodes: HashMap<i32, EpisodeView>,
    /// The series' extra files of every kind: metadata rows to compare,
    /// other rows that may stand where a metadata file goes.
    extras: Vec<ExtraFile>,
    recycle_bin: String,
}

/// The enabled Kodi consumer's settings; `None` when it is off.
async fn enabled_kodi(pool: &PgPool) -> Result<Option<KodiSettings>, sqlx::Error> {
    Ok(
        metadata::metadata_consumers(pool, denkeeper_profiles::Library::Series)
            .await?
            .into_iter()
            .find(|row| row.definition.enable && row.definition.implementation == CONSUMER)
            .map(|row| KodiSettings::from_settings(&row.definition.settings)),
    )
}

async fn load(pool: &PgPool, series_id: i32) -> Result<Option<Context>, sqlx::Error> {
    let Some(settings) = enabled_kodi(pool).await? else {
        return Ok(None);
    };
    let Some(series) = library::series_views(pool, Some(&[series_id]))
        .await?
        .into_iter()
        .next()
    else {
        return Ok(None);
    };
    let folder = PathBuf::from(&series.path);
    if !tokio::fs::try_exists(&folder).await.unwrap_or(false) {
        tracing::info!(folder = %folder.display(), "series folder does not exist, metadata not written");
        return Ok(None);
    }
    let tag_labels = library::tags(pool)
        .await?
        .into_iter()
        .filter(|tag| series.tags.contains(&tag.id))
        .map(|tag| tag.label)
        .collect();
    let seasons = library::season_views(pool, Some(&[series_id])).await?;
    let season_posters = seasons
        .iter()
        .filter_map(|season| {
            cover_url(&season.images, "poster").map(|url| (season.season_number, url))
        })
        .collect();
    let named_seasons = seasons
        .into_iter()
        .filter_map(|season| {
            let title = season.title?;
            kodi::own_season_name(season.season_number, &title)
                .then_some((season.season_number, title))
        })
        .collect();
    let filter = EpisodeFilter {
        series_ids: Some(vec![series_id]),
        ..EpisodeFilter::default()
    };
    let episodes = library::episode_views(pool, &filter)
        .await?
        .into_iter()
        .map(|episode| (episode.id, episode))
        .collect();
    let recycle_bin = crate::media_settings::media_management(pool)
        .await?
        .recycle_bin;
    // Dry run (D178): planned, not written.
    if crate::dry_run::active() {
        crate::dry_run::plan_paths(
            pool,
            denkeeper_profiles::Library::Series,
            crate::dry_run::PlannedKind::WriteMetadata,
            &series.title,
            &folder,
            std::path::Path::new(""),
        )
        .await;
        return Ok(None);
    }
    Ok(Some(Context {
        settings,
        files: library::series_files(pool, series_id).await?,
        extras: library::series_extra_files(pool, series_id).await?,
        series,
        folder,
        tag_labels,
        named_seasons,
        season_posters,
        episodes,
        recycle_bin,
    }))
}

/// Upstream's `CreateAfterSeriesScan` (after a refresh or rescan): the
/// series' NFO and images, and every episode file's NFO; season posters
/// and episode thumbs too when `tmdb` can fetch them (D74).
///
/// # Errors
/// The database's.
pub async fn write_series(
    pool: &PgPool,
    folders: &Folders,
    series_id: i32,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    kodi_series(pool, folders.covers(), series_id, tmdb).await?;
    super::other_consumers::write_series(pool, folders.covers(), series_id, tmdb).await
}

async fn kodi_series(
    pool: &PgPool,
    covers: &Path,
    series_id: i32,
    tmdb: Option<&TmdbClient>,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, series_id).await? else {
        return Ok(());
    };
    series_metadata(pool, &mut context).await?;
    series_images(pool, &mut context, covers).await?;
    if let Some(tmdb) = tmdb {
        season_images(pool, &mut context, tmdb).await?;
    }
    let files = std::mem::take(&mut context.files);
    for file in &files {
        episode_metadata(pool, &mut context, file).await?;
        if let Some(tmdb) = tmdb {
            episode_image(pool, &mut context, file, tmdb).await?;
        }
    }
    Ok(())
}

/// Upstream's `CreateAfterEpisodeImport`: the imported file's NFO, and the
/// series' NFO and images when they aren't there yet (upstream's
/// `CreateAfterEpisodeFolder`, for a series folder the import made).
///
/// # Errors
/// The database's.
pub async fn write_imported(
    pool: &PgPool,
    folders: &Folders,
    series_id: i32,
    episode_file_id: i32,
) -> Result<(), sqlx::Error> {
    kodi_imported(pool, folders.covers(), series_id, episode_file_id).await?;
    super::other_consumers::write_imported(pool, folders.covers(), series_id, episode_file_id).await
}

async fn kodi_imported(
    pool: &PgPool,
    covers: &Path,
    series_id: i32,
    episode_file_id: i32,
) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, series_id).await? else {
        return Ok(());
    };
    if !context
        .extras
        .iter()
        .any(|extra| is_kodi(extra, SERIES_METADATA))
    {
        series_metadata(pool, &mut context).await?;
    }
    series_images(pool, &mut context, covers).await?;
    let file = context
        .files
        .iter()
        .position(|file| file.id == episode_file_id)
        .map(|index| context.files.swap_remove(index));
    if let Some(file) = file {
        episode_metadata(pool, &mut context, &file).await?;
    }
    Ok(())
}

/// Upstream's `MoveFilesAfterRename` for metadata: the episode file's NFO
/// and thumb (and other consumers' episode files, D91) take its new name,
/// whether or not the consumer is on.
///
/// # Errors
/// The database's.
pub async fn move_after_rename(
    pool: &PgPool,
    series_folder: &Path,
    episode_file_id: i32,
    episode_relative_path: &str,
) -> Result<(), sqlx::Error> {
    if crate::dry_run::active() {
        return Ok(());
    }
    for extra in library::episode_files_extras(pool, &[episode_file_id]).await? {
        if extra.kind != "metadata" || extra.consumer.as_deref() != Some(CONSUMER) {
            continue;
        }
        let target = match extra.metadata_type.as_deref() {
            Some(EPISODE_METADATA) => kodi::episode_nfo_path(episode_relative_path),
            Some(EPISODE_IMAGE) => kodi::episode_thumb_path(episode_relative_path),
            _ => continue,
        };
        if target == extra.relative_path {
            continue;
        }
        let (from, to) = (
            series_folder.join(&extra.relative_path),
            series_folder.join(&target),
        );
        if let Err(error) = move_unless_taken(&from, &to).await {
            tracing::warn!(from = %from.display(), %error, "metadata file not moved after rename");
            continue;
        }
        library::move_extra_file(pool, extra.id, &target, extra.copy).await?;
    }
    super::other_consumers::move_after_rename(
        pool,
        series_folder,
        episode_file_id,
        episode_relative_path,
    )
    .await
}

/// [`crate::import::transfer::rename_unless_taken`] on the blocking pool:
/// a metadata file following its file's rename never replaces a file at
/// its new name (an `.nfo` no row knows keeps what it holds, `watched`
/// among it), as upstream's `MoveFile`.
pub(super) async fn move_unless_taken(from: &Path, to: &Path) -> std::io::Result<()> {
    let (from, to) = (from.to_path_buf(), to.to_path_buf());
    tokio::task::spawn_blocking(move || crate::import::transfer::rename_unless_taken(&from, &to))
        .await
        .unwrap_or_else(|error| Err(std::io::Error::other(error)))
}

/// What became of a metadata file kept under an older name when it was
/// to take its new one before being written again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Followed {
    /// It holds its new name now.
    Moved,
    /// It is gone from its old name and nothing holds the new one: there
    /// is nothing to keep, so it is written there anew.
    Gone,
    /// It stays under its old name, with its row: a file no row knows
    /// holds the new name, or the move failed. Nothing is written there;
    /// the next write tries again.
    Stayed,
}

/// A metadata file kept under an older name (a rename found its new one
/// taken) moved there before it is written again, never over a file there
/// (D206), as upstream's `TransferFile(…, Move)` refuses an existing
/// destination. Logged when it stays.
pub(super) async fn follow_to_new_name(from: &Path, to: &Path) -> Followed {
    let error = match move_unless_taken(from, to).await {
        Ok(()) => return Followed::Moved,
        Err(error) => error,
    };
    if error.kind() != std::io::ErrorKind::AlreadyExists
        && !tokio::fs::try_exists(from).await.unwrap_or(true)
        && !tokio::fs::try_exists(to).await.unwrap_or(true)
    {
        return Followed::Gone;
    }
    tracing::warn!(
        from = %from.display(),
        to = %to.display(),
        %error,
        "metadata file not moved to its new name; kept under its old one, nothing written there"
    );
    Followed::Stayed
}

fn is_kodi(extra: &ExtraFile, metadata_type: &str) -> bool {
    extra.kind == "metadata"
        && extra.consumer.as_deref() == Some(CONSUMER)
        && extra.metadata_type.as_deref() == Some(metadata_type)
}

pub(super) fn hash(contents: &str) -> String {
    Sha256::digest(contents.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn status_name(status: SeriesStatus) -> &'static str {
    match status {
        SeriesStatus::Continuing => "Continuing",
        SeriesStatus::Ended => "Ended",
        SeriesStatus::Upcoming => "Upcoming",
        SeriesStatus::Deleted => "Deleted",
    }
}

/// The `remoteUrl` of the first `MediaCover` of `cover_type`.
pub(super) fn cover_url(images: &Value, cover_type: &str) -> Option<String> {
    images.as_array()?.iter().find_map(|image| {
        (image.get("coverType")?.as_str()? == cover_type)
            .then(|| image.get("remoteUrl")?.as_str().map(str::to_owned))
            .flatten()
    })
}

/// A `Ratings`' value, when it has votes (upstream's `Votes > 0`).
fn rating(ratings: Option<&Value>) -> Option<f64> {
    let ratings = ratings?;
    let votes = ratings.get("votes").and_then(Value::as_i64)?;
    (votes > 0)
        .then(|| ratings.get("value").and_then(Value::as_f64))
        .flatten()
}

/// Upstream's `Actor`s as stored (D73).
fn actors(stored: &Value) -> Vec<Actor> {
    let Some(stored) = stored.as_array() else {
        return Vec::new();
    };
    stored
        .iter()
        .filter_map(|actor| {
            Some(Actor {
                name: actor.get("name")?.as_str()?.to_owned(),
                role: actor
                    .get("character")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                thumb: actor
                    .get("images")
                    .and_then(|images| cover_url(images, "headshot")),
            })
        })
        .collect()
}

fn show(context: &Context) -> Show {
    let series = &context.series;
    Show {
        title: series.title.clone(),
        original_title: series.original_title.clone(),
        sort_title: series.sort_title.clone(),
        year: series.year,
        runtime: series.runtime.filter(|runtime| *runtime > 0),
        rating: rating(series.ratings.as_ref()),
        plot: series.overview.clone(),
        certification: series.certification.clone(),
        ids: ShowIds {
            tvdb: series.tvdb_id.clone(),
            imdb: series.imdb_id.clone(),
            tmdb: series.tmdb_id.clone(),
            tvmaze: series.tvmaze_id.clone(),
            tvrage: series.tvrage_id.clone(),
        },
        genres: series.genres.clone(),
        tags: context.tag_labels.clone(),
        status: status_name(series.status),
        first_aired: series.first_aired,
        last_aired: series.last_aired,
        network: series.network.clone(),
        named_seasons: context.named_seasons.clone(),
        actors: actors(&series.actors),
    }
}

/// Upstream's `OtherExtraFileRenamer`: an extra imported with the episode
/// (a release's own `.nfo`) standing where a metadata file goes is kept as
/// `…-orig`, recycling an older `-orig` first, never over a file no row
/// knows there (upstream's `MoveFile` refuses one). Whether the place is
/// clear of it: when it stays, nothing may be written there.
async fn move_other_aside(
    pool: &PgPool,
    context: &mut Context,
    relative_path: &str,
) -> Result<bool, sqlx::Error> {
    let Some(index) = context
        .extras
        .iter()
        .position(|extra| extra.kind != "metadata" && extra.relative_path == relative_path)
    else {
        return Ok(true);
    };
    let other = context.extras.swap_remove(index);
    let from = context.folder.join(relative_path);
    if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
        return Ok(true);
    }
    let aside = format!("{relative_path}-orig");
    if let Some(older) = context
        .extras
        .iter()
        .position(|extra| extra.kind != "metadata" && extra.relative_path == aside)
    {
        let older = context.extras.swap_remove(older);
        let (bin, folder) = (context.recycle_bin.clone(), context.folder.clone());
        let recycled = vec![older.clone()];
        crate::blocking::run("recycle episode extras", move || {
            crate::import::extra_files::recycle_extras(&bin, &folder, &recycled);
        })
        .await;
        library::delete_extra_files(pool, &[older.id]).await?;
    }
    let to = context.folder.join(&aside);
    if let Err(error) = move_unless_taken(&from, &to).await {
        tracing::warn!(path = %from.display(), %error, "extra file not moved aside; metadata not written there");
        context.extras.push(other);
        return Ok(false);
    }
    library::delete_extra_files(pool, &[other.id]).await?;
    library::upsert_extra_file(
        pool,
        &NewExtraFile {
            series_id: other.series_id,
            episode_file_id: other.episode_file_id,
            season_number: other.season_number,
            kind: other.kind,
            relative_path: aside,
            extension: format!("{}-orig", other.extension),
            language_id: other.language_id,
            language_tags: other.language_tags,
            title: other.title,
            copy: other.copy,
            consumer: other.consumer,
            metadata_type: other.metadata_type,
            hash: other.hash,
        },
    )
    .await?;
    Ok(true)
}

pub(super) async fn write_file(path: &Path, contents: &[u8]) -> bool {
    if crate::dry_run::active() {
        return false;
    }
    match tokio::fs::write(path, contents).await {
        Ok(()) => true,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "metadata file not written");
            false
        }
    }
}

/// `tvshow.nfo`, unless what it would say is what it says.
async fn series_metadata(pool: &PgPool, context: &mut Context) -> Result<(), sqlx::Error> {
    let Some(contents) = kodi::series_nfo(&show(context), &context.settings) else {
        return Ok(());
    };
    let hash = hash(&contents);
    let path = context.folder.join(SERIES_NFO);
    let unchanged = context.extras.iter().any(|extra| {
        is_kodi(extra, SERIES_METADATA)
            && extra.relative_path == SERIES_NFO
            && extra.hash.as_deref() == Some(hash.as_str())
    });
    if unchanged && tokio::fs::try_exists(&path).await.unwrap_or(false) {
        return Ok(());
    }
    if !move_other_aside(pool, context, SERIES_NFO).await? {
        return Ok(());
    }
    tracing::debug!(path = %path.display(), "writing series metadata");
    if write_file(&path, contents.as_bytes()).await {
        library::upsert_extra_file(
            pool,
            &NewExtraFile {
                series_id: context.series.id,
                kind: "metadata".to_owned(),
                relative_path: SERIES_NFO.to_owned(),
                extension: ".nfo".to_owned(),
                consumer: Some(CONSUMER.to_owned()),
                metadata_type: Some(SERIES_METADATA.to_owned()),
                hash: Some(hash),
                ..NewExtraFile::default()
            },
        )
        .await?;
    }
    Ok(())
}

/// The covers kept under `covers` copied in as `poster.jpg` and
/// `fanart.jpg`, when not there yet (upstream leaves an image already
/// there alone).
async fn series_images(
    pool: &PgPool,
    context: &mut Context,
    covers: &Path,
) -> Result<(), sqlx::Error> {
    if !context.settings.series_images {
        return Ok(());
    }
    for name in SERIES_IMAGES {
        let target = context.folder.join(name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) {
            continue;
        }
        let Some(source) = crate::media_cover::cover_file(covers, context.series.id, name) else {
            continue;
        };
        if !move_other_aside(pool, context, name).await? {
            continue;
        }
        if let Err(error) = tokio::fs::copy(&source, &target).await {
            tracing::warn!(path = %target.display(), %error, "series image not written");
            continue;
        }
        library::upsert_extra_file(
            pool,
            &NewExtraFile {
                series_id: context.series.id,
                kind: "metadata".to_owned(),
                relative_path: name.to_owned(),
                extension: ".jpg".to_owned(),
                consumer: Some(CONSUMER.to_owned()),
                metadata_type: Some(SERIES_IMAGE.to_owned()),
                ..NewExtraFile::default()
            },
        )
        .await?;
    }
    Ok(())
}

/// The episode file's `.nfo`: moved to its name first if it was written
/// under an older one, then written unless unchanged, keeping `watched`.
/// One whose new name another file holds stays under its old one, with
/// its row, and nothing is written (D206).
async fn episode_metadata(
    pool: &PgPool,
    context: &mut Context,
    file: &StoredFile,
) -> Result<(), sqlx::Error> {
    if !context.settings.episode_metadata {
        return Ok(());
    }
    let target = kodi::episode_nfo_path(&file.relative_path);
    let path = context.folder.join(&target);
    let existing = context
        .extras
        .iter()
        .find(|extra| is_kodi(extra, EPISODE_METADATA) && extra.episode_file_id == Some(file.id))
        .cloned();
    let mut previous_hash = None;
    if let Some(existing) = &existing {
        previous_hash.clone_from(&existing.hash);
        if existing.relative_path != target {
            // Upstream's order: a release's `.nfo` at the new name is
            // moved aside first, then the NFO follows, never over a file
            // no row knows (D206).
            if !move_other_aside(pool, context, &target).await? {
                return Ok(());
            }
            let from = context.folder.join(&existing.relative_path);
            match follow_to_new_name(&from, &path).await {
                Followed::Moved => {}
                Followed::Gone => previous_hash = None,
                Followed::Stayed => return Ok(()),
            }
            library::move_extra_file(pool, existing.id, &target, existing.copy).await?;
        }
    } else if !move_other_aside(pool, context, &target).await? {
        return Ok(());
    }
    let watched = tokio::fs::read_to_string(&path)
        .await
        .is_ok_and(|existing| kodi::is_watched(&existing));
    let mut episodes: Vec<&EpisodeView> = file
        .episode_ids
        .iter()
        .filter_map(|id| context.episodes.get(id))
        .collect();
    episodes.sort_by_key(|episode| (episode.season_number, episode.episode_number));
    let details: Vec<EpisodeDetails> = episodes
        .iter()
        .map(|episode| EpisodeDetails {
            id: episode.id,
            title: episode.title.clone(),
            season_number: episode.season_number,
            episode_number: episode.episode_number,
            aired: episode.air_date,
            plot: episode.overview.clone(),
            tvdb_id: episode.tvdb_id.clone(),
            tmdb_id: episode.tmdb_id.clone(),
            runtime: episode.runtime.filter(|runtime| *runtime > 0),
            rating: rating(episode.ratings.as_ref()),
            thumb: cover_url(&episode.images, "screenshot"),
        })
        .collect();
    let Some(contents) = kodi::episode_nfo(&details, watched, &context.settings) else {
        return Ok(());
    };
    let hash = hash(&contents);
    if previous_hash.as_deref() == Some(hash.as_str())
        && tokio::fs::try_exists(&path).await.unwrap_or(false)
    {
        return Ok(());
    }
    tracing::debug!(path = %path.display(), "writing episode metadata");
    if write_file(&path, contents.as_bytes()).await {
        library::upsert_extra_file(
            pool,
            &NewExtraFile {
                series_id: context.series.id,
                episode_file_id: Some(file.id),
                season_number: episodes.first().map(|episode| episode.season_number),
                kind: "metadata".to_owned(),
                relative_path: target,
                extension: ".nfo".to_owned(),
                consumer: Some(CONSUMER.to_owned()),
                metadata_type: Some(EPISODE_METADATA.to_owned()),
                hash: Some(hash),
                ..NewExtraFile::default()
            },
        )
        .await?;
    }
    Ok(())
}

/// Fetches TMDB's image at `url` into the series folder.
pub(super) async fn download(tmdb: &TmdbClient, url: &str, target: &Path) -> bool {
    let Some(path) = crate::media_cover::tmdb_path(url) else {
        tracing::debug!(url, "not a TMDB image");
        return false;
    };
    match tmdb.image(path, "original").await {
        Ok(bytes) => write_file(target, &bytes).await,
        Err(error) => {
            tracing::warn!(url, %error, "image not downloaded");
            false
        }
    }
}

/// Upstream's `ProcessSeasonImages`: `season01-poster.jpg` and
/// `season-specials-poster.jpg`, when not there yet.
async fn season_images(
    pool: &PgPool,
    context: &mut Context,
    tmdb: &TmdbClient,
) -> Result<(), sqlx::Error> {
    if !context.settings.season_images {
        return Ok(());
    }
    for (season_number, url) in context.season_posters.clone() {
        let name = kodi::season_poster_path(season_number);
        let target = context.folder.join(&name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) {
            continue;
        }
        if !move_other_aside(pool, context, &name).await? {
            continue;
        }
        if download(tmdb, &url, &target).await {
            library::upsert_extra_file(
                pool,
                &NewExtraFile {
                    series_id: context.series.id,
                    season_number: Some(season_number),
                    kind: "metadata".to_owned(),
                    relative_path: name,
                    extension: ".jpg".to_owned(),
                    consumer: Some(CONSUMER.to_owned()),
                    metadata_type: Some(SEASON_IMAGE.to_owned()),
                    ..NewExtraFile::default()
                },
            )
            .await?;
        }
    }
    Ok(())
}

/// Upstream's `ProcessEpisodeImages`: the first episode's still as
/// `<name>-thumb.jpg`, when not there yet; one kept under an older name is
/// moved instead.
async fn episode_image(
    pool: &PgPool,
    context: &mut Context,
    file: &StoredFile,
    tmdb: &TmdbClient,
) -> Result<(), sqlx::Error> {
    if !context.settings.episode_images {
        return Ok(());
    }
    let first = file
        .episode_ids
        .iter()
        .filter_map(|id| context.episodes.get(id))
        .min_by_key(|episode| (episode.season_number, episode.episode_number));
    let Some(first) = first else {
        return Ok(());
    };
    let Some(url) = cover_url(&first.images, "screenshot") else {
        return Ok(());
    };
    let season_number = first.season_number;
    let target = kodi::episode_thumb_path(&file.relative_path);
    let path = context.folder.join(&target);
    if tokio::fs::try_exists(&path).await.unwrap_or(true) {
        return Ok(());
    }
    if !move_other_aside(pool, context, &target).await? {
        return Ok(());
    }
    let existing = context
        .extras
        .iter()
        .find(|extra| is_kodi(extra, EPISODE_IMAGE) && extra.episode_file_id == Some(file.id))
        .cloned();
    if let Some(existing) = existing
        && existing.relative_path != target
    {
        let from = context.folder.join(&existing.relative_path);
        if move_unless_taken(&from, &path).await.is_ok() {
            library::move_extra_file(pool, existing.id, &target, existing.copy).await?;
            return Ok(());
        }
    }
    if download(tmdb, &url, &path).await {
        library::upsert_extra_file(
            pool,
            &NewExtraFile {
                series_id: context.series.id,
                episode_file_id: Some(file.id),
                season_number: Some(season_number),
                kind: "metadata".to_owned(),
                relative_path: target,
                extension: ".jpg".to_owned(),
                consumer: Some(CONSUMER.to_owned()),
                metadata_type: Some(EPISODE_IMAGE.to_owned()),
                ..NewExtraFile::default()
            },
        )
        .await?;
    }
    Ok(())
}
