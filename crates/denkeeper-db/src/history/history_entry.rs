//! History rows: one per episode and event.

use chrono::DateTime;
use chrono::Utc;
use serde_json::Value;
use sqlx::PgConnection;
use sqlx::PgPool;

use crate::history::HistoryEventType;

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryEntry {
    pub id: i32,
    pub series_id: i32,
    pub episode_id: i32,
    pub source_title: String,
    /// API v5 `QualityModel`.
    pub quality: Value,
    /// API v5 `Language` list.
    pub languages: Value,
    pub date: DateTime<Utc>,
    pub event_type: HistoryEventType,
    pub download_id: Option<String>,
    /// Upstream's string dictionary, camelCase keys.
    pub data: Value,
}

/// One event for several episodes: a row per episode.
#[derive(Debug, Clone, PartialEq)]
pub struct NewHistory {
    pub series_id: i32,
    pub episode_ids: Vec<i32>,
    pub source_title: String,
    pub quality: Value,
    pub languages: Value,
    pub event_type: HistoryEventType,
    pub download_id: Option<String>,
    pub data: Value,
}

impl NewHistory {
    /// Writes the rows in the caller's transaction.
    pub async fn insert(&self, connection: &mut PgConnection) -> Result<(), sqlx::Error> {
        self.insert_ids(connection).await.map(drop)
    }

    /// [`Self::insert`], returning the rows' ids (a version's history is
    /// linked by them; D186).
    pub async fn insert_ids(&self, connection: &mut PgConnection) -> Result<Vec<i32>, sqlx::Error> {
        sqlx::query_scalar!(
            r#"
            INSERT INTO history (series_id, episode_id, source_title, quality_id, revision_version,
                                 revision_real, revision_is_repack, languages, event_type,
                                 download_id, data)
            SELECT $1, episode, $3,
                   coalesce((SELECT q.id FROM qualities q WHERE q.id = history_quality_id($4)), 0),
                   history_revision_part($4, 'version', 1::int2),
                   history_revision_part($4, 'real', 0::int2),
                   coalesce(($4::jsonb -> 'revision' ->> 'isRepack')::boolean, false),
                   $5, $6::history_event_type, $7, $8
            FROM unnest($2::int4[]) AS episode
            RETURNING id
            "#,
            self.series_id,
            &self.episode_ids,
            self.source_title,
            self.quality,
            self.languages,
            self.event_type as HistoryEventType,
            self.download_id,
            self.data,
        )
        .fetch_all(connection)
        .await
    }
}

/// Which rows to read; empty or `None` fields don't filter.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    pub event_types: Vec<HistoryEventType>,
    pub episode_id: Option<i32>,
    pub download_id: Option<String>,
    pub series_ids: Vec<i32>,
    /// Language ids: a row with any of them.
    pub languages: Vec<i32>,
    /// Quality ids: a row of any of them.
    pub qualities: Vec<i32>,
}

impl HistoryFilter {
    /// Filters the ordered walks and the kept counts can't answer, so the
    /// rows are scanned (archived ones unpacked).
    fn scans(&self) -> bool {
        !self.languages.is_empty() || !self.qualities.is_empty()
    }
}

/// Each `(profile, quality)` pair's rank in that profile (upstream's
/// `QualityProfileQualityRanks`): three columns of one table, row by row.
/// A pair not listed ranks -1, as upstream's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct QualityRanks {
    pub profile_ids: Vec<i32>,
    pub quality_ids: Vec<i32>,
    pub ranks: Vec<i32>,
}

/// Upstream's sort keys for the paged history. Ties go by date, then id,
/// in the same direction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum HistorySort {
    #[default]
    Date,
    /// `series.sortTitle`.
    SeriesSortTitle,
    /// The quality's rank in its series' profile.
    Quality(QualityRanks),
}

/// [`history`] in `sort`'s order. The date's order walks the indexes
/// as [`history`] does; another scans every matching row, archived ones
/// unpacked, as no index holds it.
pub async fn history_sorted(
    pool: &PgPool,
    filter: &HistoryFilter,
    sort: &HistorySort,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    if *sort == HistorySort::Date {
        return history(pool, filter, oldest_first, limit, offset).await;
    }
    scanned_page(pool, filter, sort, oldest_first, limit, offset).await
}

/// A page of every row, recent and archived, that `filter` matches, in
/// `sort`'s order: one query over both, for the filters and sorts the
/// ordered walks can't serve.
async fn scanned_page(
    pool: &PgPool,
    filter: &HistoryFilter,
    sort: &HistorySort,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    let unranked = QualityRanks::default();
    let (key, ranks) = match sort {
        HistorySort::Date => ("date", &unranked),
        HistorySort::SeriesSortTitle => ("series", &unranked),
        HistorySort::Quality(ranks) => ("quality", ranks),
    };
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT r.id AS "id!", r.series_id AS "series_id!", r.episode_id AS "episode_id!",
               r.source_title AS "source_title!",
               history_quality_json(r.quality_id, r.revision_version, r.revision_real,
                                    r.revision_is_repack) AS "quality!",
               r.languages AS "languages!", r.date AS "date!",
               r.event_type AS "event_type!: HistoryEventType", r.download_id, r.data AS "data!"
        FROM (
            SELECT h.id, h.series_id, h.episode_id, h.event_type, h.date, h.quality_id,
                   h.revision_version, h.revision_real, h.revision_is_repack,
                   h.source_title, h.download_id, h.languages, h.data
            FROM history h
            WHERE (cardinality($4::int4[]) = 0 OR h.series_id = ANY($4))
            UNION ALL
            SELECT e.* FROM history_archive a
            CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) e
            WHERE (cardinality($4::int4[]) = 0 OR a.series_id = ANY($4))
              AND ($2::int4 IS NULL
                   OR a.series_id = (SELECT ep.series_id FROM episodes ep WHERE ep.id = $2))
        ) r
        JOIN series s ON s.id = r.series_id
        LEFT JOIN unnest($7::int4[], $8::int4[], $9::int4[])
                  AS ranked (profile_id, quality_id, rank)
               ON ranked.profile_id = s.quality_profile_id AND ranked.quality_id = r.quality_id
        WHERE (cardinality($1::history_event_type[]) = 0
               OR r.event_type = ANY($1::history_event_type[]))
          AND ($2::int4 IS NULL OR r.episode_id = $2)
          AND ($3::text IS NULL OR r.download_id = $3)
          AND (cardinality($5::int4[]) = 0
               OR EXISTS (SELECT 1 FROM jsonb_array_elements(r.languages) AS l
                          WHERE (l ->> 'id')::int4 = ANY($5)))
          AND (cardinality($6::int4[]) = 0 OR r.quality_id = ANY($6))
        ORDER BY
            CASE WHEN $10 = 'series' AND $11 THEN s.sort_title END ASC,
            CASE WHEN $10 = 'series' AND NOT $11 THEN s.sort_title END DESC,
            CASE WHEN $10 = 'quality' AND $11 THEN coalesce(ranked.rank, -1) END ASC,
            CASE WHEN $10 = 'quality' AND NOT $11 THEN coalesce(ranked.rank, -1) END DESC,
            CASE WHEN $11 THEN r.date END ASC,
            CASE WHEN NOT $11 THEN r.date END DESC,
            CASE WHEN $11 THEN r.id END ASC,
            CASE WHEN NOT $11 THEN r.id END DESC
        LIMIT $12 OFFSET $13
        "#,
        filter.event_types.as_slice() as &[HistoryEventType],
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
        &filter.languages,
        &filter.qualities,
        &ranks.profile_ids,
        &ranks.quality_ids,
        &ranks.ranks,
        key,
        oldest_first,
        limit,
        offset,
    )
    .fetch_all(pool)
    .await
}

/// How many rows, recent and archived, `filter` matches, scanning them
/// as [`scanned_page`] does.
async fn scanned_count(pool: &PgPool, filter: &HistoryFilter) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM (
            SELECT h.id, h.series_id, h.episode_id, h.event_type, h.date, h.quality_id,
                   h.revision_version, h.revision_real, h.revision_is_repack,
                   h.source_title, h.download_id, h.languages, h.data
            FROM history h
            WHERE (cardinality($4::int4[]) = 0 OR h.series_id = ANY($4))
            UNION ALL
            SELECT e.* FROM history_archive a
            CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) e
            WHERE (cardinality($4::int4[]) = 0 OR a.series_id = ANY($4))
              AND ($2::int4 IS NULL
                   OR a.series_id = (SELECT ep.series_id FROM episodes ep WHERE ep.id = $2))
        ) r
        WHERE (cardinality($1::history_event_type[]) = 0
               OR r.event_type = ANY($1::history_event_type[]))
          AND ($2::int4 IS NULL OR r.episode_id = $2)
          AND ($3::text IS NULL OR r.download_id = $3)
          AND (cardinality($5::int4[]) = 0
               OR EXISTS (SELECT 1 FROM jsonb_array_elements(r.languages) AS l
                          WHERE (l ->> 'id')::int4 = ANY($5)))
          AND (cardinality($6::int4[]) = 0 OR r.quality_id = ANY($6))
        "#,
        filter.event_types.as_slice() as &[HistoryEventType],
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
        &filter.languages,
        &filter.qualities,
    )
    .fetch_one(pool)
    .await
}

/// A page of rows, newest first unless `oldest_first`, from recent history
/// and the archive (migration 24) as one list.
///
/// The archive's newest event is the boundary: recent rows after it come
/// first (newest first) and page by index; archived rows and the few
/// recent rows at or before it (grabs of tracked downloads are never
/// archived) come after, merged. The archive is unpacked only for a page
/// that reaches past the rows after the boundary (newest first) or starts
/// before them (oldest first). A language or quality filter scans the
/// rows instead.
pub async fn history(
    pool: &PgPool,
    filter: &HistoryFilter,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    if filter.scans() {
        return scanned_page(
            pool,
            filter,
            &HistorySort::Date,
            oldest_first,
            limit,
            offset,
        )
        .await;
    }
    let boundary = archive_boundary(pool).await?;
    if oldest_first {
        let archived = archive_count(pool, filter, boundary).await?;
        let mut rows = Vec::new();
        if offset < archived {
            rows = archive_page(pool, filter, boundary, true, limit, offset).await?;
        }
        let wanted = limit - i64::try_from(rows.len()).unwrap_or(limit);
        if wanted > 0 {
            let start = (offset - archived).max(0);
            rows.extend(recent_page(pool, filter, boundary, true, wanted, start).await?);
        }
        return Ok(rows);
    }
    let mut rows = recent_page(pool, filter, boundary, false, limit, offset).await?;
    let got = i64::try_from(rows.len()).unwrap_or(limit);
    if got < limit {
        // With rows on this page, the recent ones end here; without, count
        // them to know where the archive starts.
        let recent = if got > 0 {
            offset + got
        } else {
            recent_count(pool, filter, boundary).await?
        };
        let start = (offset + got - recent).max(0);
        rows.extend(archive_page(pool, filter, boundary, false, limit - got, start).await?);
    }
    Ok(rows)
}

/// The newest archived event's date; with no archive, the Unix epoch
/// (before any history).
async fn archive_boundary(pool: &PgPool) -> Result<DateTime<Utc>, sqlx::Error> {
    let boundary = sqlx::query_scalar!(r#"SELECT max(last_date) FROM history_archive"#)
        .fetch_one(pool)
        .await?;
    Ok(boundary.unwrap_or(DateTime::<Utc>::UNIX_EPOCH))
}

/// A page of recent history after `boundary`. Two fixed orders rather than one chosen in
/// SQL: an `ORDER BY CASE ...` can't walk an index. The page's ids come
/// from an index-only walk of the `(…, date, id)` indexes, then only those
/// rows are read (D34).
async fn recent_page(
    pool: &PgPool,
    filter: &HistoryFilter,
    boundary: DateTime<Utc>,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    if oldest_first {
        sqlx::query_as!(
            HistoryEntry,
            r#"
            SELECT h.id, h.series_id, h.episode_id, h.source_title,
                   history_quality_json(h.quality_id, h.revision_version, h.revision_real,
                                        h.revision_is_repack) AS "quality!",
                   h.languages, h.date, h.event_type AS "event_type!: HistoryEventType", h.download_id, h.data
            FROM (
                SELECT id, date FROM history
                WHERE (cardinality($1::history_event_type[]) = 0 OR event_type = ANY($1::history_event_type[]))
                  AND ($2::int4 IS NULL OR episode_id = $2)
                  AND ($3::text IS NULL OR download_id = $3)
                  AND (cardinality($4::int4[]) = 0 OR series_id = ANY($4))
                  AND date > $7
                ORDER BY date, id
                LIMIT $5 OFFSET $6
            ) page
            JOIN history h ON h.id = page.id
            ORDER BY page.date, page.id
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
            filter.episode_id,
            filter.download_id,
            &filter.series_ids,
            limit,
            offset,
            boundary,
        )
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as!(
            HistoryEntry,
            r#"
            SELECT h.id, h.series_id, h.episode_id, h.source_title,
                   history_quality_json(h.quality_id, h.revision_version, h.revision_real,
                                        h.revision_is_repack) AS "quality!",
                   h.languages, h.date, h.event_type AS "event_type!: HistoryEventType", h.download_id, h.data
            FROM (
                SELECT id, date FROM history
                WHERE (cardinality($1::history_event_type[]) = 0 OR event_type = ANY($1::history_event_type[]))
                  AND ($2::int4 IS NULL OR episode_id = $2)
                  AND ($3::text IS NULL OR download_id = $3)
                  AND (cardinality($4::int4[]) = 0 OR series_id = ANY($4))
                  AND date > $7
                ORDER BY date DESC, id DESC
                LIMIT $5 OFFSET $6
            ) page
            JOIN history h ON h.id = page.id
            ORDER BY page.date DESC, page.id DESC
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
            filter.episode_id,
            filter.download_id,
            &filter.series_ids,
            limit,
            offset,
            boundary,
        )
        .fetch_all(pool)
        .await
    }
}

/// A page of archived history, with the recent rows at or before
/// `boundary`. A series or episode filter unpacks only that series' chunks;
/// otherwise only the years the page falls in (`page_years`).
async fn archive_page(
    pool: &PgPool,
    filter: &HistoryFilter,
    boundary: DateTime<Utc>,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    let (years, offset) = page_years(pool, filter, boundary, oldest_first, limit, offset).await?;
    if years.as_ref().is_some_and(Vec::is_empty) {
        return Ok(Vec::new());
    }
    if oldest_first {
        sqlx::query_as!(
            HistoryEntry,
            r#"
            SELECT id AS "id!", series_id AS "series_id!", episode_id AS "episode_id!",
                   source_title AS "source_title!",
                   history_quality_json(quality_id, revision_version, revision_real,
                                        revision_is_repack) AS "quality!",
                   languages AS "languages!", date AS "date!",
                   event_type AS "event_type!: HistoryEventType", download_id, data AS "data!"
            FROM (
                SELECT r.* FROM history_archive a
                CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
                WHERE (cardinality($4::int4[]) = 0 OR a.series_id = ANY($4))
                  AND ($2::int4 IS NULL
                       OR a.series_id = (SELECT e.series_id FROM episodes e WHERE e.id = $2))
                  AND ($8::int2[] IS NULL OR a.year = ANY($8))
                UNION ALL
                SELECT h.id, h.series_id, h.episode_id, h.event_type, h.date, h.quality_id,
                       h.revision_version, h.revision_real, h.revision_is_repack,
                       h.source_title, h.download_id, h.languages, h.data
                FROM history h
                WHERE h.date <= $7
                  AND (cardinality($4::int4[]) = 0 OR h.series_id = ANY($4))
                  AND ($8::int2[] IS NULL
                       OR extract(year FROM h.date AT TIME ZONE 'UTC')::int2 = ANY($8))
            ) r
            WHERE (cardinality($1::history_event_type[]) = 0
                   OR r.event_type = ANY($1::history_event_type[]))
              AND ($2::int4 IS NULL OR r.episode_id = $2)
              AND ($3::text IS NULL OR r.download_id = $3)
            ORDER BY date, id
            LIMIT $5 OFFSET $6
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
            filter.episode_id,
            filter.download_id,
            &filter.series_ids,
            limit,
            offset,
            boundary,
            years.as_deref(),
        )
        .fetch_all(pool)
        .await
    } else {
        sqlx::query_as!(
            HistoryEntry,
            r#"
            SELECT id AS "id!", series_id AS "series_id!", episode_id AS "episode_id!",
                   source_title AS "source_title!",
                   history_quality_json(quality_id, revision_version, revision_real,
                                        revision_is_repack) AS "quality!",
                   languages AS "languages!", date AS "date!",
                   event_type AS "event_type!: HistoryEventType", download_id, data AS "data!"
            FROM (
                SELECT r.* FROM history_archive a
                CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
                WHERE (cardinality($4::int4[]) = 0 OR a.series_id = ANY($4))
                  AND ($2::int4 IS NULL
                       OR a.series_id = (SELECT e.series_id FROM episodes e WHERE e.id = $2))
                  AND ($8::int2[] IS NULL OR a.year = ANY($8))
                UNION ALL
                SELECT h.id, h.series_id, h.episode_id, h.event_type, h.date, h.quality_id,
                       h.revision_version, h.revision_real, h.revision_is_repack,
                       h.source_title, h.download_id, h.languages, h.data
                FROM history h
                WHERE h.date <= $7
                  AND (cardinality($4::int4[]) = 0 OR h.series_id = ANY($4))
                  AND ($8::int2[] IS NULL
                       OR extract(year FROM h.date AT TIME ZONE 'UTC')::int2 = ANY($8))
            ) r
            WHERE (cardinality($1::history_event_type[]) = 0
                   OR r.event_type = ANY($1::history_event_type[]))
              AND ($2::int4 IS NULL OR r.episode_id = $2)
              AND ($3::text IS NULL OR r.download_id = $3)
            ORDER BY date DESC, id DESC
            LIMIT $5 OFFSET $6
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
            filter.episode_id,
            filter.download_id,
            &filter.series_ids,
            limit,
            offset,
            boundary,
            years.as_deref(),
        )
        .fetch_all(pool)
        .await
    }
}

/// The UTC years a page of archived history falls in, and the offset into
/// the first of them, found from each chunk's counts without unpacking.
/// `None` (all years, offset unchanged) for an episode or download filter,
/// whose counts would need unpacking; an empty list for a page past the end.
async fn page_years(
    pool: &PgPool,
    filter: &HistoryFilter,
    boundary: DateTime<Utc>,
    oldest_first: bool,
    limit: i64,
    offset: i64,
) -> Result<(Option<Vec<i16>>, i64), sqlx::Error> {
    if filter.episode_id.is_some() || filter.download_id.is_some() {
        return Ok((None, offset));
    }
    let mut years = sqlx::query!(
        r#"
        SELECT year AS "year!", sum(n)::int8 AS "count!"
        FROM (
            SELECT a.year, c.value::int8 AS n
            FROM history_archive a, jsonb_each_text(a.event_counts) c
            WHERE (cardinality($2::int4[]) = 0 OR a.series_id = ANY($2))
              AND (cardinality($1::history_event_type[]) = 0 OR c.key = ANY($1::history_event_type[]::text[]))
            UNION ALL
            SELECT extract(year FROM date AT TIME ZONE 'UTC')::int2, 1 FROM history
            WHERE date <= $3
              AND (cardinality($2::int4[]) = 0 OR series_id = ANY($2))
              AND (cardinality($1::history_event_type[]) = 0
                   OR event_type = ANY($1::history_event_type[]))
        ) counts
        GROUP BY year
        ORDER BY year
        "#,
        filter.event_types.as_slice() as &[HistoryEventType],
        &filter.series_ids,
        boundary,
    )
    .fetch_all(pool)
    .await?;
    if !oldest_first {
        years.reverse();
    }
    let mut skip = offset;
    let mut chosen = Vec::new();
    let mut covered = 0;
    for year in years {
        if chosen.is_empty() && skip >= year.count {
            skip -= year.count;
            continue;
        }
        chosen.push(year.year);
        covered += year.count;
        if covered >= skip + limit {
            break;
        }
    }
    Ok((Some(chosen), skip))
}

/// How many rows `filter` matches, recent and archived. With no filter
/// but event types, the counts the database keeps per event type answer
/// it (`history_counts`, migrations 18 and 24); a language or quality
/// filter scans the rows.
pub async fn history_count(pool: &PgPool, filter: &HistoryFilter) -> Result<i64, sqlx::Error> {
    if filter.scans() {
        return scanned_count(pool, filter).await;
    }
    if only_event_types(filter) {
        return sqlx::query_scalar!(
            r#"
            SELECT coalesce(sum(count), 0)::int8 AS "count!" FROM history_counts
            WHERE cardinality($1::history_event_type[]) = 0 OR event_type = ANY($1::history_event_type[])
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
        )
        .fetch_one(pool)
        .await;
    }
    let boundary = archive_boundary(pool).await?;
    Ok(recent_count(pool, filter, boundary).await? + archive_count(pool, filter, boundary).await?)
}

fn only_event_types(filter: &HistoryFilter) -> bool {
    filter.episode_id.is_none() && filter.download_id.is_none() && filter.series_ids.is_empty()
}

/// Recent rows after `boundary` that `filter` matches.
async fn recent_count(
    pool: &PgPool,
    filter: &HistoryFilter,
    boundary: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!" FROM history
        WHERE (cardinality($1::history_event_type[]) = 0 OR event_type = ANY($1::history_event_type[]))
          AND ($2::int4 IS NULL OR episode_id = $2)
          AND ($3::text IS NULL OR download_id = $3)
          AND (cardinality($4::int4[]) = 0 OR series_id = ANY($4))
          AND date > $5
        "#,
        filter.event_types.as_slice() as &[HistoryEventType],
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
        boundary,
    )
    .fetch_one(pool)
    .await
}

/// Archived rows `filter` matches, with the recent rows at or before
/// `boundary`: from each chunk's counts per event type unless an episode
/// or download is asked for, which unpacks.
async fn archive_count(
    pool: &PgPool,
    filter: &HistoryFilter,
    boundary: DateTime<Utc>,
) -> Result<i64, sqlx::Error> {
    if filter.episode_id.is_none() && filter.download_id.is_none() {
        return sqlx::query_scalar!(
            r#"
            SELECT (
                SELECT coalesce(sum(c.value::int8), 0)
                FROM history_archive a, jsonb_each_text(a.event_counts) c
                WHERE (cardinality($2::int4[]) = 0 OR a.series_id = ANY($2))
                  AND (cardinality($1::history_event_type[]) = 0 OR c.key = ANY($1::history_event_type[]::text[]))
            )::int8 + (
                SELECT count(*) FROM history
                WHERE date <= $3
                  AND (cardinality($2::int4[]) = 0 OR series_id = ANY($2))
                  AND (cardinality($1::history_event_type[]) = 0
                       OR event_type = ANY($1::history_event_type[]))
            ) AS "count!"
            "#,
            filter.event_types.as_slice() as &[HistoryEventType],
            &filter.series_ids,
            boundary,
        )
        .fetch_one(pool)
        .await;
    }
    sqlx::query_scalar!(
        r#"
        SELECT count(*) AS "count!"
        FROM (
            SELECT r.* FROM history_archive a
            CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
            WHERE (cardinality($4::int4[]) = 0 OR a.series_id = ANY($4))
              AND ($2::int4 IS NULL
                   OR a.series_id = (SELECT e.series_id FROM episodes e WHERE e.id = $2))
            UNION ALL
            SELECT h.id, h.series_id, h.episode_id, h.event_type, h.date, h.quality_id,
                   h.revision_version, h.revision_real, h.revision_is_repack, h.source_title,
                   h.download_id, h.languages, h.data
            FROM history h
            WHERE h.date <= $5 AND (cardinality($4::int4[]) = 0 OR h.series_id = ANY($4))
        ) r
        WHERE (cardinality($1::history_event_type[]) = 0
               OR r.event_type = ANY($1::history_event_type[]))
          AND ($2::int4 IS NULL OR r.episode_id = $2)
          AND ($3::text IS NULL OR r.download_id = $3)
        "#,
        filter.event_types.as_slice() as &[HistoryEventType],
        filter.episode_id,
        filter.download_id,
        &filter.series_ids,
        boundary,
    )
    .fetch_one(pool)
    .await
}

/// Rows since `date`, oldest first (upstream's `Since`), archived ones
/// included when `date` reaches back that far.
pub async fn history_since(
    pool: &PgPool,
    date: DateTime<Utc>,
    event_type: Option<HistoryEventType>,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id AS "id!", series_id AS "series_id!", episode_id AS "episode_id!",
               source_title AS "source_title!", quality AS "quality!", languages AS "languages!",
               date AS "date!", event_type AS "event_type!: HistoryEventType", download_id, data AS "data!"
        FROM (
            SELECT id, series_id, episode_id, source_title,
                   history_quality_json(quality_id, revision_version, revision_real,
                                        revision_is_repack) AS quality,
                   languages, date, event_type, download_id, data
            FROM history
            WHERE date >= $1 AND ($2::history_event_type IS NULL OR event_type = $2::history_event_type)
            UNION ALL
            SELECT r.id, r.series_id, r.episode_id, r.source_title,
                   history_quality_json(r.quality_id, r.revision_version, r.revision_real,
                                        r.revision_is_repack),
                   r.languages, r.date, r.event_type, r.download_id, r.data
            FROM history_archive a
            CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
            WHERE a.last_date >= $1 AND r.date >= $1
              AND ($2::history_event_type IS NULL OR r.event_type = $2::history_event_type)
        ) rows
        ORDER BY date, id
        "#,
        date,
        event_type as Option<HistoryEventType>,
    )
    .fetch_all(pool)
    .await
}

/// An episode's most recent history event (upstream's `MostRecentForEpisode`).
#[derive(Debug, Clone, PartialEq)]
pub struct LatestEvent {
    pub episode_id: i32,
    pub event_type: HistoryEventType,
    pub date: DateTime<Utc>,
    pub quality: Value,
    pub source_title: String,
    pub data: Value,
}

/// Each episode of the series with history, by its latest event, archived
/// events included.
pub async fn latest_events(pool: &PgPool, series_id: i32) -> Result<Vec<LatestEvent>, sqlx::Error> {
    latest_events_for(pool, series_id, None).await
}

/// [`latest_events`] of one version (D186): the main version's (rows
/// linked to no version) for `None`, else the rows linked to it.
pub async fn latest_events_for(
    pool: &PgPool,
    series_id: i32,
    version_id: Option<i32>,
) -> Result<Vec<LatestEvent>, sqlx::Error> {
    sqlx::query_as!(
        LatestEvent,
        r#"
        SELECT DISTINCT ON (episode_id) episode_id AS "episode_id!",
               event_type AS "event_type!: HistoryEventType", date AS "date!",
               history_quality_json(quality_id, revision_version, revision_real,
                                    revision_is_repack) AS "quality!",
               source_title AS "source_title!", data AS "data!"
        FROM (
            SELECT id, episode_id, event_type, date, quality_id, revision_version, revision_real,
                   revision_is_repack, source_title, data
            FROM history WHERE series_id = $1
            UNION ALL
            SELECT r.id, r.episode_id, r.event_type, r.date, r.quality_id, r.revision_version,
                   r.revision_real, r.revision_is_repack, r.source_title, r.data
            FROM history_archive a
            CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
            WHERE a.series_id = $1
        ) events
        WHERE CASE WHEN $2::integer IS NULL
                   THEN NOT EXISTS (SELECT 1 FROM history_series_versions v
                                    WHERE v.history_id = events.id)
                   ELSE EXISTS (SELECT 1 FROM history_series_versions v
                                WHERE v.history_id = events.id AND v.version_id = $2)
              END
        ORDER BY episode_id, date DESC, id DESC
        "#,
        series_id,
        version_id,
    )
    .fetch_all(pool)
    .await
}

/// One row by id, recent or archived.
pub async fn history_entry(pool: &PgPool, id: i32) -> Result<Option<HistoryEntry>, sqlx::Error> {
    let recent = sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title,
               history_quality_json(quality_id, revision_version, revision_real,
                                    revision_is_repack) AS "quality!",
               languages, date, event_type AS "event_type!: HistoryEventType", download_id, data
        FROM history WHERE id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await?;
    if recent.is_some() {
        return Ok(recent);
    }
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT r.id AS "id!", r.series_id AS "series_id!", r.episode_id AS "episode_id!",
                   r.source_title AS "source_title!",
                   history_quality_json(r.quality_id, r.revision_version, r.revision_real,
                                        r.revision_is_repack) AS "quality!",
                   r.languages AS "languages!", r.date AS "date!",
                   r.event_type AS "event_type!: HistoryEventType", r.download_id, r.data AS "data!"
        FROM history_archive a
        CROSS JOIN LATERAL history_archive_entries(a.series_id, a.rows) r
        WHERE $1 BETWEEN a.min_id AND a.max_id AND r.id = $1
        "#,
        id
    )
    .fetch_optional(pool)
    .await
}

/// Moves history dated before `cutoff` into the archive (migration 24),
/// except a tracked download's grabs and outcomes and open grabs, which no
/// later outcome of their download follows (migration 137). Returns how
/// many rows moved.
pub async fn archive_history(pool: &PgPool, cutoff: DateTime<Utc>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar!(r#"SELECT history_archive_move($1) AS "moved!""#, cutoff)
        .fetch_one(pool)
        .await
}

/// A download's `grabbed` rows, newest first (upstream's
/// `GetGrabbedHistory`). Recent history only: grabs of tracked downloads
/// and open grabs are never archived.
pub async fn grabbed_history(
    pool: &PgPool,
    download_id: &str,
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title,
               history_quality_json(quality_id, revision_version, revision_real,
                                    revision_is_repack) AS "quality!",
               languages, date, event_type AS "event_type!: HistoryEventType", download_id, data
        FROM history WHERE download_id = $1 AND event_type = 'grabbed'
        ORDER BY date DESC, id DESC
        "#,
        download_id
    )
    .fetch_all(pool)
    .await
}

/// [`grabbed_history`] of several downloads at once (a poll's items
/// without a grab time; D181): the newest grab's rows first, a grab's
/// episodes in release order (the order they were written in).
pub async fn grabbed_history_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title,
               history_quality_json(quality_id, revision_version, revision_real,
                                    revision_is_repack) AS "quality!",
               languages, date, event_type AS "event_type!: HistoryEventType", download_id, data
        FROM history WHERE download_id = ANY($1) AND event_type = 'grabbed'
        ORDER BY date DESC, id
        "#,
        download_ids
    )
    .fetch_all(pool)
    .await
}

/// The rows that say what became of each of `download_ids` after a grab
/// (upstream's download history: imported from it, failed, ignored), any
/// order: the state a download whose tracked row was lost comes back in
/// (D181's poll reads them at once).
pub async fn download_outcomes_of_downloads(
    pool: &PgPool,
    download_ids: &[String],
) -> Result<Vec<HistoryEntry>, sqlx::Error> {
    if download_ids.is_empty() {
        return Ok(Vec::new());
    }
    sqlx::query_as!(
        HistoryEntry,
        r#"
        SELECT id, series_id, episode_id, source_title,
               history_quality_json(quality_id, revision_version, revision_real,
                                    revision_is_repack) AS "quality!",
               languages, date, event_type AS "event_type!: HistoryEventType", download_id, data
        FROM history
        WHERE download_id = ANY($1)
          AND event_type IN ('downloadFolderImported', 'downloadFailed', 'downloadIgnored')
        "#,
        download_ids
    )
    .fetch_all(pool)
    .await
}
