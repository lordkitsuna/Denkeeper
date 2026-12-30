//! Scene numbering's storage (D77): an ordering's numbers read back, the
//! scene ordering's entries with where each number came from, the
//! series' `use_scene_numbering` flag, and its scene titles (D79).

use denkeeper_parser::title_parser::clean_series_title;
use sqlx::{PgConnection, PgExecutor};

/// One whole-episode number of an ordering.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrderingNumber {
    pub episode_id: i32,
    pub season_number: i32,
    pub episode_number: i32,
    pub absolute_number: Option<i32>,
}

/// Where a scene number came from (migration 48's `scene_source`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SceneSource {
    /// TheXEM's mapping.
    Mapped,
    /// Upstream's `ExtrapolateMappings`: shown as unverified.
    Extrapolated,
    /// TMDB's aired number, for an episode XEM doesn't map.
    Fallback,
}

impl SceneSource {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mapped => "mapped",
            Self::Extrapolated => "extrapolated",
            Self::Fallback => "fallback",
        }
    }
}

/// One scene ordering entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SceneEntry {
    pub number: OrderingNumber,
    pub source: SceneSource,
}

/// The ordering's whole-episode numbers, by season and episode.
pub async fn ordering_numbers(
    executor: impl PgExecutor<'_>,
    ordering_id: i32,
) -> Result<Vec<OrderingNumber>, sqlx::Error> {
    sqlx::query_as!(
        OrderingNumber,
        "SELECT episode_id, season_number, episode_number, absolute_number
         FROM ordering_entries WHERE ordering_id = $1 AND part = 0
         ORDER BY season_number, episode_number, episode_id",
        ordering_id,
    )
    .fetch_all(executor)
    .await
}

/// Makes the scene ordering's entries exactly `entries`.
pub async fn replace_scene_entries(
    connection: &mut PgConnection,
    ordering_id: i32,
    entries: &[SceneEntry],
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "DELETE FROM ordering_entries WHERE ordering_id = $1",
        ordering_id
    )
    .execute(&mut *connection)
    .await?;
    let mut episode_ids = Vec::with_capacity(entries.len());
    let mut seasons = Vec::with_capacity(entries.len());
    let mut numbers = Vec::with_capacity(entries.len());
    let mut absolutes = Vec::with_capacity(entries.len());
    let mut sources = Vec::with_capacity(entries.len());
    for entry in entries {
        episode_ids.push(entry.number.episode_id);
        seasons.push(entry.number.season_number);
        numbers.push(entry.number.episode_number);
        absolutes.push(entry.number.absolute_number);
        sources.push(entry.source.as_str());
    }
    sqlx::query!(
        r#"
        INSERT INTO ordering_entries (ordering_id, episode_id, series_id, part, season_number,
                                      episode_number, absolute_number, scene_source)
        SELECT $1, e.episode_id, (SELECT series_id FROM orderings WHERE id = $1),
               0, e.season_number, e.episode_number, e.absolute_number, e.scene_source
        FROM unnest($2::int4[], $3::int4[], $4::int4[], $5::int4[], $6::text[])
             AS e(episode_id, season_number, episode_number, absolute_number, scene_source)
        "#,
        ordering_id,
        &episode_ids,
        &seasons,
        &numbers,
        &absolutes as &[Option<i32>],
        &sources as &[&str],
    )
    .execute(connection)
    .await?;
    Ok(())
}

/// Upstream's `Series.UseSceneNumbering`, kept by the XEM update.
pub async fn set_use_scene_numbering(
    executor: impl PgExecutor<'_>,
    series_id: i32,
    use_scene_numbering: bool,
) -> Result<(), sqlx::Error> {
    sqlx::query!(
        "UPDATE series SET use_scene_numbering = $2 WHERE id = $1",
        series_id,
        use_scene_numbering,
    )
    .execute(executor)
    .await?;
    Ok(())
}

/// A title the scene uses for the series, for one scene season or all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SceneTitle {
    pub title: String,
    pub scene_season_number: Option<i32>,
}

/// Makes the series' alternate titles exactly `titles` (XEM is their only
/// source; D79). Clean titles are the parser's, as matching compares.
/// The delete and the insert are one transaction (a savepoint inside
/// the caller's).
pub async fn replace_scene_titles(
    connection: &mut PgConnection,
    series_id: i32,
    titles: &[SceneTitle],
) -> Result<(), sqlx::Error> {
    let mut transaction = sqlx::Connection::begin(&mut *connection).await?;
    sqlx::query!(
        "DELETE FROM alternate_titles WHERE series_id = $1",
        series_id
    )
    .execute(&mut *transaction)
    .await?;
    let kept: Vec<&SceneTitle> = titles
        .iter()
        .filter(|title| !title.title.trim().is_empty())
        .collect();
    let names: Vec<&str> = kept.iter().map(|title| title.title.trim()).collect();
    let clean: Vec<String> = kept
        .iter()
        .map(|title| clean_series_title(&title.title))
        .collect();
    let seasons: Vec<Option<i32>> = kept.iter().map(|title| title.scene_season_number).collect();
    sqlx::query!(
        r#"
        INSERT INTO alternate_titles (series_id, title, clean_title, scene_season_number)
        SELECT $1, t.title, t.clean_title, t.season
        FROM unnest($2::text[], $3::text[], $4::int4[]) AS t(title, clean_title, season)
        "#,
        series_id,
        &names as &[&str],
        &clean,
        &seasons as &[Option<i32>],
    )
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await
}
