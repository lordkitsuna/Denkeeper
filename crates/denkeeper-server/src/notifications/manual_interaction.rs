//! Upstream's `ManualInteractionRequiredEvent`: a download whose import is
//! blocked is announced once (`HasNotifiedManualInteractionRequired`, kept
//! in the database here so a restart doesn't repeat it); Radarr's for the
//! movies' clients (D166).

use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::history;
use denkeeper_db::movies;
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_notifications::{Event, Notice, NoticeDownload, NoticeRelease};
use denkeeper_parser::movie_quality::MovieQuality;
use denkeeper_parser::movie_title_parser::parse_movie_title;

use crate::notifications::notice_builder;

/// Announces the client's newly blocked downloads.
///
/// # Errors
/// A database error.
pub async fn announce_blocked(
    pool: &PgPool,
    client_id: i32,
    client_type: &str,
) -> Result<(), sqlx::Error> {
    for tracked in downloads::tracked_downloads_of_client(pool, client_id).await? {
        if tracked.state != "importBlocked" || tracked.gone_at.is_some() {
            continue;
        }
        let grabs = history::grabbed_history(pool, &tracked.view.download_id).await?;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        if !downloads::claim_manual_interaction_notice(&mut *transaction, tracked.id).await? {
            continue;
        }
        tracing::warn!(title = %tracked.view.title, "import blocked; manual interaction needed");
        let notice = notice(&mut transaction, &tracked, client_type, &grabs).await?;
        notice_builder::queue(&mut transaction, &notice).await?;
        transaction.commit().await?;
    }
    Ok(())
}

/// Announces a movie client's newly blocked downloads (Radarr's
/// `ManualInteractionRequiredEvent`: the release from the grab's history,
/// else read from the title).
///
/// # Errors
/// A database error.
pub async fn announce_blocked_movies(
    pool: &PgPool,
    client_id: i32,
    client_type: &str,
) -> Result<(), sqlx::Error> {
    for tracked in downloads::tracked_downloads_of_client(pool, client_id).await? {
        if tracked.state != "importBlocked" || tracked.gone_at.is_some() {
            continue;
        }
        let grab = movies::movie_grab_of_download(pool, &tracked.view.download_id).await?;
        let mut connection = pool.acquire().await?;
        let mut transaction = connection.begin().await?;
        if !downloads::claim_manual_interaction_notice(&mut *transaction, tracked.id).await? {
            continue;
        }
        tracing::warn!(title = %tracked.view.title, "movie import blocked; manual interaction needed");
        let event = Event::ManualInteractionRequired;
        let mut notice = match tracked.movie_id {
            Some(movie_id) => {
                notice_builder::movie_notice(&mut transaction, event, movie_id).await?
            }
            None => Notice::new(event),
        };
        notice.release = Some(movie_release(&tracked, grab.as_ref()));
        describe_download(&mut notice, &tracked, client_type);
        notice_builder::queue_for_movies(&mut transaction, &notice).await?;
        transaction.commit().await?;
    }
    Ok(())
}

/// Radarr's `GrabbedReleaseInfo` from the grab's history, else what the
/// client shows with the quality and group read from the title.
fn movie_release(
    tracked: &TrackedDownload,
    grab: Option<&movies::MovieHistoryRow>,
) -> NoticeRelease {
    let parsed = parse_movie_title(&tracked.view.title, false);
    let text = |key: &str| {
        grab.and_then(|grab| grab.data[key].as_str())
            .map(str::to_owned)
    };
    let (quality, quality_version) = match grab {
        Some(grab) => (
            MovieQuality::find_by_id(grab.quality_id)
                .unwrap_or(MovieQuality::UNKNOWN)
                .name
                .to_owned(),
            i32::from(grab.revision_version),
        ),
        None => parsed.as_ref().map_or_else(
            || (MovieQuality::UNKNOWN.name.to_owned(), 1),
            |parsed| {
                (
                    parsed.quality.quality.name.to_owned(),
                    parsed.quality.revision.version,
                )
            },
        ),
    };
    NoticeRelease {
        title: grab.map_or_else(
            || tracked.view.title.clone(),
            |grab| grab.source_title.clone(),
        ),
        indexer: text("indexer").or_else(|| tracked.indexer.clone()),
        size: text("size")
            .and_then(|size| size.parse().ok())
            .unwrap_or(tracked.view.total_size),
        quality,
        quality_version,
        release_group: text("releaseGroup")
            .or_else(|| parsed.and_then(|parsed| parsed.release_group)),
        ..NoticeRelease::default()
    }
}

/// The download's title, size, status and messages, and its client.
fn describe_download(notice: &mut Notice, tracked: &TrackedDownload, client_type: &str) {
    notice.download_title = Some(tracked.view.title.clone());
    notice.download_size = Some(tracked.view.total_size);
    notice.download_status = Some(pascal_case(&tracked.status));
    notice.status_messages = tracked
        .status_messages
        .iter()
        .filter_map(|message| serde_json::to_value(message).ok())
        .collect();
    notice.download = Some(NoticeDownload {
        client: Some(tracked.download_client_name.clone()),
        client_type: Some(client_type.to_owned()),
        download_id: Some(tracked.view.download_id.clone()),
    });
}

async fn notice(
    connection: &mut sqlx::PgConnection,
    tracked: &TrackedDownload,
    client_type: &str,
    grabs: &[history::HistoryEntry],
) -> Result<Notice, sqlx::Error> {
    let event = Event::ManualInteractionRequired;
    let mut notice = match tracked.series_id {
        Some(series_id) => {
            notice_builder::series_notice(connection, event, series_id, &tracked.episode_ids)
                .await?
        }
        None => Notice::new(event),
    };
    notice.release = Some(notice_builder::download_release(
        &tracked.view.title,
        tracked.indexer.as_deref(),
        tracked.view.total_size,
        grabs,
    ));
    describe_download(&mut notice, tracked, client_type);
    Ok(notice)
}

/// `warning` → `Warning`, as upstream's enum names print.
fn pascal_case(name: &str) -> String {
    let mut chars = name.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statuses_print_as_upstream_enums() {
        assert_eq!(pascal_case("warning"), "Warning");
        assert_eq!(pascal_case(""), "");
    }
}
