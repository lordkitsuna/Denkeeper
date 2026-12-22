//! Applying the auto tagging rules to stored series (D122): upstream's
//! `SeriesService.UpdateAutoTaggingTags`, run after a refresh and after a
//! series is edited, alone or in bulk; Radarr's `MovieService.UpdateTags`
//! for movies (D173); Lidarr's `UpdateTags` for artists (D177).

use denkeeper_db::library;
use denkeeper_db::sqlx::{self, PgPool};

use denkeeper_db::movies;
use denkeeper_db::music;
use denkeeper_profiles::Library;

use crate::auto_tagging::rules::{AutoTagRule, TagFacts, tag_changes};
use crate::disk;

/// Adds and removes the rules' tags on `series_ids`; the number of series
/// whose tags changed. Nothing is read beyond the rules when there are
/// none. A rule whose stored conditions no longer read is skipped.
///
/// # Errors
/// The database's.
pub async fn apply_auto_tags(pool: &PgPool, series_ids: &[i32]) -> Result<usize, sqlx::Error> {
    if series_ids.is_empty() {
        return Ok(0);
    }
    let rules = rules_of(pool, Library::Series).await?;
    if rules.is_empty() {
        return Ok(0);
    }
    let mut changed = 0;
    for view in library::series_views(pool, Some(series_ids)).await? {
        let (add, remove) = tag_changes(&rules, &TagFacts::of(&view));
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        if library::change_series_tags(pool, view.id, &add, &remove).await? {
            tracing::debug!(series_id = view.id, ?add, ?remove, "auto tags updated");
            changed += 1;
        }
    }
    Ok(changed)
}

/// A library's rules that read; one that doesn't is skipped with a
/// warning.
async fn rules_of(pool: &PgPool, library: Library) -> Result<Vec<AutoTagRule>, sqlx::Error> {
    Ok(library::auto_tags_in(pool, library)
        .await?
        .iter()
        .filter_map(|row| {
            let rule = AutoTagRule::read(row);
            if rule.is_none() {
                tracing::warn!(auto_tag = row.id, "auto tagging rule unreadable, skipped");
            }
            rule
        })
        .collect())
}

/// [`apply_auto_tags`] for movies, by the movies' rules: the number of
/// movies whose tags changed.
///
/// # Errors
/// The database's.
pub async fn apply_movie_auto_tags(pool: &PgPool, movie_ids: &[i32]) -> Result<usize, sqlx::Error> {
    if movie_ids.is_empty() {
        return Ok(0);
    }
    let rules = rules_of(pool, Library::Movies).await?;
    if rules.is_empty() {
        return Ok(0);
    }
    let roots = library::movie_root_folders(pool).await?;
    let mut changed = 0;
    for id in movie_ids {
        let Some(row) = movies::movie(pool, *id).await? else {
            continue;
        };
        // Radarr's `GetBestRootFolderPath`: the longest root holding the
        // movie, else the folder above it.
        let path = disk::clean_path(&row.path);
        let root = roots
            .iter()
            .filter(|root| disk::is_parent_path(&root.path, &path))
            .max_by_key(|root| root.path.len())
            .map(|root| root.path.clone())
            .or_else(|| {
                std::path::Path::new(&path)
                    .parent()
                    .map(|parent| parent.display().to_string())
            })
            .unwrap_or_default();
        let language =
            crate::movie_search::movie_release_search::movie_facts(&row).original_language;
        let (add, remove) = tag_changes(&rules, &TagFacts::of_movie(&row, root, language));
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        if library::change_movie_tags(pool, row.id, &add, &remove).await? {
            tracing::debug!(movie_id = row.id, ?add, ?remove, "auto tags updated");
            changed += 1;
        }
    }
    Ok(changed)
}

/// [`apply_auto_tags`] for artists, by the music's rules (Lidarr's
/// `UpdateTags`, run by its artist refresh): the number of artists whose
/// tags changed.
///
/// # Errors
/// The database's.
pub async fn apply_artist_auto_tags(
    pool: &PgPool,
    artist_ids: &[i32],
) -> Result<usize, sqlx::Error> {
    if artist_ids.is_empty() {
        return Ok(0);
    }
    let rules = rules_of(pool, Library::Music).await?;
    if rules.is_empty() {
        return Ok(0);
    }
    let roots = music::music_root_folders(pool).await?;
    let mut changed = 0;
    for id in artist_ids {
        let Some(artist) = music::artist_views(pool, Some(*id)).await?.pop() else {
            continue;
        };
        // Lidarr's `GetBestRootFolderPath`: the longest root holding the
        // artist, else the folder above it.
        let path = disk::clean_path(&artist.path);
        let root = roots
            .iter()
            .filter(|root| disk::is_parent_path(&root.path, &path))
            .max_by_key(|root| root.path.len())
            .map(|root| root.path.clone())
            .or_else(|| {
                std::path::Path::new(&path)
                    .parent()
                    .map(|parent| parent.display().to_string())
            })
            .unwrap_or_default();
        let (add, remove) = tag_changes(&rules, &TagFacts::of_artist(&artist, root));
        if add.is_empty() && remove.is_empty() {
            continue;
        }
        if music::change_artist_tags(pool, artist.id, &add, &remove).await? {
            tracing::debug!(artist_id = artist.id, ?add, ?remove, "auto tags updated");
            changed += 1;
        }
    }
    Ok(changed)
}
