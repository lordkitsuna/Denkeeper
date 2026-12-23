//! Stalled downloads (D187; Sonarr #958, Radarr #5407): with the setting
//! on, a download Denkeeper grabbed that hasn't moved for that many
//! minutes is failed as a failed download is: blocklisted, its history
//! recorded, removed from the client and searched for again as the
//! failed download handling settings say.

use denkeeper_db::downloads;
use denkeeper_db::sqlx::{self, PgPool};

/// After a poll: the stalled downloads failed, each through its library's
/// failed download handling. Returns how many clients had one.
///
/// # Errors
/// The database's.
pub async fn fail_stalled(pool: &PgPool) -> Result<usize, sqlx::Error> {
    let minutes = downloads::stalled_download_minutes(pool).await?;
    if minutes == 0 {
        return Ok(0);
    }
    let message = format!("Download stalled: no progress for {minutes} minutes");
    let clients = downloads::mark_stalled_downloads(pool, minutes, &message).await?;
    for (client_id, library) in &clients {
        tracing::info!(client_id, %library, "failing stalled downloads");
        match library.as_str() {
            "movies" => {
                crate::downloads::movie_failed::process_failed_movies(pool, *client_id).await?;
            }
            "music" => {
                crate::downloads::music_failed::process_failed_music(pool, *client_id).await?;
            }
            _ => {
                crate::downloads::failed::process_failed(pool, *client_id).await?;
            }
        }
    }
    Ok(clients.len())
}
