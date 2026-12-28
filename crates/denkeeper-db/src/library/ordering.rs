//! Orderings: the ways of numbering a series, and their entries (D14).

use sqlx::{PgConnection, PgExecutor};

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

/// An ordering as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ordering {
    pub id: i32,
    pub provider: OrderingProvider,
    pub kind: String,
    pub provider_ref: Option<String>,
    pub name: String,
    pub is_display: bool,
}

/// One season of an ordering, as the provider names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderingSeason {
    pub season_number: i32,
    pub title: Option<String>,
    /// API v5 `MediaCover`s: the provider's season poster (D73).
    pub images: Vec<serde_json::Value>,
}

pub async fn orderings_of(
    connection: &mut PgConnection,
    series_id: i32,
) -> Result<Vec<Ordering>, sqlx::Error> {
    sqlx::query_as!(
        Ordering,
        r#"
        SELECT id, provider AS "provider: OrderingProvider", kind, provider_ref, name, is_display
        FROM orderings WHERE series_id = $1 ORDER BY id
        "#,
        series_id,
    )
    .fetch_all(connection)
    .await
}

/// The id of the series' ordering with this provider, kind and reference,
/// created if missing; its name is updated to `new.name`.
pub async fn upsert_ordering(
    connection: &mut PgConnection,
    series_id: i32,
    new: &NewOrdering,
) -> Result<i32, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        INSERT INTO orderings (series_id, provider, kind, provider_ref, name)
        VALUES ($1, $2, $3, $4, $5)
        ON CONFLICT ON CONSTRAINT orderings_one_per_source DO UPDATE SET name = EXCLUDED.name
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

/// Replaces all entries of an ordering in one statement per step (delete, then
/// one multi-row insert).
pub async fn replace_entries(
    connection: &mut PgConnection,
    ordering_id: i32,
    entries: &[NewOrderingEntry],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM ordering_entries WHERE ordering_id = $1",
        ordering_id
    )
    .execute(&mut *connection)
    .await?;
    let mut episode_ids = Vec::with_capacity(entries.len());
    let mut parts = Vec::with_capacity(entries.len());
    let mut seasons = Vec::with_capacity(entries.len());
    let mut numbers = Vec::with_capacity(entries.len());
    let mut absolutes = Vec::with_capacity(entries.len());
    for entry in entries {
        episode_ids.push(entry.episode_id);
        parts.push(entry.part);
        seasons.push(entry.season_number);
        numbers.push(entry.episode_number);
        absolutes.push(entry.absolute_number);
    }
    sqlx::query!(
        r#"
        INSERT INTO ordering_entries (ordering_id, episode_id, series_id, part, season_number,
                                      episode_number, absolute_number)
        SELECT $1, e.episode_id, (SELECT series_id FROM orderings WHERE id = $1),
               e.part, e.season_number, e.episode_number, e.absolute_number
        FROM unnest($2::int4[], $3::int2[], $4::int4[], $5::int4[], $6::int4[])
             AS e(episode_id, part, season_number, episode_number, absolute_number)
        "#,
        ordering_id,
        &episode_ids,
        &parts,
        &seasons,
        &numbers,
        &absolutes as &[Option<i32>],
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// The ordering's seasons as stored, by number.
pub async fn ordering_seasons(
    executor: impl PgExecutor<'_>,
    ordering_id: i32,
) -> Result<Vec<OrderingSeason>, sqlx::Error> {
    let rows = sqlx::query!(
        r#"
        SELECT season_number, title, images FROM ordering_seasons
        WHERE ordering_id = $1 ORDER BY season_number
        "#,
        ordering_id,
    )
    .fetch_all(executor)
    .await?;
    let mut seasons = Vec::with_capacity(rows.len());
    for row in rows {
        // The schema checks `images` is an array.
        let images = match row.images {
            serde_json::Value::Array(images) => images,
            _ => Vec::new(),
        };
        seasons.push(OrderingSeason {
            season_number: row.season_number,
            title: row.title,
            images,
        });
    }
    Ok(seasons)
}

/// Makes the ordering's seasons exactly `seasons`, keeping the user's
/// `monitored` choice on seasons that stay. A new season is monitored
/// by `new_seasons` (upstream's `UpdateSeasons`: the series' "monitor new
/// items", season 0 never), or monitored when `None` (a series whose add
/// choices are still to be applied, which set every season).
pub async fn sync_ordering_seasons(
    connection: &mut PgConnection,
    ordering_id: i32,
    seasons: &[OrderingSeason],
    new_seasons: Option<bool>,
) -> Result<(), sqlx::Error> {
    let mut numbers = Vec::with_capacity(seasons.len());
    let mut titles = Vec::with_capacity(seasons.len());
    let mut images = Vec::with_capacity(seasons.len());
    for season in seasons {
        numbers.push(season.season_number);
        titles.push(season.title.clone());
        images.push(serde_json::Value::Array(season.images.clone()));
    }
    sqlx::query!(
        "DELETE FROM ordering_seasons WHERE ordering_id = $1 AND NOT (season_number = ANY($2))",
        ordering_id,
        &numbers,
    )
    .execute(&mut *connection)
    .await?;
    sqlx::query!(
        r#"
        INSERT INTO ordering_seasons (ordering_id, season_number, title, images, monitored)
        SELECT $1, s.season_number, s.title, s.images,
               CASE WHEN $5::bool IS NULL THEN true ELSE $5 AND s.season_number <> 0 END
        FROM unnest($2::int4[], $3::text[], $4::jsonb[]) AS s(season_number, title, images)
        ON CONFLICT (ordering_id, season_number)
            DO UPDATE SET title = EXCLUDED.title, images = EXCLUDED.images
        "#,
        ordering_id,
        &numbers,
        &titles as &[Option<String>],
        &images,
        new_seasons,
    )
    .execute(connection)
    .await?;
    Ok(())
}

pub async fn delete_ordering(
    connection: &mut PgConnection,
    ordering_id: i32,
) -> Result<(), sqlx::Error> {
    sqlx::query!("DELETE FROM orderings WHERE id = $1", ordering_id)
        .execute(connection)
        .await?;
    Ok(())
}
