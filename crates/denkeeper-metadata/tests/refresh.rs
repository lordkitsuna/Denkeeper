//! Series refresh end to end: a fake TMDB serving a fictional show, written into
//! a real PostgreSQL 19. Run: DATABASE_URL=postgres://... cargo test -p denkeeper-metadata --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use denkeeper_db::Secret;
use denkeeper_db::library::{
    self, Coverage, ExternalProvider, MetadataProvider, MonitorType, NewEpisodeFile, NewSeries,
    OrderingProvider, PendingAdd, SeriesStatus, SeriesType,
};
use denkeeper_fakes::tmdb::FakeTmdb;
use denkeeper_metadata::tmdb::TmdbClient;
use denkeeper_metadata::{RefreshError, refresh_series};
use serde_json::{Value, json};
use sqlx::PgPool;

/// A fictional show; nothing here is real TMDB data.
const SHOW: i64 = 900_001;

fn episode(id: i64, season: i32, number: i32, name: &str) -> Value {
    json!({"id": id, "season_number": season, "episode_number": number, "name": name,
           "air_date": format!("2003-0{season}-1{number}"), "runtime": 22, "episode_type": "standard"})
}

/// An episode with a still and a rating.
fn still(mut episode: Value) -> Value {
    episode["still_path"] = json!("/still.jpg");
    episode["vote_average"] = json!(8.1);
    episode["vote_count"] = json!(12);
    episode
}

fn details(groups: &[(&str, &str, i32)]) -> Value {
    let mut results = Vec::new();
    for (id, name, kind) in groups {
        results.push(
            json!({"id": id, "name": name, "type": kind, "episode_count": 6, "group_count": 2}),
        );
    }
    json!({
        "id": SHOW, "name": "Possible Agents", "original_name": "Possible Agents",
        "status": "Ended", "first_air_date": "2002-06-07", "last_air_date": "2007-09-07",
        "episode_run_time": [22], "genres": [{"id": 16, "name": "Animation"}],
        "networks": [{"id": 1, "name": "Imaginary Channel"}], "origin_country": ["US"],
        "original_language": "en", "poster_path": "/poster.jpg", "vote_average": 7.5, "vote_count": 100,
        "seasons": [{"season_number": 0, "name": "Specials"},
                    {"season_number": 1, "name": "Season 1", "poster_path": "/s1.jpg"},
                    {"season_number": 2, "name": "Season 2"}],
        "aggregate_credits": {"cast": [
            {"name": "Second Billed", "order": 1, "roles": [{"character": "Sidekick", "episode_count": 6}]},
            {"name": "Lead Actor", "order": 0, "profile_path": "/lead.jpg", "roles": [
                {"character": "Cameo", "episode_count": 1}, {"character": "Hero", "episode_count": 6}]},
            {"name": "", "order": 2, "roles": []}]},
        "external_ids": {"tvdb_id": 70001, "imdb_id": "tt0000001", "tvrage_id": null},
        "episode_groups": {"results": results}
    })
}

/// Serves the first version of the show: 1 special, 4 + 2 episodes, a DVD
/// order that reshuffles season 1, and an absolute order.
fn serve_first_version(fake: &FakeTmdb) {
    fake.serve(
        &format!("/tv/{SHOW}"),
        details(&[("grp-dvd", "DVD Order", 3), ("grp-abs", "Absolute", 2)]),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/0"),
        json!({"season_number": 0, "episodes": [episode(1000, 0, 1, "Special")]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [still(episode(1101, 1, 1, "One")), episode(1102, 1, 2, "Two"),
                                                 episode(1103, 1, 3, "Three"), episode(1104, 1, 4, "Four")]}),
    );
    let mut finale = episode(1202, 2, 2, "Last");
    finale["episode_type"] = json!("finale");
    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": [episode(1201, 2, 1, "Five"), finale]}),
    );
    fake.serve(
        "/tv/episode_group/grp-dvd",
        json!({"id": "grp-dvd", "name": "DVD Order", "type": 3, "groups": [
            {"id": "v1", "name": "Volume 1", "order": 1, "episodes": [
                {"id": 1102, "order": 0}, {"id": 1101, "order": 1}, {"id": 1103, "order": 2}]},
            {"id": "v2", "name": "Volume 2", "order": 2, "episodes": [
                {"id": 1104, "order": 0}, {"id": 1201, "order": 1}, {"id": 1202, "order": 2}]}]}),
    );
    fake.serve(
        "/tv/episode_group/grp-abs",
        json!({"id": "grp-abs", "name": "Absolute", "type": 2, "groups": [
            {"id": "a1", "name": "Episodes", "order": 1, "episodes": [
                {"id": 1101, "order": 0}, {"id": 1102, "order": 1}, {"id": 1103, "order": 2},
                {"id": 1104, "order": 3}, {"id": 1201, "order": 4}, {"id": 1202, "order": 5}]}]}),
    );
}

async fn add_series(pool: &PgPool, title: &str, tmdb_id: &str) -> i32 {
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(
        &mut connection,
        &NewSeries {
            title: title.to_owned(),
            sort_title: title.to_lowercase(),
            clean_title: title.to_lowercase(),
            title_slug: title.to_lowercase().replace(' ', "-"),
            path: format!("/tv/{title}"),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    library::set_series_external_id(&mut connection, series, ExternalProvider::Tmdb, tmdb_id)
        .await
        .unwrap();
    series
}

fn client(fake: &FakeTmdb) -> TmdbClient {
    TmdbClient::with_base_url(
        Secret::new("test-key".to_owned()),
        fake.base_url.clone(),
        Duration::ZERO,
    )
    .unwrap()
}

async fn ordering_id(pool: &PgPool, series: i32, kind: &str) -> Option<i32> {
    let mut connection = pool.acquire().await.unwrap();
    library::orderings_of(&mut connection, series)
        .await
        .unwrap()
        .into_iter()
        .find(|ordering| ordering.kind == kind)
        .map(|ordering| ordering.id)
}

/// Our episode id for a TMDB episode id.
async fn ours(pool: &PgPool, series: i32, tmdb_episode: i64) -> i32 {
    let mut connection = pool.acquire().await.unwrap();
    library::episodes_by_external_id(&mut connection, series, "tmdb")
        .await
        .unwrap()[&tmdb_episode.to_string()]
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn first_refresh_builds_episodes_orderings_and_ids(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;

    let report = refresh_series(&pool, &client(&fake), series).await.unwrap();
    assert_eq!(report.episodes_added, 7);
    assert_eq!(report.orderings, 3, "aired order, DVD, absolute");

    let stored = library::get_series(&pool, series).await.unwrap().unwrap();
    assert_eq!(stored.title, "Possible Agents", "title comes from TMDB");
    assert_eq!(stored.status, SeriesStatus::Ended);
    assert!(
        stored.last_refreshed.is_some(),
        "a refresh records when it ran"
    );
    assert_eq!(
        library::series_external_id(&pool, series, ExternalProvider::Tvdb)
            .await
            .unwrap()
            .as_deref(),
        Some("70001"),
        "TVDB id taken from TMDB (D13)"
    );

    // Display ordering defaults to TMDB's aired order.
    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    let numbers: Vec<_> = shown
        .iter()
        .map(|e| (e.season_number, e.episode_number))
        .collect();
    assert_eq!(
        numbers,
        vec![
            (Some(0), Some(1)),
            (Some(1), Some(1)),
            (Some(1), Some(2)),
            (Some(1), Some(3)),
            (Some(1), Some(4)),
            (Some(2), Some(1)),
            (Some(2), Some(2))
        ]
    );

    // The DVD order reshuffles season 1 and moves 1x04 into its volume 2.
    let dvd = ordering_id(&pool, series, "dvd").await.unwrap();
    assert_eq!(
        library::episodes_numbered(&pool, dvd, 1, 1).await.unwrap(),
        vec![ours(&pool, series, 1102).await]
    );
    assert_eq!(
        library::episodes_numbered(&pool, dvd, 2, 1).await.unwrap(),
        vec![ours(&pool, series, 1104).await]
    );

    let finale: Option<String> =
        sqlx::query_scalar("SELECT finale_type FROM episodes WHERE id = $1")
            .bind(ours(&pool, series, 1202).await)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        finale.as_deref(),
        Some("series"),
        "last episode of an ended show"
    );

    let absolute: Option<i32> = sqlx::query_scalar(
        "SELECT absolute_number FROM ordering_entries WHERE episode_id = $1 AND ordering_id = $2",
    )
    .bind(ours(&pool, series, 1202).await)
    .bind(ordering_id(&pool, series, "absolute").await.unwrap())
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(absolute, Some(6));
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn second_refresh_updates_removes_and_keeps_what_has_files(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();

    // The user has a file for 1x04 and switched the display to the DVD order.
    let four = ours(&pool, series, 1104).await;
    let mut connection = pool.acquire().await.unwrap();
    library::insert_episode_file(
        &mut connection,
        &NewEpisodeFile {
            series_id: series,
            relative_path: "Season 1/four.mkv".to_owned(),
            size: 1,
            scene_name: None,
            release_group: None,
            quality: json!({}),
        },
        &[Coverage {
            episode_id: four,
            part: 0,
        }],
    )
    .await
    .unwrap();
    let dvd = ordering_id(&pool, series, "dvd").await.unwrap();
    library::set_display_ordering(&mut connection, series, dvd)
        .await
        .unwrap();

    // TMDB changes: 1x02 renamed, 1x04 (has a file) and 2x02 (no file) removed,
    // the DVD group withdrawn.
    fake.serve(
        &format!("/tv/{SHOW}"),
        details(&[("grp-abs", "Absolute", 2)]),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1, 1, "One"), episode(1102, 1, 2, "Renamed"),
                                                 episode(1103, 1, 3, "Three")]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": [episode(1201, 2, 1, "Five")]}),
    );
    fake.serve(
        "/tv/episode_group/grp-abs",
        json!({"id": "grp-abs", "name": "Absolute", "type": 2, "groups": [
            {"id": "a1", "name": "Episodes", "order": 1, "episodes": [
                {"id": 1101, "order": 0}, {"id": 1102, "order": 1}, {"id": 1103, "order": 2}, {"id": 1201, "order": 3}]}]}),
    );
    fake.forget("/tv/episode_group/grp-dvd");

    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episodes_added, 0);
    assert_eq!(report.episodes_updated, 5);
    assert_eq!(report.episodes_removed, 1, "2x02 had no file");
    assert_eq!(
        report.episodes_kept_with_files,
        vec![four],
        "1x04 has a file"
    );
    assert_eq!(report.orderings, 2);

    // The withdrawn DVD order is gone and the display fell back to aired order.
    assert_eq!(ordering_id(&pool, series, "dvd").await, None);
    let mut connection = pool.acquire().await.unwrap();
    let display: Vec<_> = library::orderings_of(&mut connection, series)
        .await
        .unwrap()
        .into_iter()
        .filter(|ordering| ordering.is_display)
        .map(|ordering| (ordering.provider, ordering.kind))
        .collect();
    assert_eq!(
        display,
        vec![(OrderingProvider::Tmdb, "official".to_owned())]
    );

    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    let renamed = shown
        .iter()
        .find(|e| e.season_number == Some(1) && e.episode_number == Some(2))
        .unwrap();
    assert_eq!(renamed.title.as_deref(), Some("Renamed"));
    let kept = shown.iter().find(|e| e.id == four).unwrap();
    assert_eq!(
        (kept.season_number, kept.episode_number),
        (None, None),
        "kept, but no longer numbered"
    );
    assert!(kept.episode_file_id.is_some(), "and still holding its file");
}

/// Gives an episode a file of its own.
async fn give_a_file(pool: &PgPool, series: i32, episode: i32) {
    let mut connection = pool.acquire().await.unwrap();
    library::insert_episode_file(
        &mut connection,
        &NewEpisodeFile {
            series_id: series,
            relative_path: format!("Season 1/{episode}.mkv"),
            size: 1,
            scene_name: None,
            release_group: None,
            quality: json!({}),
        },
        &[Coverage {
            episode_id: episode,
            part: 0,
        }],
    )
    .await
    .unwrap();
}

/// TMDB re-creates an episode under a new id at the same number (anime
/// restructures do): the stored episode takes the new id and keeps its
/// row, history, monitoring and file, as upstream's `RefreshEpisodeService`
/// matching on numbers.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_tmdb_recreates_at_the_same_number_is_rekeyed(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();

    // 1x02 has a grab in its history and is unmonitored; 1x04 has a file.
    let two = ours(&pool, series, 1102).await;
    let four = ours(&pool, series, 1104).await;
    sqlx::query(
        "INSERT INTO history (series_id, episode_id, source_title, quality_id, event_type)
         VALUES ($1, $2, 'Possible.Agents.S01E02', 0, 'grabbed')",
    )
    .bind(series)
    .bind(two)
    .execute(&pool)
    .await
    .unwrap();
    library::set_episodes_monitored(&pool, &[two], false)
        .await
        .unwrap();
    give_a_file(&pool, series, four).await;

    // TMDB re-creates both under new ids, at the same numbers.
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1, 1, "One"), episode(1152, 1, 2, "Two again"),
                                                 episode(1103, 1, 3, "Three"), episode(1154, 1, 4, "Four again")]}),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episodes_added, 0, "no duplicate episode");
    assert_eq!(report.episodes_removed, 0, "nothing deleted");
    assert!(
        report.episodes_kept_with_files.is_empty(),
        "1x04 is still numbered: {:?}",
        report.episodes_kept_with_files
    );
    let mut rekeyed = report.episodes_rekeyed.clone();
    rekeyed.sort_unstable();
    let mut wanted = vec![two, four];
    wanted.sort_unstable();
    assert_eq!(rekeyed, wanted);
    assert_eq!(ours(&pool, series, 1152).await, two, "same row, new id");
    assert_eq!(ours(&pool, series, 1154).await, four, "same row, new id");

    let shown = library::displayed_episodes(&pool, series).await.unwrap();
    assert_eq!(shown.len(), 7, "as many episodes as before");
    let at = |number: i32| {
        shown
            .iter()
            .find(|e| e.season_number == Some(1) && e.episode_number == Some(number))
            .unwrap()
    };
    assert_eq!(at(2).id, two);
    assert_eq!(at(2).title.as_deref(), Some("Two again"), "updated");
    assert!(!at(2).monitored, "the user's choice stays");
    assert_eq!(at(4).id, four);
    assert!(at(4).episode_file_id.is_some(), "still holding its file");
    let history: i64 = sqlx::query_scalar("SELECT count(*) FROM history WHERE episode_id = $1")
        .bind(two)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(history, 1, "the history stays");
}

/// The series' display ordering: its kind and TMDB episode group id.
async fn display(pool: &PgPool, series: i32) -> (String, Option<String>) {
    sqlx::query_as("SELECT kind, provider_ref FROM orderings WHERE series_id = $1 AND is_display")
        .bind(series)
        .fetch_one(pool)
        .await
        .unwrap()
}

/// TMDB withdraws the displayed episode group: another group of its kind is
/// displayed when TMDB lists one, else the aired order, and the report says
/// so.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_withdrawn_display_ordering_gives_way_to_one_of_its_kind(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.display_ordering_replaced, None, "nothing withdrawn");
    let dvd = ordering_id(&pool, series, "dvd").await.unwrap();
    let mut connection = pool.acquire().await.unwrap();
    library::set_display_ordering(&mut connection, series, dvd)
        .await
        .unwrap();
    drop(connection);

    // TMDB replaces its DVD group with another DVD group.
    fake.serve(
        &format!("/tv/{SHOW}"),
        details(&[
            ("grp-dvd-2", "DVD Order (fixed)", 3),
            ("grp-abs", "Absolute", 2),
        ]),
    );
    fake.serve(
        "/tv/episode_group/grp-dvd-2",
        json!({"id": "grp-dvd-2", "name": "DVD Order (fixed)", "type": 3, "groups": [
            {"id": "w1", "name": "Volume 1", "order": 1, "episodes": [
                {"id": 1101, "order": 0}, {"id": 1102, "order": 1}, {"id": 1103, "order": 2}]},
            {"id": "w2", "name": "Volume 2", "order": 2, "episodes": [
                {"id": 1104, "order": 0}, {"id": 1201, "order": 1}, {"id": 1202, "order": 2}]}]}),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(
        display(&pool, series).await,
        ("dvd".to_owned(), Some("grp-dvd-2".to_owned())),
        "the other DVD group, not the aired order"
    );
    let change = report.display_ordering_replaced.unwrap();
    assert_eq!(change.old_kind, "dvd");
    assert_eq!(change.old_group.as_deref(), Some("grp-dvd"));
    assert_eq!(change.new_group.as_deref(), Some("grp-dvd-2"));

    // No DVD group left: the aired order, said so.
    fake.serve(
        &format!("/tv/{SHOW}"),
        details(&[("grp-abs", "Absolute", 2)]),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(display(&pool, series).await, ("official".to_owned(), None));
    let change = report.display_ordering_replaced.unwrap();
    assert_eq!(change.old_group.as_deref(), Some("grp-dvd-2"));
    assert_eq!(change.new_group, None, "TMDB's aired order");
}

/// The episodes' numbers as displayed, by our episode id.
async fn numbers(pool: &PgPool, series: i32) -> Vec<(i32, Option<i32>, Option<i32>)> {
    let mut shown: Vec<_> = library::displayed_episodes(pool, series)
        .await
        .unwrap()
        .into_iter()
        .map(|e| (e.id, e.season_number, e.episode_number))
        .collect();
    shown.sort_unstable();
    shown
}

/// A season TMDB answers with no episodes is not a removal: its episodes
/// stay, numbered, and the report says so. The rest still updates.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_season_answered_empty_keeps_its_episodes(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    let before = numbers(&pool, series).await;

    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": []}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1, 1, "One"), episode(1102, 1, 2, "Renamed"),
                                                 episode(1103, 1, 3, "Three"), episode(1104, 1, 4, "Four")]}),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episodes_removed, 0, "season 2's episodes stay");
    assert_eq!(report.empty_seasons_kept, vec![2]);
    assert!(!report.empty_show_kept, "only one season was empty");
    assert_eq!(numbers(&pool, series).await, before, "still numbered");
    assert_eq!(
        season_flags(&pool, series).await,
        vec![(0, false), (1, true), (2, true)]
    );
    let renamed: Option<String> = sqlx::query_scalar("SELECT title FROM episodes WHERE id = $1")
        .bind(ours(&pool, series, 1102).await)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        renamed.as_deref(),
        Some("Renamed"),
        "season 1 still updates"
    );
}

/// TMDB answers with no seasons at all: every episode stays, with its
/// numbers and season flags.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_show_answered_without_episodes_keeps_them_all(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    let mut connection = pool.acquire().await.unwrap();
    library::set_season_monitored(&mut connection, series, 2, false)
        .await
        .unwrap();
    drop(connection);
    let before = numbers(&pool, series).await;
    let flags = season_flags(&pool, series).await;

    let mut bare = details(&[("grp-dvd", "DVD Order", 3), ("grp-abs", "Absolute", 2)]);
    bare["seasons"] = json!([]);
    fake.serve(&format!("/tv/{SHOW}"), bare);
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episodes_removed, 0, "nothing deleted");
    assert!(report.empty_show_kept, "the whole show was empty");
    assert_eq!(report.empty_seasons_kept, vec![0, 1, 2]);
    assert_eq!(numbers(&pool, series).await, before, "still numbered");
    assert_eq!(
        season_flags(&pool, series).await,
        flags,
        "seasons and choices stay"
    );
    let dvd = ordering_id(&pool, series, "dvd").await.unwrap();
    assert_eq!(
        library::episodes_numbered(&pool, dvd, 1, 1).await.unwrap(),
        vec![ours(&pool, series, 1102).await],
        "the episode groups still place them"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_external_id_owned_by_another_series_is_skipped_not_fatal(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let other = add_series(&pool, "Other", "1").await;
    let mut connection = pool.acquire().await.unwrap();
    library::set_series_external_id(&mut connection, other, ExternalProvider::Tvdb, "70001")
        .await
        .unwrap();
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;

    let report = refresh_series(&pool, &client(&fake), series).await.unwrap();
    assert_eq!(report.external_ids_skipped, vec!["tvdb:70001".to_owned()]);
    assert_eq!(
        report.episodes_added, 7,
        "the rest of the refresh went through"
    );
    assert_eq!(
        library::series_external_id(&pool, series, ExternalProvider::Imdb)
            .await
            .unwrap()
            .as_deref(),
        Some("tt0000001")
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_fetch_changes_nothing(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    // A group TMDB answers without its type can't be read. (A group
    // answering 404 is skipped instead; see below.)
    fake.serve("/tv/episode_group/grp-abs", json!({"id": "grp-abs"}));
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;

    let error = refresh_series(&pool, &client(&fake), series)
        .await
        .unwrap_err();
    assert!(matches!(error, RefreshError::Tmdb(_)), "{error}");
    assert!(
        library::displayed_episodes(&pool, series)
            .await
            .unwrap()
            .is_empty(),
        "a failed first fetch stores no episode"
    );
    assert_eq!(
        library::get_series(&pool, series)
            .await
            .unwrap()
            .unwrap()
            .title,
        "Placeholder"
    );
}

/// As upstream's `RefreshSeriesService`: a series TMDB answers 404 for is
/// marked deleted, the refresh fails, and nothing else changes.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_tmdb_no_longer_has_is_marked_deleted(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    let before = library::displayed_episodes(&pool, series).await.unwrap();
    let refreshed = library::get_series(&pool, series)
        .await
        .unwrap()
        .unwrap()
        .last_refreshed;

    fake.forget(&format!("/tv/{SHOW}"));
    let error = refresh_series(&pool, &tmdb, series).await.unwrap_err();
    assert!(
        matches!(error, RefreshError::GoneFromTmdb { series_id, tmdb_id }
            if series_id == series && tmdb_id == SHOW),
        "{error}"
    );
    let stored = library::get_series(&pool, series).await.unwrap().unwrap();
    assert_eq!(stored.status, SeriesStatus::Deleted);
    assert_eq!(stored.last_refreshed, refreshed, "nothing else written");
    assert_eq!(
        library::displayed_episodes(&pool, series).await.unwrap(),
        before,
        "the episodes stay"
    );

    // TMDB has it again: its status comes back.
    serve_first_version(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    let stored = library::get_series(&pool, series).await.unwrap().unwrap();
    assert_eq!(stored.status, SeriesStatus::Ended);
}

/// An episode group TMDB lists but answers 404 for doesn't fail the
/// refresh: it is skipped, its stored ordering kept, and reported.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn an_episode_group_answering_404_is_skipped(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    let dvd = ordering_id(&pool, series, "dvd").await.unwrap();

    fake.forget("/tv/episode_group/grp-dvd");
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1, 1, "One"), episode(1102, 1, 2, "Renamed"),
                                                 episode(1103, 1, 3, "Three"), episode(1104, 1, 4, "Four")]}),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episode_groups_skipped, vec!["grp-dvd".to_owned()]);
    assert_eq!(
        ordering_id(&pool, series, "dvd").await,
        Some(dvd),
        "the stored DVD order stays"
    );
    assert_eq!(
        library::episodes_numbered(&pool, dvd, 1, 1).await.unwrap(),
        vec![ours(&pool, series, 1102).await],
        "with its entries"
    );
    let renamed: Option<String> = sqlx::query_scalar("SELECT title FROM episodes WHERE id = $1")
        .bind(ours(&pool, series, 1102).await)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(renamed.as_deref(), Some("Renamed"), "the rest is refreshed");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_series_without_a_tmdb_id_is_an_error(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    let mut connection = pool.acquire().await.unwrap();
    let series = library::insert_series(
        &mut connection,
        &NewSeries {
            title: "No Id".to_owned(),
            sort_title: "no id".to_owned(),
            clean_title: "noid".to_owned(),
            title_slug: "no-id".to_owned(),
            path: "/tv/No Id".to_owned(),
            metadata_provider: MetadataProvider::Tmdb,
            series_type: SeriesType::Standard,
            quality_profile_id: 1,
            monitored: true,
            season_folder: true,
        },
    )
    .await
    .unwrap();
    let error = refresh_series(&pool, &client(&fake), series)
        .await
        .unwrap_err();
    assert!(
        matches!(error, RefreshError::NoTmdbId(id) if id == series),
        "{error}"
    );
    assert!(fake.seen().is_empty(), "nothing asked of TMDB");
}

fn pending(monitor: MonitorType, season_type: &str) -> PendingAdd {
    PendingAdd {
        monitor,
        ignore_episodes_with_files: false,
        ignore_episodes_without_files: false,
        search_for_missing_episodes: true,
        search_for_cutoff_unmet_episodes: false,
        seasons: Vec::new(),
        season_type: season_type.to_owned(),
    }
}

/// The add choices applied, as the server's refresh command does once the
/// refresh and the scan after it are done (D18).
async fn apply_add(pool: &PgPool, series: i32) -> Option<library::AppliedAdd> {
    let mut transaction = pool.begin().await.unwrap();
    let applied =
        library::apply_pending_add(&mut transaction, series, chrono::Utc::now().date_naive())
            .await
            .unwrap();
    transaction.commit().await.unwrap();
    applied
}

async fn monitored(pool: &PgPool, series: i32) -> Vec<i32> {
    sqlx::query_scalar("SELECT id FROM episodes WHERE series_id = $1 AND monitored ORDER BY id")
        .bind(series)
        .fetch_all(pool)
        .await
        .unwrap()
}

/// The display ordering's season flags, by season number.
async fn season_flags(pool: &PgPool, series: i32) -> Vec<(i32, bool)> {
    sqlx::query_as(
        "SELECT s.season_number, s.monitored FROM ordering_seasons s \
         JOIN orderings o ON o.id = s.ordering_id AND o.is_display \
         WHERE o.series_id = $1 ORDER BY s.season_number",
    )
    .bind(series)
    .fetch_all(pool)
    .await
    .unwrap()
}

/// D182: what a refresh adds is monitored as upstream's `UpdateSeasons`
/// and `GetMonitoredStatus`: new seasons by "monitor new items" (season 0
/// never), new episodes by their season (an episode 0 outside season 1
/// never).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_refresh_monitors_new_seasons_and_episodes_as_the_series_says(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let tmdb = client(&fake);
    refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(
        season_flags(&pool, series).await,
        vec![(0, false), (1, true), (2, true)],
        "new items: all, but not the specials"
    );
    let special = ours(&pool, series, 1000).await;
    assert!(
        !monitored(&pool, series).await.contains(&special),
        "a new special is not monitored"
    );

    // The user unmonitors season 1 and new items.
    let mut connection = pool.acquire().await.unwrap();
    library::set_season_monitored(&mut connection, series, 1, false)
        .await
        .unwrap();
    sqlx::query("UPDATE series SET monitor_new_items = 'none' WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await
        .unwrap();
    // TMDB adds 1x05, a second special and a season 3.
    let mut later = details(&[("grp-dvd", "DVD Order", 3), ("grp-abs", "Absolute", 2)]);
    later["seasons"]
        .as_array_mut()
        .unwrap()
        .push(json!({"season_number": 3, "name": "Season 3"}));
    fake.serve(&format!("/tv/{SHOW}"), later.clone());
    fake.serve(
        &format!("/tv/{SHOW}/season/0"),
        json!({"season_number": 0, "episodes": [episode(1000, 0, 1, "Special"), episode(1001, 0, 2, "More")]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/1"),
        json!({"season_number": 1, "episodes": [episode(1101, 1, 1, "One"), episode(1102, 1, 2, "Two"),
                                                 episode(1103, 1, 3, "Three"), episode(1104, 1, 4, "Four"),
                                                 episode(1105, 1, 5, "Five")]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/3"),
        json!({"season_number": 3, "episodes": [episode(1301, 3, 1, "New")]}),
    );
    let report = refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(report.episodes_added, 3);
    assert_eq!(
        season_flags(&pool, series).await,
        vec![(0, false), (1, false), (2, true), (3, false)],
        "new items: none"
    );
    let now = monitored(&pool, series).await;
    for tmdb_episode in [1001, 1105, 1301] {
        let id = ours(&pool, series, tmdb_episode).await;
        assert!(!now.contains(&id), "{tmdb_episode} follows its season");
    }

    // With new items monitored again, a season 4 and 2x03 are.
    sqlx::query("UPDATE series SET monitor_new_items = 'all' WHERE id = $1")
        .bind(series)
        .execute(&pool)
        .await
        .unwrap();
    later["seasons"]
        .as_array_mut()
        .unwrap()
        .push(json!({"season_number": 4, "name": "Season 4"}));
    fake.serve(&format!("/tv/{SHOW}"), later);
    fake.serve(
        &format!("/tv/{SHOW}/season/2"),
        json!({"season_number": 2, "episodes": [episode(1201, 2, 1, "Five"), episode(1202, 2, 2, "Last"),
                                                 episode(1203, 2, 3, "Bonus")]}),
    );
    fake.serve(
        &format!("/tv/{SHOW}/season/4"),
        json!({"season_number": 4, "episodes": [episode(1401, 4, 1, "Newer")]}),
    );
    refresh_series(&pool, &tmdb, series).await.unwrap();
    assert_eq!(
        season_flags(&pool, series).await,
        vec![(0, false), (1, false), (2, true), (3, false), (4, true)]
    );
    let now = monitored(&pool, series).await;
    for tmdb_episode in [1203, 1401] {
        let id = ours(&pool, series, tmdb_episode).await;
        assert!(now.contains(&id), "{tmdb_episode} follows its season");
    }
}

/// D18: the add choices wait out the first refresh (the scan after it
/// records the files they read), then apply over the episodes and the
/// chosen display ordering, and are cleared.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn first_refresh_applies_the_add_choices(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let mut connection = pool.acquire().await.unwrap();
    library::set_pending_add(
        &mut connection,
        series,
        &pending(MonitorType::FirstSeason, "dvd"),
    )
    .await
    .unwrap();
    drop(connection);

    refresh_series(&pool, &client(&fake), series).await.unwrap();
    assert!(
        library::has_pending_add(&pool, series).await.unwrap(),
        "the refresh leaves the add choices for after the scan"
    );
    let applied = apply_add(&pool, series).await.expect("choices applied");
    assert!(
        applied.search_for_missing_episodes,
        "recorded for the search step"
    );
    assert!(
        !library::has_pending_add(&pool, series).await.unwrap(),
        "the add choices are cleared once applied"
    );

    // DVD season 1 is 1102, 1101, 1103; aired 1x04 sits in DVD season 2.
    let mut wanted = vec![
        ours(&pool, series, 1101).await,
        ours(&pool, series, 1102).await,
        ours(&pool, series, 1103).await,
    ];
    wanted.sort_unstable();
    assert_eq!(monitored(&pool, series).await, wanted);
    assert_eq!(applied.monitored_seasons, vec![1]);
    let shown: Vec<(i32, bool)> = sqlx::query_as(
        "SELECT s.season_number, s.monitored FROM ordering_seasons s JOIN orderings o ON o.id = s.ordering_id \
         WHERE o.series_id = $1 AND o.is_display ORDER BY 1",
    )
    .bind(series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(shown, vec![(1, true), (2, false)]);
    let display: String =
        sqlx::query_scalar("SELECT kind FROM orderings WHERE series_id = $1 AND is_display")
            .bind(series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(display, "dvd", "the chosen season type is displayed");

    // Later refreshes leave monitoring alone.
    refresh_series(&pool, &client(&fake), series).await.unwrap();
    assert!(
        apply_add(&pool, series).await.is_none(),
        "later refreshes apply no add choices"
    );
    assert_eq!(monitored(&pool, series).await, wanted);
}

/// D18: a refresh that fails keeps the choices for the next attempt.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failed_first_refresh_keeps_the_add_choices(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    fake.forget(&format!("/tv/{SHOW}/season/2"));
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    let mut connection = pool.acquire().await.unwrap();
    library::set_pending_add(
        &mut connection,
        series,
        &pending(MonitorType::None, "official"),
    )
    .await
    .unwrap();
    drop(connection);

    assert!(
        refresh_series(&pool, &client(&fake), series).await.is_err(),
        "the first refresh fails without season 2"
    );
    assert!(
        library::has_pending_add(&pool, series).await.unwrap(),
        "a failed first refresh keeps the add choices"
    );

    serve_first_version(&fake);
    refresh_series(&pool, &client(&fake), series).await.unwrap();
    assert!(
        apply_add(&pool, series).await.is_some(),
        "the next good refresh applies the kept choices"
    );
    assert!(monitored(&pool, series).await.is_empty(), "monitor none");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn refresh_keeps_the_cast_season_posters_and_episode_stills(pool: PgPool) {
    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    refresh_series(&pool, &client(&fake), series).await.unwrap();

    let view = &library::series_views(&pool, Some(&[series])).await.unwrap()[0];
    assert_eq!(
        view.actors,
        json!([
            {"name": "Lead Actor", "character": "Hero", "images": [
                {"coverType": "headshot", "remoteUrl": "https://image.tmdb.org/t/p/original/lead.jpg"}]},
            {"name": "Second Billed", "character": "Sidekick", "images": []}
        ]),
        "billing order, the role played most, no nameless entries"
    );
    let seasons = library::season_views(&pool, Some(&[series])).await.unwrap();
    let season = |number: i32| {
        seasons
            .iter()
            .find(|season| season.season_number == number)
            .unwrap()
            .images
            .clone()
    };
    assert_eq!(
        season(1),
        json!([{"coverType": "poster", "remoteUrl": "https://image.tmdb.org/t/p/original/s1.jpg"}])
    );
    assert_eq!(season(2), json!([]));
    let filter = library::EpisodeFilter {
        episode_ids: Some(vec![
            ours(&pool, series, 1101).await,
            ours(&pool, series, 1102).await,
        ]),
        ..library::EpisodeFilter::default()
    };
    let episodes = library::episode_views(&pool, &filter).await.unwrap();
    assert_eq!(
        episodes[0].images,
        json!([{"coverType": "screenshot", "remoteUrl": "https://image.tmdb.org/t/p/original/still.jpg"}])
    );
    assert_eq!(
        episodes[0].ratings,
        Some(json!({"votes": 12, "value": 8.1}))
    );
    assert_eq!(episodes[0].tmdb_id.as_deref(), Some("1101"));
    assert_eq!(episodes[1].images, json!([]));
    assert_eq!(episodes[1].ratings, None);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn xem_mappings_become_the_scene_ordering(pool: PgPool) {
    use denkeeper_metadata::xem::{SceneUpdate, XemClient, update_scene_numbering};

    let fake = FakeTmdb::start().await;
    serve_first_version(&fake);
    let series = add_series(&pool, "Placeholder", &SHOW.to_string()).await;
    refresh_series(&pool, &client(&fake), series).await.unwrap();

    let xem_server = FakeTmdb::start().await;
    let xem = XemClient::with_base_url(xem_server.base_url.clone()).unwrap();
    xem_server.serve(
        "/havemap",
        json!({"result": "success", "data": ["70001", "5"]}),
    );
    // The scene splits TVDB's season 1 after its second episode.
    xem_server.serve(
        "/all",
        json!({"result": "success", "data": [
            {"scene": {"season": 1, "episode": 1, "absolute": 1}, "tvdb": {"season": 1, "episode": 1, "absolute": 1}},
            {"scene": {"season": 1, "episode": 2, "absolute": 2}, "tvdb": {"season": 1, "episode": 2, "absolute": 2}},
            {"scene": {"season": 2, "episode": 1, "absolute": 3}, "tvdb": {"season": 1, "episode": 3, "absolute": 3}}
        ]}),
    );
    xem_server.serve(
        "/allNames",
        json!({"result": "success", "data": {
            "70001": [{"Possible Agents": -1}, {"Possible Agents Part Two": 2}, {"Odd": "x"}],
            "5": [{"Someone Else": -1}]
        }}),
    );
    let update = update_scene_numbering(&pool, &xem, series).await.unwrap();
    assert_eq!(update, SceneUpdate::Updated(7));
    let titles: Vec<(String, String, Option<i32>)> = sqlx::query_as(
        "SELECT title, clean_title, scene_season_number FROM alternate_titles
         WHERE series_id = $1 ORDER BY id",
    )
    .bind(series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(
        titles,
        [
            (
                "Possible Agents".to_owned(),
                "possibleagents".to_owned(),
                None
            ),
            (
                "Possible Agents Part Two".to_owned(),
                "possibleagentsparttwo".to_owned(),
                Some(2)
            ),
        ],
        "XEM's names, a season's own, one without a season number skipped"
    );
    // An empty name list (an XEM fault) changes nothing: upstream refuses
    // it, and a fresh client has no older list to fall back on (I5).
    xem_server.serve("/allNames", json!({"result": "success", "data": {}}));
    let fresh = XemClient::with_base_url(xem_server.base_url.clone()).unwrap();
    update_scene_numbering(&pool, &fresh, series).await.unwrap();
    let kept: i64 =
        sqlx::query_scalar("SELECT count(*) FROM alternate_titles WHERE series_id = $1")
            .bind(series)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(kept, 2, "the titles stay");
    xem_server.serve(
        "/allNames",
        json!({"result": "success", "data": {
            "70001": [{"Possible Agents": -1}, {"Possible Agents Part Two": 2}, {"Odd": "x"}],
            "5": [{"Someone Else": -1}]
        }}),
    );
    let seen = xem_server.seen();
    assert!(
        seen.iter().any(|seen| seen.path == "/all"
            && seen.query.contains("id=70001")
            && seen.query.contains("origin=tvdb")),
        "{seen:?}"
    );

    let scene = |tmdb_episode: i64| {
        let pool = pool.clone();
        async move {
            let id = ours(&pool, series, tmdb_episode).await;
            let filter = library::EpisodeFilter {
                episode_ids: Some(vec![id]),
                ..library::EpisodeFilter::default()
            };
            let view = library::episode_views(&pool, &filter)
                .await
                .unwrap()
                .remove(0);
            (
                view.scene_season_number,
                view.scene_episode_number,
                view.scene_absolute_number,
                view.unverified_scene_numbering,
            )
        }
    };
    assert_eq!(scene(1103).await, (Some(2), Some(1), Some(3), false));
    assert_eq!(
        scene(1104).await,
        (Some(2), Some(2), Some(4), true),
        "extrapolated"
    );
    assert_eq!(
        scene(1201).await,
        (Some(3), Some(1), None, true),
        "a season on"
    );
    assert_eq!(scene(1000).await, (None, None, None, false), "not on XEM");
    let flag: bool = sqlx::query_scalar("SELECT use_scene_numbering FROM series WHERE id = $1")
        .bind(series)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert!(flag, "XEM mappings turn scene numbering on");
    // Matching reads releases in the scene ordering too: its seasons exist.
    let seasons: Vec<i32> = sqlx::query_scalar(
        "SELECT s.season_number FROM ordering_seasons s JOIN orderings o ON o.id = s.ordering_id
         WHERE o.series_id = $1 AND o.provider = 'scene' ORDER BY 1",
    )
    .bind(series)
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(seasons, [0, 1, 2, 3]);

    // Mappings that name none of TMDB's episodes leave the numbers as
    // they were.
    xem_server.serve(
        "/all",
        json!({"result": "success", "data": [
            {"scene": {"season": 5, "episode": 1, "absolute": 40}, "tvdb": {"season": 9, "episode": 1, "absolute": 40}}
        ]}),
    );
    let update = update_scene_numbering(&pool, &xem, series).await.unwrap();
    assert_eq!(update, SceneUpdate::Kept);
    assert_eq!(
        scene(1103).await,
        (Some(2), Some(1), Some(3), false),
        "the stored mapping stays"
    );
    assert_eq!(
        scene(1104).await,
        (Some(2), Some(2), Some(4), true),
        "and its extrapolation"
    );

    // XEM drops the series: the scene ordering goes with it.
    xem_server.serve(
        "/all",
        json!({"result": "failure", "message": "no show with the tvdb_id 70001 found", "data": []}),
    );
    let update = update_scene_numbering(&pool, &xem, series).await.unwrap();
    assert_eq!(update, SceneUpdate::Cleared);
    let orderings: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM orderings WHERE series_id = $1 AND provider = 'scene'",
    )
    .bind(series)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(orderings, 0);
    assert_eq!(scene(1103).await, (None, None, None, false));
}
