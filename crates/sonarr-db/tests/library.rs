//! Library schema against a real PostgreSQL 19 (one fresh database per test).
//! Run: DATABASE_URL=postgres://... cargo test -p sonarr-db --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use serde_json::json;
use sonarr_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, NewEpisode, NewEpisodeFile, NewOrdering,
    NewOrderingEntry, NewSeries, OrderingProvider, SeriesType,
};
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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
            .unwrap()
    );
    assert!(
        library::set_display_ordering(&mut connection, series, dvd)
            .await
            .unwrap()
    );
    // Another series' ordering is refused and the current one stays.
    assert!(
        !library::set_display_ordering(&mut connection, series, foreign)
            .await
            .unwrap()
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
#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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
            .is_err()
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
#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn server_connections_plan_every_run(pool: PgPool) {
    use sqlx::ConnectOptions;
    let url = pool.connect_options().to_url_lossy().to_string();
    let options = sonarr_db::DatabaseOptions {
        url: sonarr_db::Secret::new(url),
        max_connections: 1,
    };
    let database = sonarr_db::Database::connect(&options, std::future::pending())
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
#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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
        "INSERT INTO history (series_id, episode_id, source_title, quality, event_type)
         SELECT s, e, 'x', '{}', t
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
        let kept: Vec<(String, i64)> =
            sqlx::query_as("SELECT event_type, count FROM history_counts ORDER BY event_type")
                .fetch_all(&pool)
                .await
                .unwrap();
        let actual: Vec<(String, i64)> = sqlx::query_as(
            "SELECT event_type, count(*) FROM history GROUP BY event_type ORDER BY event_type",
        )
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
        WHERE (e.display_season_number, e.display_episode_number, e.display_absolute_number,
               e.episode_file_id)
              IS DISTINCT FROM (shown.season_number, shown.episode_number,
                                coalesce(absolute.absolute_number, shown.absolute_number),
                                file.episode_file_id)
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
#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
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
