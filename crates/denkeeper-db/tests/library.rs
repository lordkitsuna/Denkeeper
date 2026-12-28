//! Library schema against a real PostgreSQL 19 (one fresh database per test).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisode, NewEpisodeFile, NewOrdering,
    NewOrderingEntry, NewSeries, OrderingProvider, SeriesType,
};
use serde_json::json;
use sqlx::{PgConnection, PgPool};

fn new_series(title: &str) -> NewSeries {
    let slug = title.to_lowercase().replace(' ', "-");
    NewSeries {
        title: title.to_owned(),
        sort_title: title.to_lowercase(),
        clean_title: title.to_lowercase().replace(' ', ""),
        title_slug: slug,
        path: format!("/tv/{title}"),
        metadata_provider: MetadataProvider::Tmdb,
        series_type: SeriesType::Standard,
        quality_profile_id: 1,
        monitored: true,
        season_folder: true,
    }
}

async fn episode(connection: &mut PgConnection, series_id: i32, title: &str) -> i32 {
    let new = NewEpisode {
        title: Some(title.to_owned()),
        ..NewEpisode::default()
    };
    library::insert_episode(connection, series_id, &new)
        .await
        .unwrap()
}

async fn ordering(connection: &mut PgConnection, series_id: i32, kind: &str) -> i32 {
    let new = NewOrdering {
        provider: OrderingProvider::Tmdb,
        kind: kind.to_owned(),
        provider_ref: None,
        name: kind.to_owned(),
    };
    library::insert_ordering(connection, series_id, &new)
        .await
        .unwrap()
}

async fn entry(
    connection: &mut PgConnection,
    ordering_id: i32,
    episode_id: i32,
    part: i16,
    number: (i32, i32),
) {
    let entry = NewOrderingEntry {
        ordering_id,
        episode_id,
        part,
        season_number: number.0,
        episode_number: number.1,
        absolute_number: None,
    };
    library::insert_entry(connection, &entry).await.unwrap();
}

fn file(series_id: i32, name: &str) -> NewEpisodeFile {
    NewEpisodeFile {
        series_id,
        relative_path: format!("Season 1/{name}.mkv"),
        size: 1_000,
        scene_name: None,
        release_group: None,
        quality: json!({"quality": {"id": 1, "name": "SDTV"}}),
    }
}

fn whole(episode_id: i32) -> Coverage {
    Coverage {
        episode_id,
        part: 0,
    }
}

async fn file_count(pool: &PgPool) -> i64 {
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM episode_files")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_show_can_only_be_in_the_library_once(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let first = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let second = library::insert_series(&mut connection, &new_series("Other Show"))
        .await
        .unwrap();
    library::set_series_external_id(&mut connection, first, ExternalProvider::Tmdb, "1394")
        .await
        .unwrap();

    let duplicate =
        library::set_series_external_id(&mut connection, second, ExternalProvider::Tmdb, "1394")
            .await;
    assert!(
        duplicate.is_err(),
        "the same TMDB id on two series must be refused"
    );
    assert_eq!(
        library::series_by_external_id(&pool, ExternalProvider::Tmdb, "1394")
            .await
            .unwrap(),
        Some(first)
    );

    // Single-id providers replace; MAL and AniList may list several.
    library::set_series_external_id(&mut connection, first, ExternalProvider::Tmdb, "999")
        .await
        .unwrap();
    assert_eq!(
        library::series_by_external_id(&pool, ExternalProvider::Tmdb, "1394")
            .await
            .unwrap(),
        None
    );
    library::set_series_external_id(&mut connection, first, ExternalProvider::Mal, "10")
        .await
        .unwrap();
    library::set_series_external_id(&mut connection, first, ExternalProvider::Mal, "11")
        .await
        .unwrap();
    assert_eq!(
        library::series_by_external_id(&pool, ExternalProvider::Mal, "11")
            .await
            .unwrap(),
        Some(first)
    );

    let series = library::get_series(&pool, first).await.unwrap().unwrap();
    assert_eq!(series.title, "Kim Possible");
    assert_eq!(series.metadata_provider, MetadataProvider::Tmdb);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn one_display_ordering_per_series(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let other = library::insert_series(&mut connection, &new_series("Other"))
        .await
        .unwrap();
    let official = ordering(&mut connection, series, "official").await;
    let dvd = ordering(&mut connection, series, "dvd").await;
    let foreign = ordering(&mut connection, other, "official").await;

    assert!(
        library::set_display_ordering(&mut connection, series, official)
            .await
            .unwrap(),
        "the series' own ordering can be displayed"
    );
    assert!(
        library::set_display_ordering(&mut connection, series, dvd)
            .await
            .unwrap(),
        "the display ordering can change to another of its own"
    );
    // Another series' ordering is refused and the current one stays.
    assert!(
        !library::set_display_ordering(&mut connection, series, foreign)
            .await
            .unwrap(),
        "another series' ordering is refused"
    );
    let displayed: Vec<i32> =
        sqlx::query_scalar("SELECT id FROM orderings WHERE series_id = $1 AND is_display")
            .bind(series)
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(displayed, vec![dvd]);

    let second_display = sqlx::query("UPDATE orderings SET is_display = true WHERE id = $1")
        .bind(official)
        .execute(&pool)
        .await;
    assert!(
        second_display.is_err(),
        "the schema allows one display ordering per series"
    );
}

/// The Kim Possible case: the same three episodes, numbered two ways. In "dvd"
/// the first is split into two segments and the other two share one number.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn switching_the_display_ordering_renumbers_and_keeps_files(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let a = episode(&mut connection, series, "A").await;
    let b = episode(&mut connection, series, "B").await;
    let c = episode(&mut connection, series, "C").await;
    let unlisted = episode(&mut connection, series, "Unlisted special").await;

    let official = ordering(&mut connection, series, "official").await;
    entry(&mut connection, official, a, 0, (1, 1)).await;
    entry(&mut connection, official, b, 0, (1, 2)).await;
    entry(&mut connection, official, c, 0, (1, 3)).await;
    let dvd = ordering(&mut connection, series, "dvd").await;
    entry(&mut connection, dvd, a, 1, (1, 1)).await;
    entry(&mut connection, dvd, a, 2, (1, 2)).await;
    entry(&mut connection, dvd, b, 0, (1, 3)).await;
    entry(&mut connection, dvd, c, 0, (1, 3)).await;

    let file_a = library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(a)])
        .await
        .unwrap();

    library::set_display_ordering(&mut connection, series, official)
        .await
        .unwrap();
    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    let numbers: Vec<_> = shown
        .iter()
        .map(|e| (e.id, e.season_number, e.episode_number))
        .collect();
    assert_eq!(
        numbers,
        vec![
            (a, Some(1), Some(1)),
            (b, Some(1), Some(2)),
            (c, Some(1), Some(3)),
            (unlisted, None, None)
        ]
    );
    assert_eq!(shown[0].episode_file_id, Some(file_a));

    library::set_display_ordering(&mut connection, series, dvd)
        .await
        .unwrap();
    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    let numbers: Vec<_> = shown.iter().map(|e| (e.id, e.episode_number)).collect();
    assert_eq!(
        numbers,
        vec![(a, Some(1)), (b, Some(3)), (c, Some(3)), (unlisted, None)]
    );
    assert_eq!(
        shown[0].episode_file_id,
        Some(file_a),
        "the file stays with its episode"
    );

    assert_eq!(
        library::episodes_numbered(&pool, dvd, 1, 3).await.unwrap(),
        vec![b, c]
    );
    assert_eq!(
        library::episodes_numbered(&pool, dvd, 1, 2).await.unwrap(),
        vec![a]
    );
    assert_eq!(
        library::episodes_numbered(&pool, official, 1, 2)
            .await
            .unwrap(),
        vec![b]
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_never_has_two_files(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let a = episode(&mut connection, series, "A").await;
    let b = episode(&mut connection, series, "B").await;

    library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(a)])
        .await
        .unwrap();
    let again =
        library::insert_episode_file(&mut connection, &file(series, "a2"), &[whole(b), whole(a)])
            .await;
    assert!(
        again.is_err(),
        "a second file for episode A must be refused"
    );
    assert_eq!(
        file_count(&pool).await,
        1,
        "the refused file must not be left half-inserted"
    );

    // A multi-episode file is fine.
    library::insert_episode_file(&mut connection, &file(series, "b"), &[whole(b)])
        .await
        .unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn split_episodes_take_one_file_per_part_but_never_whole_and_parts(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let a = episode(&mut connection, series, "A").await;
    let b = episode(&mut connection, series, "B").await;

    let part = |part| Coverage {
        episode_id: a,
        part,
    };
    library::insert_episode_file(&mut connection, &file(series, "a1"), &[part(1)])
        .await
        .unwrap();
    library::insert_episode_file(&mut connection, &file(series, "a2"), &[part(2)])
        .await
        .unwrap();
    // Parts held, so the whole episode can't be added on top (the trigger).
    let whole_on_parts =
        library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(a)]).await;
    assert!(whole_on_parts.is_err(), "whole + parts must be refused");

    library::insert_episode_file(&mut connection, &file(series, "b"), &[whole(b)])
        .await
        .unwrap();
    let part_on_whole = library::insert_episode_file(
        &mut connection,
        &file(series, "b1"),
        &[Coverage {
            episode_id: b,
            part: 1,
        }],
    )
    .await;
    assert!(part_on_whole.is_err(), "parts + whole must be refused");
    assert_eq!(file_count(&pool).await, 3);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn nothing_crosses_from_one_series_to_another(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let other = library::insert_series(&mut connection, &new_series("Other"))
        .await
        .unwrap();
    let theirs = episode(&mut connection, other, "Theirs").await;
    let official = ordering(&mut connection, series, "official").await;

    let cross_entry = library::insert_entry(
        &mut connection,
        &NewOrderingEntry {
            ordering_id: official,
            episode_id: theirs,
            part: 0,
            season_number: 1,
            episode_number: 1,
            absolute_number: None,
        },
    )
    .await;
    assert!(
        cross_entry.is_err(),
        "an ordering can't number another series' episode"
    );

    let cross_file =
        library::insert_episode_file(&mut connection, &file(series, "x"), &[whole(theirs)]).await;
    assert!(
        cross_file.is_err(),
        "a file can't hold another series' episode"
    );

    let unknown_ordering = library::insert_entry(
        &mut connection,
        &NewOrderingEntry {
            ordering_id: 999_999,
            episode_id: theirs,
            part: 0,
            season_number: 1,
            episode_number: 1,
            absolute_number: None,
        },
    )
    .await;
    assert!(
        unknown_ordering.is_err(),
        "an unknown ordering is an error, not a no-op"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episodes_with_files_survive_and_series_deletion_cleans_up(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let a = episode(&mut connection, series, "A").await;
    let official = ordering(&mut connection, series, "official").await;
    entry(&mut connection, official, a, 0, (1, 1)).await;
    let file_a = library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(a)])
        .await
        .unwrap();

    // D8/D13: a refresh may never delete an episode that has a file.
    let delete_episode = sqlx::query("DELETE FROM episodes WHERE id = $1")
        .bind(a)
        .execute(&pool)
        .await;
    assert!(
        delete_episode.is_err(),
        "an episode with a file can't be deleted"
    );

    // Deleting the file frees the episode.
    sqlx::query("DELETE FROM episode_files WHERE id = $1")
        .bind(file_a)
        .execute(&pool)
        .await
        .unwrap();
    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    assert_eq!(shown[0].episode_file_id, None);

    // Deleting the series takes everything with it, files included.
    library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(a)])
        .await
        .unwrap();
    sqlx::query("DELETE FROM series WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await
        .unwrap();
    for table in [
        "episodes",
        "orderings",
        "ordering_entries",
        "episode_files",
        "episode_file_coverage",
    ] {
        let left: i64 = sqlx::query_scalar(
            // `table` comes from the fixed list above, never from input.
            sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table}")),
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(left, 0, "{table} should be empty after deleting the series");
    }
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_ordering_source_exists_once_per_series_even_without_a_reference(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Show"))
        .await
        .unwrap();
    let first = ordering(&mut connection, series, "official").await;
    // Migration 4: NULL provider_ref no longer lets a second `official` in.
    let new = NewOrdering {
        provider: OrderingProvider::Tmdb,
        kind: "official".to_owned(),
        provider_ref: None,
        name: "again".to_owned(),
    };
    assert!(
        library::insert_ordering(&mut connection, series, &new)
            .await
            .is_err(),
        "a second ordering of one source is refused"
    );
    // Upsert finds the existing one and renames it.
    assert_eq!(
        library::upsert_ordering(&mut connection, series, &new)
            .await
            .unwrap(),
        first
    );
}

/// Reads take optional filters (`$1 IS NULL OR id = ANY($1)`) that a generic
/// plan can't serve with an index; the server's connections plan each run
/// (D34, `SESSION_SETTINGS`).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn server_connections_plan_every_run(pool: PgPool) {
    use sqlx::ConnectOptions;
    let url = pool.connect_options().to_url_lossy().to_string();
    let options = denkeeper_db::DatabaseOptions {
        url: denkeeper_db::Secret::new(url),
        max_connections: 1,
    };
    let database = denkeeper_db::Database::connect(&options, std::future::pending())
        .await
        .unwrap();
    let mode: String = sqlx::query_scalar("SHOW plan_cache_mode")
        .fetch_one(database.pool())
        .await
        .unwrap();
    assert_eq!(mode, "force_custom_plan", "connections plan every run");
}

/// `history_counts` follows inserts, updates, cascades and truncation
/// (migration 18), so the history total never needs a full count.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_counts_stay_in_step(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let kept = library::insert_series(&mut connection, &new_series("Kept Show"))
        .await
        .unwrap();
    let gone = library::insert_series(&mut connection, &new_series("Gone Show"))
        .await
        .unwrap();
    let kept_episode = episode(&mut connection, kept, "Pilot").await;
    let gone_episode = episode(&mut connection, gone, "Pilot").await;
    sqlx::query(
        "INSERT INTO history (series_id, episode_id, source_title, quality_id, event_type)
         SELECT s, e, 'x', 0, t::history_event_type
         FROM (VALUES ($1, $2), ($3, $4)) AS v(s, e),
              unnest(ARRAY['grabbed', 'grabbed', 'downloadFailed']) t",
    )
    .bind(kept)
    .bind(kept_episode)
    .bind(gone)
    .bind(gone_episode)
    .execute(&mut *connection)
    .await
    .unwrap();

    let counts = |pool: PgPool| async move {
        let kept: Vec<(String, i64)> = sqlx::query_as(
            "SELECT event_type::text, count FROM history_counts ORDER BY event_type::text",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        let actual: Vec<(String, i64)> =
            sqlx::query_as("SELECT event_type::text, count(*) FROM history GROUP BY 1 ORDER BY 1")
                .fetch_all(&pool)
                .await
                .unwrap();
        // Event types with no rows left keep a zero row.
        let kept: Vec<_> = kept.into_iter().filter(|(_, n)| *n > 0).collect();
        assert_eq!(kept, actual, "history_counts matches history");
        kept
    };
    assert_eq!(
        counts(pool.clone()).await,
        [("downloadFailed".to_owned(), 2), ("grabbed".to_owned(), 4)]
    );

    sqlx::query("UPDATE history SET event_type = 'downloadIgnored' WHERE event_type = 'downloadFailed' AND series_id = $1")
        .bind(kept)
        .execute(&pool)
        .await
        .unwrap();
    counts(pool.clone()).await;

    // Deleting a series cascades to its history.
    sqlx::query("DELETE FROM series WHERE id = $1")
        .bind(gone)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        counts(pool.clone()).await,
        [("downloadIgnored".to_owned(), 1), ("grabbed".to_owned(), 2)]
    );

    sqlx::query("TRUNCATE history")
        .execute(&pool)
        .await
        .unwrap();
    assert!(counts(pool).await.is_empty(), "truncate clears the counts");
}

/// Fails unless every episode's derived columns (migration 19) equal what
/// the orderings and coverage say, computed from scratch.
async fn assert_display_in_step(pool: &PgPool, step: &str) {
    let drift: Vec<(i32,)> = sqlx::query_as(
        r"
        SELECT e.id FROM episodes e
        LEFT JOIN LATERAL (
            SELECT oe.season_number, oe.episode_number, oe.absolute_number
            FROM ordering_entries oe JOIN orderings o ON o.id = oe.ordering_id AND o.is_display
            WHERE oe.episode_id = e.id ORDER BY oe.part LIMIT 1
        ) shown ON true
        LEFT JOIN LATERAL (
            SELECT oe.absolute_number FROM ordering_entries oe
            JOIN orderings o ON o.id = oe.ordering_id AND o.kind = 'absolute'
            WHERE oe.episode_id = e.id AND oe.absolute_number IS NOT NULL
            ORDER BY o.id, oe.part LIMIT 1
        ) absolute ON true
        LEFT JOIN LATERAL (
            SELECT c.episode_file_id FROM episode_file_coverage c
            WHERE c.episode_id = e.id ORDER BY c.part LIMIT 1
        ) file ON true
        LEFT JOIN episode_files f ON f.id = file.episode_file_id
        WHERE (e.display_season_number, e.display_episode_number, e.display_absolute_number,
               e.episode_file_id, e.episode_file_quality_id)
              IS DISTINCT FROM (shown.season_number, shown.episode_number,
                                coalesce(absolute.absolute_number, shown.absolute_number),
                                file.episode_file_id, f.quality_id)
        ",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert!(
        drift.is_empty(),
        "after {step}: episodes out of step: {drift:?}"
    );
}

/// The display columns follow entries, display switches, absolute
/// orderings, files and their removal (migration 19's triggers).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn episode_display_columns_stay_in_step(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let first = episode(&mut connection, series, "First").await;
    let second = episode(&mut connection, series, "Second").await;
    let aired = ordering(&mut connection, series, "official").await;
    let dvd = ordering(&mut connection, series, "dvd").await;
    let absolute = ordering(&mut connection, series, "absolute").await;
    library::set_display_ordering(&mut connection, series, aired)
        .await
        .unwrap();
    entry(&mut connection, aired, first, 0, (1, 1)).await;
    // The DVD order splits the second episode in two.
    entry(&mut connection, dvd, first, 0, (1, 2)).await;
    entry(&mut connection, dvd, second, 2, (1, 4)).await;
    entry(&mut connection, dvd, second, 1, (1, 3)).await;
    assert_display_in_step(&pool, "entries").await;

    let numbers = |pool: PgPool| async move {
        sqlx::query_as::<_, (i32, Option<i32>, Option<i32>, Option<i32>)>(
            "SELECT id, display_episode_number, display_absolute_number, episode_file_id
             FROM episodes ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    assert_eq!(
        numbers(pool.clone()).await,
        [(first, Some(1), None, None), (second, None, None, None)]
    );

    library::set_display_ordering(&mut connection, series, dvd)
        .await
        .unwrap();
    assert_display_in_step(&pool, "switching to DVD").await;
    assert_eq!(
        numbers(pool.clone()).await,
        [(first, Some(2), None, None), (second, Some(3), None, None)],
        "the second episode shows its first part's number"
    );

    library::replace_entries(
        &mut connection,
        absolute,
        &[NewOrderingEntry {
            ordering_id: absolute,
            episode_id: second,
            part: 0,
            season_number: 1,
            episode_number: 2,
            absolute_number: Some(7),
        }],
    )
    .await
    .unwrap();
    assert_display_in_step(&pool, "an absolute ordering").await;

    let file_id =
        library::insert_episode_file(&mut connection, &file(series, "a"), &[whole(first)])
            .await
            .unwrap();
    assert_display_in_step(&pool, "a file").await;
    sqlx::query(r#"UPDATE episode_files SET quality = '{"quality": {"id": 9}}' WHERE id = $1"#)
        .bind(file_id)
        .execute(&pool)
        .await
        .unwrap();
    assert_display_in_step(&pool, "a file's quality").await;
    let quality: Option<i32> =
        sqlx::query_scalar("SELECT episode_file_quality_id FROM episodes WHERE id = $1")
            .bind(first)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(quality, Some(9), "the episode follows its file's quality");
    assert_eq!(
        numbers(pool.clone()).await,
        [
            (first, Some(2), None, Some(file_id)),
            (second, Some(3), Some(7), None)
        ]
    );

    library::delete_episode_files(&pool, &[file_id])
        .await
        .unwrap();
    library::replace_entries(&mut connection, dvd, &[])
        .await
        .unwrap();
    assert_display_in_step(&pool, "removing the file and the DVD entries").await;
    assert_eq!(
        numbers(pool.clone()).await,
        [(first, None, None, None), (second, None, Some(7), None)]
    );

    sqlx::query("UPDATE orderings SET kind = 'alternate' WHERE id = $1")
        .bind(absolute)
        .execute(&pool)
        .await
        .unwrap();
    assert_display_in_step(&pool, "an ordering changing kind").await;
}

/// Fails unless `season_statistics` (read from the tables of migration 21)
/// equals the whole aggregate over the episodes, for `today`.
async fn assert_statistics_in_step(pool: &PgPool, today: chrono::NaiveDate, step: &str) {
    type Row = (
        i32,
        i32,
        i64,
        i64,
        i64,
        i64,
        i64,
        Option<chrono::NaiveDate>,
        Option<chrono::NaiveDate>,
        Option<chrono::NaiveDate>,
        Vec<String>,
    );
    let expected: Vec<Row> = sqlx::query_as(
        r"
        WITH shown AS (
            SELECT e.series_id, e.monitored, e.air_date, e.display_season_number AS season_number,
                   f.id AS file_id, f.size, f.release_group,
                   row_number() OVER (PARTITION BY e.series_id, e.display_season_number, f.id) = 1
                       AS first_of_file
            FROM episodes e LEFT JOIN episode_files f ON f.id = e.episode_file_id
            WHERE e.display_season_number IS NOT NULL
        )
        SELECT series_id, season_number, count(*),
               count(*) FILTER (WHERE (monitored AND air_date <= $1) OR file_id IS NOT NULL),
               count(*) FILTER (WHERE file_id IS NOT NULL),
               count(*) FILTER (WHERE monitored),
               coalesce(sum(size) FILTER (WHERE file_id IS NOT NULL AND first_of_file), 0)::int8,
               min(air_date) FILTER (WHERE monitored AND air_date >= $1),
               max(air_date) FILTER (WHERE monitored AND air_date < $1),
               max(air_date),
               coalesce(array_agg(DISTINCT release_group ORDER BY release_group)
                        FILTER (WHERE release_group IS NOT NULL), '{}')
        FROM shown GROUP BY series_id, season_number ORDER BY series_id, season_number
        ",
    )
    .bind(today)
    .fetch_all(pool)
    .await
    .unwrap();
    let actual: Vec<Row> = library::season_statistics(pool, None, today)
        .await
        .unwrap()
        .into_iter()
        .map(|s| {
            (
                s.series_id,
                s.season_number,
                s.total_episode_count,
                s.episode_count,
                s.episode_file_count,
                s.monitored_episode_count,
                s.size_on_disk,
                s.next_airing,
                s.previous_airing,
                s.last_aired,
                s.release_groups,
            )
        })
        .collect();
    assert_eq!(actual, expected, "after {step}, today {today}");
}

/// The statistics tables follow episodes, files, monitoring and display
/// switches, and the date-dependent figures follow `today`.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn library_statistics_stay_in_step(pool: PgPool) {
    use chrono::NaiveDate;
    let date = |day: u32| NaiveDate::from_ymd_opt(2026, 3, day).unwrap();
    let todays = [date(1), date(10), date(12), date(20), date(31)];
    let check = |pool: PgPool, step: &'static str| async move {
        for today in todays {
            assert_statistics_in_step(&pool, today, step).await;
        }
    };

    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let mut episodes = Vec::new();
    for day in [5, 10, 12, 15, 25] {
        let new = NewEpisode {
            title: Some(format!("Day {day}")),
            air_date: Some(date(day)),
            ..NewEpisode::default()
        };
        episodes.push(
            library::insert_episode(&mut connection, series, &new)
                .await
                .unwrap(),
        );
    }
    let undated = episode(&mut connection, series, "Undated").await;
    let aired = ordering(&mut connection, series, "official").await;
    let dvd = ordering(&mut connection, series, "dvd").await;
    library::set_display_ordering(&mut connection, series, aired)
        .await
        .unwrap();
    for (index, id) in episodes.iter().enumerate() {
        let index = i32::try_from(index).unwrap();
        entry(
            &mut connection,
            aired,
            *id,
            0,
            (1 + index / 3, 1 + index % 3),
        )
        .await;
        entry(&mut connection, dvd, *id, 0, (1, 1 + index)).await;
    }
    entry(&mut connection, aired, undated, 0, (0, 1)).await;
    check(pool.clone(), "entries").await;

    // One file holding two episodes, and one holding a single one.
    let mut two = file(series, "two");
    two.release_group = Some("GRP".to_owned());
    let two = library::insert_episode_file(
        &mut connection,
        &two,
        &[whole(episodes[0]), whole(episodes[1])],
    )
    .await
    .unwrap();
    let mut one = file(series, "one");
    one.size = 5_000;
    library::insert_episode_file(&mut connection, &one, &[whole(episodes[3])])
        .await
        .unwrap();
    check(pool.clone(), "files").await;

    library::set_episodes_monitored(&pool, &[episodes[2], episodes[4]], false)
        .await
        .unwrap();
    check(pool.clone(), "unmonitoring").await;

    sqlx::query("UPDATE episode_files SET release_group = 'OTHER', size = 7 WHERE id = $1")
        .bind(two)
        .execute(&pool)
        .await
        .unwrap();
    check(pool.clone(), "a file's group and size").await;

    library::set_display_ordering(&mut connection, series, dvd)
        .await
        .unwrap();
    check(pool.clone(), "switching to DVD").await;

    library::delete_episode_files(&pool, &[two]).await.unwrap();
    library::delete_episodes_without_files(&mut connection, &[episodes[4]])
        .await
        .unwrap();
    check(pool.clone(), "removing a file and an episode").await;

    let kinds: Vec<(i32, Vec<i32>, i32)> = sqlx::query_as(
        "SELECT ordering_id, season_numbers, episode_count FROM ordering_statistics ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        kinds,
        [(aired, vec![0, 1, 2], 5), (dvd, vec![1], 4)],
        "orderings keep their seasons and episode counts"
    );

    sqlx::query("DELETE FROM series WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM season_statistics) + (SELECT count(*) FROM ordering_statistics)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "a deleted series leaves no statistics");
}

/// Everything the history readers return, for a matrix of filters, pages
/// and directions.
async fn history_snapshot(
    pool: &PgPool,
    series: i32,
    episode: i32,
) -> Vec<(String, Vec<denkeeper_db::history::HistoryEntry>, i64)> {
    use denkeeper_db::history::{self, HistoryEventType, HistoryFilter};
    let filters = [
        ("all", HistoryFilter::default()),
        (
            "grabs",
            HistoryFilter {
                event_types: vec![HistoryEventType::Grabbed],
                ..HistoryFilter::default()
            },
        ),
        (
            "series",
            HistoryFilter {
                series_ids: vec![series],
                ..HistoryFilter::default()
            },
        ),
        (
            "episode",
            HistoryFilter {
                episode_id: Some(episode),
                ..HistoryFilter::default()
            },
        ),
        (
            "download",
            HistoryFilter {
                download_id: Some("D3".to_owned()),
                ..HistoryFilter::default()
            },
        ),
    ];
    let mut snapshot = Vec::new();
    for (name, filter) in &filters {
        let total = history::history_count(pool, filter).await.unwrap();
        for oldest_first in [false, true] {
            for (limit, offset) in [(4, 0), (4, 4), (4, 8), (3, 10), (50, 0), (5, 40)] {
                let page = history::history(pool, filter, oldest_first, limit, offset)
                    .await
                    .unwrap();
                snapshot.push((
                    format!("{name} {oldest_first} {limit} {offset}"),
                    page,
                    total,
                ));
            }
        }
    }
    snapshot
}

/// Archiving (migration 24) changes where history lives, not what any
/// reader returns; grabs of tracked downloads stay; deleting an episode
/// deletes its archived events and the totals follow.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn archived_history_reads_as_before(pool: PgPool) {
    use denkeeper_db::history;
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let other = library::insert_series(&mut connection, &new_series("Other Show"))
        .await
        .unwrap();
    let first = episode(&mut connection, series, "First").await;
    let second = episode(&mut connection, series, "Second").await;
    let elsewhere = episode(&mut connection, other, "Elsewhere").await;
    // 30 events about two weeks apart, over 2025 to 2027, so the archive
    // spans two years.
    sqlx::query(
        r#"
        INSERT INTO history (series_id, episode_id, source_title, quality_id, revision_version,
                             revision_is_repack, date, event_type, download_id, languages, data)
        SELECT CASE WHEN n % 3 = 2 THEN $3 ELSE $1 END,
               CASE WHEN n % 3 = 2 THEN $4 WHEN n % 2 = 0 THEN $2 ELSE $5 END,
               'Release ' || n, (n % 5)::int2, (1 + n % 2)::int2, n % 4 = 0,
               timestamptz '2027-01-20 12:00:00+00' - n * interval '15 days 3 hours',
               (ARRAY['grabbed', 'downloadFolderImported', 'downloadFailed'])[1 + n % 3]
                   ::history_event_type,
               'D' || (n % 7), '[{"id": 1, "name": "English"}]', jsonb_build_object('n', n)
        FROM generate_series(0, 29) n
        "#,
    )
    .bind(series)
    .bind(first)
    .bind(other)
    .bind(elsewhere)
    .bind(second)
    .execute(&pool)
    .await
    .unwrap();
    // D3's download is still in the client: its grabs stay in history.
    sqlx::query(
        "INSERT INTO download_clients (name, implementation, config_contract, protocol, library)
         VALUES ('Transmission', 'Transmission', 'TransmissionSettings', 'torrent', 'series')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                                        output_path, total_size, remaining_size, client_status,
                                        state)
         SELECT id, 'D3', 'torrent', 'D3', '/downloads/D3', 1, 0, 'completed', 'imported'
         FROM download_clients",
    )
    .execute(&pool)
    .await
    .unwrap();

    let before = history_snapshot(&pool, series, first).await;
    let latest_before = history::latest_events(&pool, series).await.unwrap();
    let since = "2026-06-01T00:00:00Z".parse().unwrap();
    let since_before = history::history_since(&pool, since, None).await.unwrap();
    let oldest: i32 = sqlx::query_scalar("SELECT id FROM history ORDER BY date LIMIT 1")
        .fetch_one(&pool)
        .await
        .unwrap();
    let oldest_before = history::history_entry(&pool, oldest).await.unwrap();

    // Twice, so a chunk also takes rows added to it later.
    let cutoff = |days: i64| {
        "2027-01-20T12:00:00Z"
            .parse::<chrono::DateTime<chrono::Utc>>()
            .unwrap()
            - chrono::Duration::days(days)
    };
    let first_move = history::archive_history(&pool, cutoff(120)).await.unwrap();
    let second_move = history::archive_history(&pool, cutoff(40)).await.unwrap();
    assert!(
        first_move > 0 && second_move > 0,
        "both moves archive something"
    );
    let kept_grabs: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history WHERE download_id = 'D3' AND event_type = 'grabbed'
           AND date < $1",
    )
    .bind(cutoff(40))
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(
        kept_grabs > 0,
        "grabs of a tracked download stay in history"
    );

    let after = history_snapshot(&pool, series, first).await;
    for ((name, page_before, total_before), (_, page_after, total_after)) in
        before.iter().zip(&after)
    {
        assert_eq!(page_after, page_before, "page {name}");
        assert_eq!(total_after, total_before, "total {name}");
    }
    assert_eq!(
        history::latest_events(&pool, series).await.unwrap(),
        latest_before
    );
    assert_eq!(
        history::history_since(&pool, since, None).await.unwrap(),
        since_before
    );
    assert_eq!(
        history::history_entry(&pool, oldest).await.unwrap(),
        oldest_before
    );
    assert!(
        oldest_before.is_some(),
        "the oldest entry existed before archiving, so the comparison means something"
    );

    // Deleting an episode takes its archived events too.
    library::delete_episodes_without_files(&mut connection, &[first])
        .await
        .unwrap();
    let left: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history_archive a,
                LATERAL history_archive_entries(a.series_id, a.rows) r
         WHERE r.episode_id = $1",
    )
    .bind(first)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(left, 0, "no archived events of a deleted episode");
    let (counted, actual): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT sum(count) FROM history_counts)::int8,
                (SELECT count(*) FROM history) + (SELECT coalesce(sum(row_count), 0) FROM history_archive)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counted, actual, "totals follow the deletion");

    // Deleting the series empties its archive.
    sqlx::query("DELETE FROM series WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await
        .unwrap();
    let (counted, actual): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT sum(count) FROM history_counts)::int8,
                (SELECT count(*) FROM history) + (SELECT coalesce(sum(row_count), 0) FROM history_archive)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(counted, actual, "totals follow a series delete");
}

/// An episode deleted while an archive move into the same chunk is
/// uncommitted waits for it, and then takes only its own rows out of the
/// chunk: the moved rows stay (migration 136). Before, the delete stored
/// the chunk it had read before the move, and the moved rows were lost.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_deleted_during_an_archive_move_keeps_the_moved_rows(pool: PgPool) {
    use std::time::Duration;
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let gone = episode(&mut connection, series, "Gone").await;
    let kept = episode(&mut connection, series, "Kept").await;
    // 3 rows of `gone` and 2 of `kept` in February 2025, 4 more of `kept`
    // in August: all in the series' 2025 chunk.
    sqlx::query(
        r#"
        INSERT INTO history (series_id, episode_id, source_title, quality_id, date, event_type)
        SELECT $1, CASE WHEN n < 3 THEN $2 ELSE $3 END, 'Release ' || n, 1,
               CASE WHEN n < 5 THEN timestamptz '2025-02-01 12:00:00+00'
                    ELSE timestamptz '2025-08-01 12:00:00+00' END + n * interval '1 day',
               'downloadFolderImported'::history_event_type
        FROM generate_series(0, 8) n
        "#,
    )
    .bind(series)
    .bind(gone)
    .bind(kept)
    .execute(&pool)
    .await
    .unwrap();
    let cutoff = |date: &str| date.parse::<chrono::DateTime<chrono::Utc>>().unwrap();
    let first_move: i64 = sqlx::query_scalar("SELECT history_archive_move($1)")
        .bind(cutoff("2025-05-01T00:00:00Z"))
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(first_move, 5, "the February rows are archived first");

    // The move of August's rows, left uncommitted.
    let mut mover = pool.begin().await.unwrap();
    let second_move: i64 = sqlx::query_scalar("SELECT history_archive_move($1)")
        .bind(cutoff("2025-12-01T00:00:00Z"))
        .fetch_one(&mut *mover)
        .await
        .unwrap();
    assert_eq!(second_move, 4, "the August rows move into the same chunk");

    let mut deleter = pool.acquire().await.unwrap();
    let deleter_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *deleter)
        .await
        .unwrap();
    let deletion =
        tokio::spawn(
            async move { library::delete_episodes_without_files(&mut deleter, &[gone]).await },
        );
    let waiting = async {
        loop {
            let wait: Option<String> =
                sqlx::query_scalar("SELECT wait_event_type FROM pg_stat_activity WHERE pid = $1")
                    .bind(deleter_pid)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            if wait.as_deref() == Some("Lock") {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), waiting)
        .await
        .expect("the delete waits for the uncommitted move");
    mover.commit().await.unwrap();
    let deleted = tokio::time::timeout(Duration::from_secs(10), deletion)
        .await
        .expect("the delete finishes once the move commits")
        .unwrap()
        .unwrap();
    assert_eq!(deleted, vec![gone], "the episode is deleted");

    let (recent, archived, counted): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM history),
                (SELECT coalesce(sum(row_count), 0) FROM history_archive)::int8,
                (SELECT coalesce(sum(count), 0) FROM history_counts)::int8",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(
        (recent, archived),
        (0, 6),
        "every row of `kept` is archived, none of `gone`'s"
    );
    assert_eq!(counted, 6, "the totals count the archived rows");
    let unpacked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM history_archive a,
                LATERAL history_archive_entries(a.series_id, a.rows) r
         WHERE r.episode_id = $1",
    )
    .bind(kept)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(unpacked, 6, "the packed rows are `kept`'s six");
}

/// The archive move keeps an open grab, one no later outcome of its
/// download follows, so a poll after its client's deletion still rebuilds
/// it (migration 137, D205); a closed one goes with its outcome. A tracked
/// download's outcomes stay with its grabs, and go with them once it is
/// untracked.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_archive_move_keeps_open_grabs(pool: PgPool) {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Kim Possible"))
        .await
        .unwrap();
    let pilot = episode(&mut connection, series, "Pilot").await;
    sqlx::query(
        r#"
        INSERT INTO history (series_id, episode_id, source_title, quality_id, date, event_type,
                             download_id)
        VALUES ($1, $2, 'Open', 1, '2025-02-01 12:00:00+00', 'grabbed', 'open'),
               ($1, $2, 'Done', 1, '2025-02-01 12:00:00+00', 'grabbed', 'done'),
               ($1, $2, 'Done', 1, '2025-02-02 12:00:00+00', 'downloadFolderImported', 'done'),
               ($1, $2, 'Again', 1, '2025-02-01 12:00:00+00', 'grabbed', 'again'),
               ($1, $2, 'Again', 1, '2025-02-02 12:00:00+00', 'downloadFailed', 'again'),
               ($1, $2, 'Again', 1, '2025-02-03 12:00:00+00', 'grabbed', 'again'),
               ($1, $2, 'None', 1, '2025-02-01 12:00:00+00', 'grabbed', NULL),
               ($1, $2, 'None', 1, '2025-02-02 12:00:00+00', 'downloadFolderImported', NULL),
               ($1, $2, 'Tracked', 1, '2025-02-01 12:00:00+00', 'grabbed', 'tracked'),
               ($1, $2, 'Tracked', 1, '2025-02-02 12:00:00+00', 'downloadFolderImported',
                'tracked')
        "#,
    )
    .bind(series)
    .bind(pilot)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO download_clients (name, implementation, config_contract, protocol, library)
         VALUES ('Transmission', 'Transmission', 'TransmissionSettings', 'torrent', 'series')",
    )
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                                        output_path, total_size, remaining_size, client_status,
                                        state)
         SELECT id, 'tracked', 'torrent', 'Tracked', '/downloads/tracked', 1, 0, 'completed',
                'imported'
         FROM download_clients",
    )
    .execute(&pool)
    .await
    .unwrap();
    let cutoff = "2025-06-01T00:00:00Z"
        .parse::<chrono::DateTime<chrono::Utc>>()
        .unwrap();
    let recent = |pool: PgPool| async move {
        sqlx::query_as::<_, (Option<String>, String)>(
            "SELECT download_id, event_type::text FROM history ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let archived = |pool: PgPool| async move {
        sqlx::query_as::<_, (Option<String>, String)>(
            "SELECT r.download_id, r.event_type::text FROM history_archive a,
                    LATERAL history_archive_entries(a.series_id, a.rows) r
             ORDER BY r.id",
        )
        .fetch_all(&pool)
        .await
        .unwrap()
    };
    let row = |download: Option<&str>, event: &str| (download.map(str::to_owned), event.to_owned());

    let moved: i64 = sqlx::query_scalar("SELECT history_archive_move($1)")
        .bind(cutoff)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        moved, 6,
        "the closed grabs, their outcomes and the rows without an id move"
    );
    assert_eq!(
        recent(pool.clone()).await,
        [
            row(Some("open"), "grabbed"),
            row(Some("again"), "grabbed"),
            row(Some("tracked"), "grabbed"),
            row(Some("tracked"), "downloadFolderImported"),
        ],
        "the open grabs and the tracked download's rows stay"
    );
    assert_eq!(
        archived(pool.clone()).await,
        [
            row(Some("done"), "grabbed"),
            row(Some("done"), "downloadFolderImported"),
            row(Some("again"), "grabbed"),
            row(Some("again"), "downloadFailed"),
            row(None, "grabbed"),
            row(None, "downloadFolderImported"),
        ],
        "a closed grab is archived with its outcome, rows without an id as before"
    );

    // The client deleted, its download's grab is closed by its import and
    // both go; the open grabs still stay.
    sqlx::query("DELETE FROM download_clients")
        .execute(&pool)
        .await
        .unwrap();
    let moved: i64 = sqlx::query_scalar("SELECT history_archive_move($1)")
        .bind(cutoff)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(moved, 2, "the untracked download's grab and import move");
    assert_eq!(
        recent(pool.clone()).await,
        [row(Some("open"), "grabbed"), row(Some("again"), "grabbed")],
        "only the open grabs stay"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_deleted_versions_history_goes_with_it_archived_too(pool: PgPool) {
    use denkeeper_db::history;
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(&mut connection, &new_series("Possible Agents"))
        .await
        .unwrap();
    let pilot = episode(&mut connection, series, "Pilot").await;
    let version = library::add_series_version(&pool, series, "2160p", 1, true)
        .await
        .unwrap();
    // Old events of both versions, the version's the latest, and a recent
    // one of the version's.
    let old: Vec<i32> = sqlx::query_scalar(
        "INSERT INTO history (series_id, episode_id, source_title, quality_id, date, event_type)
         SELECT $1, $2, t, 0, timestamptz '2025-03-01 12:00:00+00' + n * interval '1 day',
                'grabbed'
         FROM unnest(ARRAY['Main.1', 'Version.1', 'Main.2', 'Version.2'])
              WITH ORDINALITY AS r(t, n)
         ORDER BY n
         RETURNING id",
    )
    .bind(series)
    .bind(pilot)
    .fetch_all(&pool)
    .await
    .unwrap();
    let recent: i32 = sqlx::query_scalar(
        "INSERT INTO history (series_id, episode_id, source_title, quality_id, event_type)
         VALUES ($1, $2, 'Version.recent', 0, 'grabbed') RETURNING id",
    )
    .bind(series)
    .bind(pilot)
    .fetch_one(&pool)
    .await
    .unwrap();
    library::link_series_history_version(&pool, &[old[1], old[3], recent], version)
        .await
        .unwrap();
    let moved = history::archive_history(&pool, "2026-01-01T00:00:00Z".parse().unwrap())
        .await
        .unwrap();
    assert_eq!(moved, 4, "the old events are archived");
    let latest_titles = |pool: PgPool, version: Option<i32>| async move {
        history::latest_events_for(&pool, series, version)
            .await
            .unwrap()
            .into_iter()
            .map(|event| event.source_title)
            .collect::<Vec<_>>()
    };
    assert_eq!(latest_titles(pool.clone(), None).await, ["Main.2"]);
    assert_eq!(
        latest_titles(pool.clone(), Some(version)).await,
        ["Version.recent"]
    );

    // A download of the version in the queue refuses the delete, counted
    // under the delete's lock (D192).
    sqlx::query(
        "INSERT INTO download_clients (name, implementation, config_contract, protocol, library)
         VALUES ('Transmission', 'Transmission', 'TransmissionSettings', 'torrent', 'series')",
    )
    .execute(&pool)
    .await
    .unwrap();
    let (client, tracked): (i32, i32) = sqlx::query_as(
        "INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title,
                                        output_path, total_size, remaining_size, client_status,
                                        state, series_id)
         SELECT id, 'abc', 'torrent', 'Possible.Agents.S01E01', '/downloads/x', 1, 1,
                'downloading', 'downloading', $1
         FROM download_clients
         RETURNING download_client_id, id",
    )
    .bind(series)
    .fetch_one(&pool)
    .await
    .unwrap();
    library::link_series_download_version(&mut connection, tracked, Some(version))
        .await
        .unwrap();
    assert_eq!(
        library::recorded_series_download(&mut connection, client, "abc")
            .await
            .unwrap(),
        Some(library::RecordedSeriesDownload {
            tracked_download_id: tracked,
            present: true,
            version_id: Some(version),
        }),
        "a grab of the same release finds it the version's"
    );
    assert_eq!(
        library::delete_series_version(&pool, series, version)
            .await
            .unwrap(),
        library::SeriesVersionDeletion::DownloadsInQueue
    );
    sqlx::query("UPDATE tracked_downloads SET gone_at = now() WHERE id = $1")
        .bind(tracked)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        library::recorded_series_download(&mut connection, client, "abc")
            .await
            .unwrap()
            .map(|recorded| recorded.present),
        Some(false)
    );
    assert_eq!(
        library::delete_series_version(&pool, series, version)
            .await
            .unwrap(),
        library::SeriesVersionDeletion::Deleted
    );
    assert_eq!(
        library::delete_series_version(&pool, series, version)
            .await
            .unwrap(),
        library::SeriesVersionDeletion::NotFound
    );

    // Its archived events went too: none reads as the main version's.
    assert_eq!(latest_titles(pool.clone(), None).await, ["Main.2"]);
    let archived: Vec<String> = sqlx::query_scalar(
        "SELECT r.source_title FROM history_archive a,
                LATERAL history_archive_entries(a.series_id, a.rows) r
         ORDER BY r.id",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(archived, ["Main.1", "Main.2"]);
    let (counted, actual): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT sum(count) FROM history_counts)::int8,
                (SELECT count(*) FROM history) + (SELECT coalesce(sum(row_count), 0) FROM history_archive)",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!((counted, actual), (2, 2), "totals follow the deletion");
}

/// Every name `denkeeper_db::constraint` tells violations apart by is one
/// the migrations create, as a constraint or a unique index: a renamed
/// one would turn its answer ("name taken", "already added") into a
/// plain database error.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_constraints_told_apart_by_name_exist(pool: PgPool) {
    use denkeeper_db::constraint;
    for name in [
        constraint::SERIES_VERSION_NAME,
        constraint::MOVIE_VERSION_NAME,
        constraint::AUTO_TAG_NAME,
        constraint::AUTO_TAG_TAG,
        constraint::CUSTOM_FORMAT_NAME,
        constraint::REMOTE_PATH_MAPPING,
        constraint::ROOT_FOLDER_PATH,
        constraint::TAG_LABEL,
        constraint::SERIES_EXTERNAL_ID_TAKEN,
        constraint::MUSIC_METADATA_PROFILE_NAME,
        constraint::SERIES_EXCLUSION_TVDB,
        constraint::SERIES_EXCLUSION_TMDB,
        constraint::MOVIE_EXCLUSION_TMDB,
        constraint::MUSIC_EXCLUSION_FOREIGN_ID,
        constraint::CONNECTION_NAME,
        constraint::DOWNLOAD_CLIENT_NAME,
        constraint::IMPORT_LIST_NAME,
        constraint::INDEXER_NAME,
        constraint::METADATA_CONSUMER_NAME,
        constraint::MOVIE_IMPORT_LIST_NAME,
        constraint::MUSIC_IMPORT_LIST_NAME,
    ] {
        let exists: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname = $1)
                 OR EXISTS (SELECT 1 FROM pg_class WHERE relname = $1 AND relkind = 'i')",
        )
        .bind(name)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(exists, "no constraint or unique index is named {name}");
    }
}

/// The history event type enums read and bind as the database's enums
/// (migrations 23, 62 and 84): every label, in the database's order, and
/// `as_str` is the stored label.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn history_event_types_are_the_database_enums(pool: PgPool) {
    use denkeeper_db::history::HistoryEventType;
    use denkeeper_db::movies::MovieHistoryEvent;
    use denkeeper_db::music::MusicHistoryEvent;

    let read: Vec<HistoryEventType> =
        sqlx::query_scalar("SELECT unnest(enum_range(NULL::history_event_type))")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(read, HistoryEventType::ALL, "the episode history's labels");
    let all = HistoryEventType::ALL;
    let bound: Vec<String> = sqlx::query_scalar("SELECT $1::history_event_type[]::text[]")
        .bind(&all[..])
        .fetch_one(&pool)
        .await
        .unwrap();
    let names: Vec<&str> = all.iter().map(|event| event.as_str()).collect();
    assert_eq!(bound, names, "the episode history's names");

    let read: Vec<MovieHistoryEvent> =
        sqlx::query_scalar("SELECT unnest(enum_range(NULL::movie_history_event))")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(read, MovieHistoryEvent::ALL, "the movie history's labels");
    let all = MovieHistoryEvent::ALL;
    let bound: Vec<String> = sqlx::query_scalar("SELECT $1::movie_history_event[]::text[]")
        .bind(&all[..])
        .fetch_one(&pool)
        .await
        .unwrap();
    let names: Vec<&str> = all.iter().map(|event| event.as_str()).collect();
    assert_eq!(bound, names, "the movie history's names");

    let read: Vec<MusicHistoryEvent> =
        sqlx::query_scalar("SELECT unnest(enum_range(NULL::music_history_event))")
            .fetch_all(&pool)
            .await
            .unwrap();
    assert_eq!(read, MusicHistoryEvent::ALL, "the music history's labels");
    let all = MusicHistoryEvent::ALL;
    let bound: Vec<String> = sqlx::query_scalar("SELECT $1::music_history_event[]::text[]")
        .bind(&all[..])
        .fetch_one(&pool)
        .await
        .unwrap();
    let names: Vec<&str> = all.iter().map(|event| event.as_str()).collect();
    assert_eq!(bound, names, "the music history's names");
}

/// An artist's move repaths its own track files only: not a file of an
/// artist whose folder sits inside its own, nor one in a folder whose
/// name merely starts with its folder's.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_artist_move_leaves_a_nested_artists_files(pool: PgPool) {
    let mut artist_ids = Vec::new();
    for (foreign, name, path) in [
        ("move-outer", "Outer", "/music/A"),
        ("move-inner", "Inner", "/music/A/B"),
    ] {
        let id: i32 = sqlx::query_scalar(
            "WITH m AS (INSERT INTO artist_metadata (foreign_artist_id, name, sort_name)
                        VALUES ($1, $2, $2) RETURNING id)
             INSERT INTO artists (artist_metadata_id, clean_name, sort_name, path,
                                  quality_profile_id, metadata_profile_id)
             SELECT m.id, lower($2), $2, $3,
                    (SELECT min(id) FROM music_quality_profiles),
                    (SELECT min(id) FROM music_metadata_profiles)
             FROM m
             RETURNING id",
        )
        .bind(foreign)
        .bind(name)
        .bind(path)
        .fetch_one(&pool)
        .await
        .unwrap();
        artist_ids.push(id);
    }
    for path in [
        "/music/A/First/01.flac",
        "/music/A/B/Second/01.flac",
        "/music/AB/Third/01.flac",
    ] {
        sqlx::query(
            "INSERT INTO track_files (path, size, modified, quality_id)
             SELECT $1, 4, now(), min(quality) FROM music_quality_definitions",
        )
        .bind(path)
        .execute(&pool)
        .await
        .unwrap();
    }
    let moved = denkeeper_db::music::finish_artist_move(
        &pool,
        artist_ids[0],
        "/music/Moved",
        Some("/music/A"),
    )
    .await
    .unwrap();
    assert!(moved, "the artist is there");
    let paths: Vec<String> = sqlx::query_scalar("SELECT path FROM track_files ORDER BY path")
        .fetch_all(&pool)
        .await
        .unwrap();
    assert_eq!(
        paths,
        [
            "/music/A/B/Second/01.flac",
            "/music/AB/Third/01.flac",
            "/music/Moved/First/01.flac",
        ],
        "only the moved artist's own file follows it"
    );
}
