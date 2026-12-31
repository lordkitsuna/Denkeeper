//! Monitoring edits after a series is added (D19): season flags of the display
//! ordering, which carry to their episodes as upstream's
//! `SetMonitoredBySeason`, episode flags, and the display ordering by kind.

use sqlx::{PgConnection, PgPool};

use crate::library::ordering::set_display_ordering;

/// What [`set_season_monitored`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SeasonEdit {
    /// The display ordering has no such season.
    NoSuchSeason,
    Unchanged,
    /// The flag changed; this many episodes now match it.
    Changed {
        episodes: u64,
    },
}

/// Sets a display-ordering season's flag. Only a change carries to the
/// season's episodes, as upstream's `UpdateSeries` compares with the stored
/// season first.
pub async fn set_season_monitored(
    connection: &mut PgConnection,
    series_id: i32,
    season_number: i32,
    monitored: bool,
) -> Result<SeasonEdit, sqlx::Error> {
    let season = sqlx::query!(
        r#"
        SELECT s.ordering_id, s.monitored FROM ordering_seasons s
        JOIN orderings o ON o.id = s.ordering_id AND o.is_display
        WHERE o.series_id = $1 AND s.season_number = $2
        FOR UPDATE OF s
        "#,
        series_id,
        season_number,
    )
    .fetch_optional(&mut *connection)
    .await?;
    let Some(season) = season else {
        return Ok(SeasonEdit::NoSuchSeason);
    };
    if season.monitored == monitored {
        return Ok(SeasonEdit::Unchanged);
    }
    sqlx::query!(
        "UPDATE ordering_seasons SET monitored = $3 WHERE ordering_id = $1 AND season_number = $2",
        season.ordering_id,
        season_number,
        monitored,
    )
    .execute(&mut *connection)
    .await?;
    let episodes = sqlx::query!(
        r#"
        UPDATE episodes e SET monitored = $3
        WHERE e.series_id = $1 AND EXISTS (
            SELECT 1 FROM ordering_entries oe
            WHERE oe.ordering_id = $2 AND oe.episode_id = e.id AND oe.season_number = $4)
        "#,
        series_id,
        season.ordering_id,
        monitored,
        season_number,
    )
    .execute(connection)
    .await?;
    Ok(SeasonEdit::Changed {
        episodes: episodes.rows_affected(),
    })
}

/// Sets the flag on every listed episode that exists; returns how many.
pub async fn set_episodes_monitored(
    pool: &PgPool,
    episode_ids: &[i32],
    monitored: bool,
) -> Result<u64, sqlx::Error> {
    let updated = sqlx::query!(
        "UPDATE episodes SET monitored = $2 WHERE id = ANY($1)",
        episode_ids,
        monitored,
    )
    .execute(pool)
    .await?;
    Ok(updated.rows_affected())
}

/// How a refresh monitors the seasons it adds: `None` while the series'
/// add choices are pending (they set every season and episode once the
/// episodes exist), else whether the series monitors new items.
pub async fn new_items_monitored(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Option<bool>, sqlx::Error> {
    let row = sqlx::query!(
        "SELECT pending_add IS NOT NULL AS \"pending!\", monitor_new_items FROM series WHERE id = $1",
        series_id
    )
    .fetch_optional(connection)
    .await?;
    Ok(row
        .filter(|row| !row.pending)
        .map(|row| row.monitor_new_items == "all"))
}

/// Upstream's `GetMonitoredStatus` for episodes a refresh added: monitored
/// as their season of the display ordering (when it has none, monitored),
/// and never an episode 0 outside season 1.
pub async fn monitor_added_episodes(
    connection: &mut PgConnection,
    series_id: i32,
    episode_ids: &[i32],
) -> Result<(), sqlx::Error> {
    if episode_ids.is_empty() {
        return Ok(());
    }
    sqlx::query!(
        r#"
        UPDATE episodes e
        SET monitored = NOT (oe.episode_number = 0 AND oe.season_number <> 1)
                        AND COALESCE(os.monitored, true)
        FROM orderings o
        JOIN ordering_entries oe ON oe.ordering_id = o.id
        LEFT JOIN ordering_seasons os
            ON os.ordering_id = o.id AND os.season_number = oe.season_number
        WHERE o.series_id = $1 AND o.is_display
          AND oe.episode_id = e.id AND e.id = ANY($2)
        "#,
        series_id,
        episode_ids,
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The kinds of ordering the series has, each once, in id order.
pub async fn ordering_kinds(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Vec<String>, sqlx::Error> {
    let kinds = sqlx::query_scalar!(
        "SELECT kind FROM orderings WHERE series_id = $1 GROUP BY kind ORDER BY min(id)",
        series_id
    )
    .fetch_all(connection)
    .await?;
    Ok(kinds)
}

/// Whether the user picked the series' Episode Numbering (D246); `false`
/// for no such series.
pub async fn numbering_chosen(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<bool, sqlx::Error> {
    let chosen = sqlx::query_scalar!(
        "SELECT numbering_chosen FROM series WHERE id = $1",
        series_id
    )
    .fetch_optional(connection)
    .await?;
    Ok(chosen.unwrap_or(false))
}

/// Records whether the user picked the series' Episode Numbering (D246).
pub async fn set_numbering_chosen(
    connection: &mut PgConnection,
    series_id: i32,
    chosen: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET numbering_chosen = $2 WHERE id = $1",
        series_id,
        chosen
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Displays the series' first ordering of `kind`; `false` if it has none.
/// Nothing changes when that ordering is already displayed.
pub async fn display_ordering_kind(
    connection: &mut PgConnection,
    series_id: i32,
    kind: &str,
) -> Result<bool, sqlx::Error> {
    let wanted = sqlx::query!(
        "SELECT id, is_display FROM orderings WHERE series_id = $1 AND kind = $2 ORDER BY is_display DESC, id LIMIT 1",
        series_id,
        kind,
    )
    .fetch_optional(&mut *connection)
    .await?;
    match wanted {
        None => Ok(false),
        Some(ordering) if ordering.is_display => Ok(true),
        Some(ordering) => set_display_ordering(connection, series_id, ordering.id).await,
    }
}

/// Marks the episodes as searched now (upstream's `UpdateLastSearchTime`,
/// after an automatic search).
pub async fn set_last_search_time(pool: &PgPool, episode_ids: &[i32]) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE episodes SET last_search_time = now() WHERE id = ANY($1)",
        episode_ids
    )
    .execute(pool)
    .await?;
    Ok(())
}
