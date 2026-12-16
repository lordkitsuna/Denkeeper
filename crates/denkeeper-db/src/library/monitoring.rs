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
