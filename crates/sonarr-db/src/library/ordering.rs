//! Orderings: the ways of numbering a series, and their entries (D14).

use sqlx::PgConnection;

/// Who defined an ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq, sqlx::Type)]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum OrderingProvider {
    Tmdb,
    Tvdb,
    /// Scene numbering (XEM and the like).
    Scene,
    /// Learned from confirmed imports or set by the user.
    User,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewOrdering {
    pub provider: OrderingProvider,
    /// API v5's season type: `official`, `dvd`, `absolute`, `alternate`, ...
    pub kind: String,
    /// The provider's own id for the ordering, such as a TMDB episode group id.
    pub provider_ref: Option<String>,
    pub name: String,
}

/// One line of an ordering: this number means this episode, or this part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NewOrderingEntry {
    pub ordering_id: i32,
    pub episode_id: i32,
    /// 0 for the whole episode; 1, 2, ... for pieces when the ordering splits it.
    pub part: i16,
    pub season_number: i32,
    pub episode_number: i32,
    pub absolute_number: Option<i32>,
}

/// Adds an ordering to a series (not the display one); returns its id.
pub async fn insert_ordering(
    connection: &mut PgConnection,
    series_id: i32,
    new: &NewOrdering,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO orderings (series_id, provider, kind, provider_ref, name)
        VALUES ($1, $2, $3, $4, $5)
        RETURNING id
        "#,
        series_id,
        new.provider as OrderingProvider,
        new.kind,
        new.provider_ref,
        new.name,
    )
    .fetch_one(connection)
    .await
}

/// Makes `ordering_id` the series' display ordering; `false` if it isn't one
/// of the series' orderings. Runs in a savepoint (a transaction of its own when
/// the caller has none): clear the old one, then set the new one, so the
/// one-display-per-series index never sees two.
pub async fn set_display_ordering(
    connection: &mut PgConnection,
    series_id: i32,
    ordering_id: i32,
) -> Result<bool, sqlx::Error> {
    use sqlx::Connection;

    let mut transaction = connection.begin().await?;
    sqlx::query!(
        "UPDATE orderings SET is_display = false WHERE series_id = $1 AND is_display",
        series_id,
    )
    .execute(&mut *transaction)
    .await?;
    let done = sqlx::query!(
        "UPDATE orderings SET is_display = true WHERE id = $1 AND series_id = $2",
        ordering_id,
        series_id,
    )
    .execute(&mut *transaction)
    .await?;
    if done.rows_affected() != 1 {
        // Leave the old display ordering in place.
        transaction.rollback().await?;
        return Ok(false);
    }
    transaction.commit().await?;
    Ok(true)
}

/// Adds an entry. The schema refuses an unknown ordering, and an episode of
/// another series.
pub async fn insert_entry(
    connection: &mut PgConnection,
    entry: &NewOrderingEntry,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        r#"
        INSERT INTO ordering_entries (ordering_id, episode_id, series_id, part, season_number,
                                      episode_number, absolute_number)
        -- An unknown ordering gives a NULL series_id, which the NOT NULL refuses.
        VALUES ($1, $2, (SELECT series_id FROM orderings WHERE id = $1), $3, $4, $5, $6)
        "#,
        entry.ordering_id,
        entry.episode_id,
        entry.part,
        entry.season_number,
        entry.episode_number,
        entry.absolute_number,
    )
    .execute(connection)
    .await?;
    Ok(())
}
