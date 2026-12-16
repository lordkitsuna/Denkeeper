//! Upstream's `ManualInteractionRequiredEvent`: a download whose import is
//! blocked is announced once (`HasNotifiedManualInteractionRequired`, kept
//! in the database here so a restart doesn't repeat it).

use denkeeper_db::downloads::{self, TrackedDownload};
use denkeeper_db::history;
use denkeeper_db::sqlx::{self, Connection, PgPool};
use denkeeper_notifications::{Event, Notice, NoticeDownload};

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
