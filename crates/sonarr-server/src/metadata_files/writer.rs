//! Writing the enabled consumers' files (upstream's `MetadataService`; D71)
//! and keeping them in `extra_files` with `kind = 'metadata'`, so an
//! unchanged NFO isn't written again and an episode's NFO follows its
//! renames. A file that can't be written is logged and left; only database
//! errors stop the work.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use sonarr_db::library::{
    self, EpisodeFilter, EpisodeView, ExtraFile, NewExtraFile, SeriesStatus, SeriesView, StoredFile,
};
use sonarr_db::metadata;
use sonarr_db::sqlx::{self, PgPool};

use super::kodi::{self, CONSUMER, EpisodeDetails, KodiSettings, SERIES_NFO, Show, ShowIds};

/// Upstream's `MetadataType` names, as stored.
const SERIES_METADATA: &str = "SeriesMetadata";
const SERIES_IMAGE: &str = "SeriesImage";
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
    files: Vec<StoredFile>,
    episodes: HashMap<i32, EpisodeView>,
    /// The series' extra files of every kind: metadata rows to compare,
    /// other rows that may stand where a metadata file goes.
    extras: Vec<ExtraFile>,
    recycle_bin: String,
}

/// The enabled Kodi consumer's settings; `None` when it is off.
async fn enabled_kodi(pool: &PgPool) -> Result<Option<KodiSettings>, sqlx::Error> {
    Ok(metadata::metadata_consumers(pool)
        .await?
        .into_iter()
        .find(|row| row.definition.enable && row.definition.implementation == CONSUMER)
        .map(|row| KodiSettings::from_settings(&row.definition.settings)))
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
    let named_seasons = library::season_views(pool, Some(&[series_id]))
        .await?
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
    Ok(Some(Context {
        settings,
        files: library::series_files(pool, series_id).await?,
        extras: library::series_extra_files(pool, series_id).await?,
        series,
        folder,
        tag_labels,
        named_seasons,
        episodes,
        recycle_bin,
    }))
}

/// Upstream's `CreateAfterSeriesScan` (after a refresh or rescan): the
/// series' NFO and images, and every episode file's NFO.
///
/// # Errors
/// The database's.
pub async fn write_series(pool: &PgPool, series_id: i32) -> Result<(), sqlx::Error> {
    let Some(mut context) = load(pool, series_id).await? else {
        return Ok(());
    };
    series_metadata(pool, &mut context).await?;
    series_images(pool, &mut context).await?;
    let files = std::mem::take(&mut context.files);
    for file in &files {
        episode_metadata(pool, &mut context, file).await?;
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
    series_images(pool, &mut context).await?;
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
/// and thumb take its new name, whether or not the consumer is on.
///
/// # Errors
/// The database's.
pub async fn move_after_rename(
    pool: &PgPool,
    series_folder: &Path,
    episode_file_id: i32,
    episode_relative_path: &str,
) -> Result<(), sqlx::Error> {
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
        if let Err(error) = tokio::fs::rename(&from, &to).await {
            tracing::warn!(from = %from.display(), %error, "metadata file not moved after rename");
            continue;
        }
        library::move_extra_file(pool, extra.id, &target, extra.copy).await?;
    }
    Ok(())
}

fn is_kodi(extra: &ExtraFile, metadata_type: &str) -> bool {
    extra.kind == "metadata"
        && extra.consumer.as_deref() == Some(CONSUMER)
        && extra.metadata_type.as_deref() == Some(metadata_type)
}

fn hash(contents: &str) -> String {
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

fn show(context: &Context) -> Show {
    let series = &context.series;
    let rating = series.ratings.as_ref().and_then(|ratings| {
        let votes = ratings.get("votes").and_then(serde_json::Value::as_i64)?;
        (votes > 0)
            .then(|| ratings.get("value").and_then(serde_json::Value::as_f64))
            .flatten()
    });
    Show {
        title: series.title.clone(),
        original_title: series.original_title.clone(),
        sort_title: series.sort_title.clone(),
        year: series.year,
        runtime: series.runtime.filter(|runtime| *runtime > 0),
        rating,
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
    }
}

/// Upstream's `OtherExtraFileRenamer`: an extra imported with the episode
/// (a release's own `.nfo`) standing where a metadata file goes is kept as
/// `…-orig`, recycling an older `-orig` first.
async fn move_other_aside(
    pool: &PgPool,
    context: &mut Context,
    relative_path: &str,
) -> Result<(), sqlx::Error> {
    let Some(index) = context
        .extras
        .iter()
        .position(|extra| extra.kind != "metadata" && extra.relative_path == relative_path)
    else {
        return Ok(());
    };
    let other = context.extras.swap_remove(index);
    let from = context.folder.join(relative_path);
    if !tokio::fs::try_exists(&from).await.unwrap_or(false) {
        return Ok(());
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
        let _ = tokio::task::spawn_blocking(move || {
            crate::import::extra_files::recycle_extras(&bin, &folder, &recycled);
        })
        .await;
        library::delete_extra_files(pool, &[older.id]).await?;
    }
    let to = context.folder.join(&aside);
    if let Err(error) = tokio::fs::rename(&from, &to).await {
        tracing::warn!(path = %from.display(), %error, "extra file not moved aside for metadata");
        return Ok(());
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
    Ok(())
}

async fn write_file(path: &Path, contents: &[u8]) -> bool {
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
    move_other_aside(pool, context, SERIES_NFO).await?;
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

/// The covers copied in as `poster.jpg` and `fanart.jpg`, when not there
/// yet (upstream leaves an image already there alone).
async fn series_images(pool: &PgPool, context: &mut Context) -> Result<(), sqlx::Error> {
    if !context.settings.series_images {
        return Ok(());
    }
    let covers = crate::media_cover::root_folder();
    for name in SERIES_IMAGES {
        let target = context.folder.join(name);
        if tokio::fs::try_exists(&target).await.unwrap_or(true) {
            continue;
        }
        let Some(source) = crate::media_cover::cover_file(&covers, context.series.id, name) else {
            continue;
        };
        move_other_aside(pool, context, name).await?;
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
            let from = context.folder.join(&existing.relative_path);
            if tokio::fs::rename(&from, &path).await.is_err() {
                previous_hash = None;
            }
            library::move_extra_file(pool, existing.id, &target, existing.copy).await?;
        }
    } else {
        move_other_aside(pool, context, &target).await?;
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
            runtime: episode.runtime.filter(|runtime| *runtime > 0),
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
