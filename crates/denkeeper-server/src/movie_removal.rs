//! Removing a movie from the library (Radarr's `DeleteMovieService` with
//! its `MoviesDeletedEvent` handlers), shared by `DELETE /api/v3/movie`,
//! the movie editor and the list sync's clean library (D161).

use denkeeper_db::movies;
use denkeeper_db::sqlx::{self, PgPool};

use crate::folders::Folders;

/// Deletes a movie, its covers (from `folders`), and with `delete_files`
/// its folder (in
/// the background); with `exclude`, Radarr's `MoviesDeletedEvent`
/// handler excludes it, in the same transaction (D159), as its notice is
/// queued (D166; before the row goes, for its tags). `false` when there
/// is no such movie.
///
/// # Errors
/// The database's.
pub async fn remove_movie(
    pool: &PgPool,
    folders: &Folders,
    id: i32,
    delete_files: bool,
    exclude: bool,
) -> Result<bool, sqlx::Error> {
    let Some(row) = movies::movie(pool, id).await? else {
        return Ok(false);
    };
    let mut transaction = pool.begin().await?;
    if exclude {
        movies::add_movie_exclusions(
            &mut transaction,
            &[(row.tmdb_id, row.title.clone(), row.year.max(0))],
        )
        .await?;
    }
    let mut notice = crate::notifications::notice_builder::movie_notice(
        &mut transaction,
        denkeeper_notifications::Event::MovieDelete,
        id,
    )
    .await?;
    notice.deleted_files = delete_files;
    if delete_files {
        notice.movie_folder_size = movies::movie_files(&mut *transaction, Some(&[id]), None)
            .await?
            .first()
            .map(|file| file.size);
    }
    crate::notifications::notice_builder::queue(&mut transaction, &notice).await?;
    // Its downloads, removed from the client after (D188).
    crate::downloads::cleanup::queue_deleted_downloads(&mut transaction, "movies", id).await?;
    if !movies::delete_movie(&mut *transaction, id).await? {
        return Ok(false);
    }
    transaction.commit().await?;
    tracing::info!(movie_id = id, delete_files, exclude, "movie deleted");
    // Radarr's `MediaCoverService` on `MoviesDeletedEvent` (D147).
    let root = crate::media_cover::movie_root(folders.covers());
    crate::blocking::run("remove movie covers", move || {
        crate::media_cover::remove_covers(&root, id);
    })
    .await;
    if delete_files {
        let pool = pool.clone();
        tokio::spawn(async move {
            crate::import::series_folder::delete_series_folder(
                &pool,
                denkeeper_profiles::Library::Movies,
                row.path,
            )
            .await;
        });
    }
    Ok(true)
}
