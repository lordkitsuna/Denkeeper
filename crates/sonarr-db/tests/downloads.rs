//! Download clients, tracked downloads and scheduled tasks against a real
//! PostgreSQL 19 (one fresh database per test).
//! Run: DATABASE_URL=postgres://... cargo test -p sonarr-db --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use serde_json::Map;
use serde_json::json;
use sonarr_db::commands::{self, CommandFlags, NewCommand, Outcome, Priority, Trigger};
use sonarr_db::downloads::{
    self, ClientView, DownloadClientDefinition, MatchUpdate, SaveDownloadClientError,
    StatusMessage, TrackedUpdate,
};
use sonarr_db::library::{self, MetadataProvider, NewEpisode, NewSeries, SeriesType};
use sqlx::PgPool;
use uuid::Uuid;

fn definition(name: &str) -> DownloadClientDefinition {
    let mut settings = Map::new();
    settings.insert("host".to_owned(), json!("localhost"));
    DownloadClientDefinition {
        name: name.to_owned(),
        implementation: "Transmission".to_owned(),
        config_contract: "TransmissionSettings".to_owned(),
        settings,
        enable: true,
        protocol: "torrent".to_owned(),
        priority: 1,
        remove_completed_downloads: true,
        remove_failed_downloads: true,
        tags: Vec::new(),
    }
}

fn view(download_id: &str, title: &str) -> ClientView {
    ClientView {
        download_id: download_id.to_owned(),
        title: title.to_owned(),
        category: Some("tv-sonarr".to_owned()),
        output_path: format!("/downloads/{title}"),
        total_size: 1000,
        remaining_size: 100,
        remaining_ms: Some(60_000),
        seed_ratio: Some(0.0),
        client_status: "downloading".to_owned(),
        client_message: None,
        can_be_removed: false,
        can_move_files: false,
        has_post_import_category: false,
    }
}

fn update(download_id: &str, title: &str, matched: Option<MatchUpdate>) -> TrackedUpdate {
    TrackedUpdate {
        view: view(download_id, title),
        state: "downloading".to_owned(),
        status: "ok".to_owned(),
        status_messages: Vec::new(),
        matched,
    }
}

async fn series_with_episodes(pool: &PgPool) -> (i32, Vec<i32>) {
    let mut connection = pool.acquire().await.unwrap();
    let series = NewSeries {
        title: "Droned".to_owned(),
        sort_title: "droned".to_owned(),
        clean_title: "droned".to_owned(),
        title_slug: "droned".to_owned(),
        path: "/tv/Droned".to_owned(),
        metadata_provider: MetadataProvider::Tmdb,
        series_type: SeriesType::Standard,
        quality_profile_id: 1,
        monitored: true,
        season_folder: true,
    };
    let series_id = library::insert_series(&mut connection, &series)
        .await
        .unwrap();
    let mut episodes = Vec::new();
    for title in ["Pilot", "Second"] {
        let new = NewEpisode {
            title: Some(title.to_owned()),
            ..NewEpisode::default()
        };
        episodes.push(
            library::insert_episode(&mut connection, series_id, &new)
                .await
                .unwrap(),
        );
    }
    (series_id, episodes)
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn download_clients_round_trip_with_unique_names_and_real_tags(pool: PgPool) {
    let id = downloads::insert_download_client(&pool, &definition("Transmission"))
        .await
        .unwrap();
    let stored = downloads::download_client(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.definition, definition("Transmission"), "round trip");

    let duplicate = downloads::insert_download_client(&pool, &definition("TRANSMISSION")).await;
    assert!(
        matches!(duplicate, Err(SaveDownloadClientError::NameTaken(_))),
        "names are unique ignoring case: {duplicate:?}"
    );

    let mut tagged = definition("Transmission");
    tagged.tags = vec![99];
    let missing = downloads::update_download_client(&pool, id, &tagged).await;
    assert!(
        matches!(missing, Err(SaveDownloadClientError::MissingTags(ref tags)) if tags == &[99]),
        "{missing:?}"
    );
    let tag = sqlx::query_scalar!("INSERT INTO tags (label) VALUES ('hd') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    tagged.tags = vec![tag];
    tagged.priority = 5;
    assert!(
        downloads::update_download_client(&pool, id, &tagged)
            .await
            .unwrap(),
        "updated"
    );
    let stored = downloads::download_client(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.definition, tagged, "tags and priority saved");
    assert!(
        !downloads::update_download_client(&pool, 9999, &tagged)
            .await
            .unwrap(),
        "no such client"
    );

    downloads::record_poll(&pool, id, Some("Unable to connect"))
        .await
        .unwrap();
    let stored = downloads::download_client(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        stored.poll_error.as_deref(),
        Some("Unable to connect"),
        "poll error kept"
    );
    assert!(stored.polled_at.is_some(), "poll time kept");

    assert_eq!(
        downloads::delete_download_clients(&pool, &[id, 9999])
            .await
            .unwrap(),
        1,
        "deleted"
    );
    assert!(
        downloads::download_clients(&pool).await.unwrap().is_empty(),
        "none left"
    );
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn polls_insert_update_and_mark_gone(pool: PgPool) {
    let client = downloads::insert_download_client(&pool, &definition("Transmission"))
        .await
        .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    let matched = MatchUpdate {
        title: "Droned.S01E01E02".to_owned(),
        series_id: Some(series_id),
        episode_ids: vec![episodes[1], episodes[0]],
        ambiguous: false,
    };
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        &[
            update("AAA", "Droned.S01E01E02", Some(matched)),
            update("BBB", "Something.Else", None),
        ],
    )
    .await
    .unwrap();
    let queue = downloads::queue_downloads(&pool).await.unwrap();
    assert_eq!(queue.len(), 2, "{queue:?}");
    let first = queue
        .iter()
        .find(|row| row.view.download_id == "AAA")
        .unwrap();
    assert_eq!(first.series_id, Some(series_id), "matched series");
    assert_eq!(
        first.episode_ids,
        vec![episodes[1], episodes[0]],
        "release order kept"
    );
    assert_eq!(
        first.download_client_name, "Transmission",
        "client name joined"
    );

    // The next poll changes A's progress without a new match, and B is gone.
    let mut next = update("AAA", "Droned.S01E01E02", None);
    next.view.remaining_size = 0;
    next.view.client_status = "completed".to_owned();
    next.state = "importBlocked".to_owned();
    next.status = "warning".to_owned();
    next.status_messages = vec![StatusMessage {
        title: "Droned.S01E01E02".to_owned(),
        messages: vec!["Needs review".to_owned()],
    }];
    downloads::apply_poll(&pool, client, "torrent", &[next.clone()])
        .await
        .unwrap();
    let queue = downloads::queue_downloads(&pool).await.unwrap();
    assert_eq!(queue.len(), 1, "B left the queue: {queue:?}");
    assert_eq!(queue[0].view, next.view, "client view replaced");
    assert_eq!(queue[0].state, "importBlocked", "state written");
    assert_eq!(
        queue[0].status_messages, next.status_messages,
        "messages written"
    );
    assert_eq!(
        queue[0].episode_ids.len(),
        2,
        "match kept when not replaced"
    );
    let rows = downloads::tracked_downloads_of_client(&pool, client)
        .await
        .unwrap();
    let gone = rows
        .iter()
        .find(|row| row.view.download_id == "BBB")
        .unwrap();
    assert!(gone.gone_at.is_some(), "B kept, marked gone");

    // B comes back; A is ignored and leaves the queue.
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        &[next, update("BBB", "Something.Else", None)],
    )
    .await
    .unwrap();
    let a = rows
        .iter()
        .find(|row| row.view.download_id == "AAA")
        .unwrap()
        .id;
    assert!(
        downloads::set_tracked_state(&pool, a, "ignored")
            .await
            .unwrap(),
        "ignored"
    );
    let queue = downloads::queue_downloads(&pool).await.unwrap();
    let ids: Vec<&str> = queue
        .iter()
        .map(|row| row.view.download_id.as_str())
        .collect();
    assert_eq!(ids, ["BBB"], "B back, A ignored");
    assert!(queue[0].gone_at.is_none(), "B no longer gone");

    // Deleting an episode drops it from the match; deleting the series clears it.
    library::delete_series(&pool, series_id).await.unwrap();
    let row = downloads::tracked_download(&pool, a)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.series_id, None, "series gone");
    assert!(row.episode_ids.is_empty(), "episodes gone");
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn deleting_a_client_deletes_its_tracked_downloads(pool: PgPool) {
    let client = downloads::insert_download_client(&pool, &definition("Transmission"))
        .await
        .unwrap();
    downloads::apply_poll(&pool, client, "torrent", &[update("AAA", "A", None)])
        .await
        .unwrap();
    downloads::delete_download_clients(&pool, &[client])
        .await
        .unwrap();
    assert!(
        downloads::queue_downloads(&pool).await.unwrap().is_empty(),
        "cascade"
    );
}

#[sqlx::test(migrator = "sonarr_db::MIGRATOR")]
async fn scheduled_tasks_run_once_per_interval(pool: PgPool) {
    commands::ensure_scheduled_task(&pool, "RefreshMonitoredDownloads", 1)
        .await
        .unwrap();
    commands::ensure_scheduled_task(&pool, "MessagingCleanup", 5)
        .await
        .unwrap();
    let mut due = commands::claim_due_tasks(&pool).await.unwrap();
    due.sort();
    assert_eq!(
        due,
        ["MessagingCleanup", "RefreshMonitoredDownloads"],
        "never run: due"
    );
    assert!(
        commands::claim_due_tasks(&pool).await.unwrap().is_empty(),
        "claimed: not due again"
    );

    // A minute later only the one-minute task is due.
    sqlx::query!("UPDATE scheduled_tasks SET last_start = last_start - interval '61 seconds'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        commands::claim_due_tasks(&pool).await.unwrap(),
        ["RefreshMonitoredDownloads"],
        "interval respected"
    );

    // Completing the command records the run on its task.
    let new = NewCommand {
        name: "RefreshMonitoredDownloads".to_owned(),
        body: json!({}),
        priority: Priority::Low,
        trigger: Trigger::Scheduled,
        flags: CommandFlags::default(),
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    };
    commands::push(&pool, &new).await.unwrap();
    let owner = Uuid::new_v4();
    let command = commands::claim(&pool, owner, Duration::from_secs(60))
        .await
        .unwrap()
        .unwrap();
    let finished = commands::finish(
        &pool,
        command.id,
        owner,
        &Outcome::Completed { message: None },
    )
    .await
    .unwrap();
    assert!(finished, "finished");
    let tasks = commands::scheduled_tasks(&pool).await.unwrap();
    let task = tasks
        .iter()
        .find(|task| task.name == "RefreshMonitoredDownloads")
        .unwrap();
    assert!(
        task.last_execution.is_some(),
        "completion recorded: {task:?}"
    );
    let other = tasks
        .iter()
        .find(|task| task.name == "MessagingCleanup")
        .unwrap();
    assert!(
        other.last_execution.is_none(),
        "other task untouched: {other:?}"
    );
}
