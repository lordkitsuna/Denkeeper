//! Connections and the notification outbox against a real PostgreSQL 19.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
#![allow(clippy::unwrap_used)]

use denkeeper_db::connections::{self, ConnectionDefinition, NewNotification};
use denkeeper_db::library::{self, MetadataProvider, NewSeries, SeriesType};
use serde_json::{Map, json};
use sqlx::PgPool;

async fn connection(
    pool: &PgPool,
    name: &str,
    events: &[&str],
    warnings: bool,
    tags: &[i32],
) -> i32 {
    library_connection(
        pool,
        denkeeper_profiles::Library::Series,
        name,
        events,
        warnings,
        tags,
        None,
    )
    .await
}

async fn library_connection(
    pool: &PgPool,
    library: denkeeper_profiles::Library,
    name: &str,
    events: &[&str],
    warnings: bool,
    tags: &[i32],
    link_id: Option<i32>,
) -> i32 {
    connections::insert_connection(
        pool,
        library,
        &ConnectionDefinition {
            name: name.to_owned(),
            implementation: "Discord".to_owned(),
            config_contract: "DiscordSettings".to_owned(),
            settings: Map::new(),
            events: events.iter().map(|e| (*e).to_owned()).collect(),
            include_health_warnings: warnings,
            tags: tags.to_vec(),
        },
        link_id,
    )
    .await
    .unwrap()
}

async fn series(pool: &PgPool, title: &str, tags: &[i32]) -> i32 {
    let mut connection = pool.acquire().await.unwrap();
    let id = library::insert_series(
        &mut connection,
        &NewSeries {
            title: title.to_owned(),
            sort_title: title.to_lowercase(),
            clean_title: title.to_lowercase(),
            title_slug: title.to_lowercase(),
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
    library::set_series_tags(&mut connection, id, tags)
        .await
        .unwrap();
    id
}

async fn targets(pool: &PgPool, notification: NewNotification<'_>) -> Vec<i32> {
    let mut connection = pool.acquire().await.unwrap();
    let Some(event) = connections::enqueue_notification(&mut connection, &notification)
        .await
        .unwrap()
    else {
        return Vec::new();
    };
    sqlx::query_scalar(
        "SELECT connection_id FROM notification_deliveries WHERE event_id = $1 ORDER BY 1",
    )
    .bind(event)
    .fetch_all(pool)
    .await
    .unwrap()
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn events_go_to_the_connections_that_want_them(pool: PgPool) {
    let mut db = pool.acquire().await.unwrap();
    let anime = library::ensure_tag(&mut db, "anime").await.unwrap();
    drop(db);
    let everything = connection(
        &pool,
        "All",
        &["Grab", "Download", "HealthIssue"],
        false,
        &[],
    )
    .await;
    let anime_only = connection(
        &pool,
        "Anime",
        &["Grab", "Download", "Upgrade"],
        true,
        &[anime],
    )
    .await;
    let warnings = connection(&pool, "Warnings", &["HealthIssue"], true, &[anime]).await;
    let tagged = series(&pool, "Frieren", &[anime]).await;
    let plain = series(&pool, "Fargo", &[]).await;
    let notice = json!({"event": "Grab"});
    let grab = |series_id| NewNotification {
        event: "Grab",
        required: &["Grab"],
        series_id: Some(series_id),
        movie_id: None,
        artist_id: None,
        library: Some("series"),
        ignore_tags: false,
        warning: false,
        notice: &notice,
    };
    assert_eq!(targets(&pool, grab(tagged)).await, [everything, anime_only]);
    assert_eq!(
        targets(&pool, grab(plain)).await,
        [everything],
        "tags must match"
    );

    // An upgrade needs Download and Upgrade.
    let upgrade = NewNotification {
        event: "Download",
        required: &["Download", "Upgrade"],
        ..grab(tagged)
    };
    assert_eq!(targets(&pool, upgrade).await, [anime_only]);

    // Health ignores tags; a warning needs includeHealthWarnings.
    let health = |warning| NewNotification {
        event: "HealthIssue",
        required: &["HealthIssue"],
        series_id: None,
        movie_id: None,
        artist_id: None,
        library: None,
        ignore_tags: true,
        warning,
        notice: &notice,
    };
    assert_eq!(targets(&pool, health(false)).await, [everything, warnings]);
    assert_eq!(targets(&pool, health(true)).await, [warnings]);

    // Nobody wants it: nothing is written.
    let before: i64 = sqlx::query_scalar("SELECT count(*) FROM notification_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    let rename = NewNotification {
        event: "Rename",
        required: &["Rename"],
        ..grab(plain)
    };
    assert!(
        targets(&pool, rename).await.is_empty(),
        "no connection wants Rename, so nobody is targeted"
    );
    let after: i64 = sqlx::query_scalar("SELECT count(*) FROM notification_events")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(before, after);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn movie_events_go_to_the_movie_connections_and_health_once_per_pair(pool: PgPool) {
    use denkeeper_profiles::Library::{Movies, Series};
    let mut db = pool.acquire().await.unwrap();
    let kids = library::ensure_tag(&mut db, "kids").await.unwrap();
    drop(db);
    let shows = library_connection(
        &pool,
        Series,
        "Shows",
        &["Grab", "HealthIssue"],
        false,
        &[],
        None,
    )
    .await;
    let link: i32 = sqlx::query_scalar("SELECT link_id FROM connections WHERE id = $1")
        .bind(shows)
        .fetch_one(&pool)
        .await
        .unwrap();
    let linked = library_connection(
        &pool,
        Movies,
        "Shows",
        &["Grab", "HealthIssue"],
        false,
        &[],
        Some(link),
    )
    .await;
    let kids_movies = library_connection(
        &pool,
        Movies,
        "Kids",
        &["Grab", "HealthIssue"],
        false,
        &[kids],
        None,
    )
    .await;
    let movie: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'The Movie', 'movie', 'movie', 'the-movie-603', '/movies/The Movie', 1)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let notice = json!({"event": "Grab"});
    let grab = NewNotification {
        event: "Grab",
        required: &["Grab"],
        series_id: None,
        movie_id: Some(movie),
        artist_id: None,
        library: Some("movies"),
        ignore_tags: false,
        warning: false,
        notice: &notice,
    };
    assert_eq!(
        targets(&pool, grab.clone()).await,
        [linked],
        "the movies' copies only"
    );
    sqlx::query("INSERT INTO movie_tags (movie_id, tag_id) VALUES ($1, $2)")
        .bind(movie)
        .bind(kids)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        targets(&pool, grab).await,
        [linked, kids_movies],
        "tags by movie"
    );

    let health = NewNotification {
        event: "HealthIssue",
        required: &["HealthIssue"],
        series_id: None,
        movie_id: None,
        artist_id: None,
        library: None,
        ignore_tags: true,
        warning: false,
        notice: &notice,
    };
    assert_eq!(
        targets(&pool, health).await,
        [shows, kids_movies],
        "a linked pair hears health once, through the shows' copy"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn deliveries_are_leased_retried_and_trimmed(pool: PgPool) {
    let id = connection(&pool, "All", &["Grab"], false, &[]).await;
    let show = series(&pool, "Fargo", &[]).await;
    let notice = json!({"event": "Grab", "x": 1});
    let mut db = pool.acquire().await.unwrap();
    let event = connections::enqueue_notification(
        &mut db,
        &NewNotification {
            event: "Grab",
            required: &["Grab"],
            series_id: Some(show),
            movie_id: None,
            artist_id: None,
            library: Some("series"),
            ignore_tags: false,
            warning: false,
            notice: &notice,
        },
    )
    .await
    .unwrap()
    .unwrap();
    drop(db);

    let claimed = connections::claim_due_deliveries(&pool, 10, 300.0)
        .await
        .unwrap();
    assert_eq!(claimed.len(), 1);
    assert_eq!(
        (
            claimed[0].event_id,
            claimed[0].connection_id,
            claimed[0].attempts
        ),
        (event, id, 1)
    );
    assert_eq!(claimed[0].notice, notice);
    assert_eq!(claimed[0].implementation, "Discord");
    assert!(
        connections::claim_due_deliveries(&pool, 10, 300.0)
            .await
            .unwrap()
            .is_empty(),
        "leased"
    );

    // A failure due now is claimed again, counting the attempt.
    connections::delivery_failed(&pool, event, id, "HTTP 500", Some(chrono::Utc::now()))
        .await
        .unwrap();
    let again = connections::claim_due_deliveries(&pool, 10, 300.0)
        .await
        .unwrap();
    assert_eq!(again[0].attempts, 2);

    // Not trimmed while pending; trimmed once sent.
    let later = chrono::Utc::now() + chrono::Duration::days(1);
    assert_eq!(
        connections::trim_notifications(&pool, later).await.unwrap(),
        0
    );
    connections::delivery_sent(&pool, event, id).await.unwrap();
    assert_eq!(
        connections::trim_notifications(&pool, later).await.unwrap(),
        1
    );

    // Deleting a connection drops its deliveries.
    let mut db = pool.acquire().await.unwrap();
    connections::enqueue_notification(
        &mut db,
        &NewNotification {
            event: "Grab",
            required: &["Grab"],
            series_id: Some(show),
            movie_id: None,
            artist_id: None,
            library: Some("series"),
            ignore_tags: false,
            warning: false,
            notice: &notice,
        },
    )
    .await
    .unwrap();
    drop(db);
    connections::delete_connections(&pool, denkeeper_profiles::Library::Series, &[id])
        .await
        .unwrap();
    assert!(
        connections::claim_due_deliveries(&pool, 10, 1.0)
            .await
            .unwrap()
            .is_empty(),
        "deleting a connection drops its pending deliveries"
    );
}
