//! Download clients, tracked downloads and scheduled tasks against a real
//! PostgreSQL 19 (one fresh database per test).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::time::Duration;

use denkeeper_db::SaveProviderError;
use denkeeper_db::commands::{self, CommandFlags, NewCommand, Outcome, Priority, Trigger};
use denkeeper_db::downloads::{
    self, ClientView, DownloadClientDefinition, MatchUpdate, StatusMessage, TrackedDownload,
    TrackedState, TrackedUpdate,
};
use denkeeper_db::library::{self, MetadataProvider, NewEpisode, NewSeries, SeriesType};
use serde_json::Map;
use serde_json::json;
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

/// The database's clock now, as a poll reads it before listing its
/// client.
async fn listed(pool: &PgPool) -> chrono::DateTime<chrono::Utc> {
    downloads::database_now(pool).await.unwrap()
}

/// The tracked download `id` as it stands, as an import reads it.
async fn read(pool: &PgPool, id: i32) -> TrackedDownload {
    downloads::tracked_download(pool, id)
        .await
        .unwrap()
        .unwrap()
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
        state: TrackedState::Downloading,
        status: "ok".to_owned(),
        status_messages: Vec::new(),
        matched,
        on_hold: false,
        read_state: None,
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn download_clients_round_trip_with_unique_names_and_real_tags(pool: PgPool) {
    let id = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let stored = downloads::download_client(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.definition, definition("Transmission"), "round trip");

    let duplicate = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("TRANSMISSION"),
        None,
    )
    .await;
    assert!(
        matches!(duplicate, Err(SaveProviderError::NameTaken(_))),
        "names are unique ignoring case: {duplicate:?}"
    );

    let mut tagged = definition("Transmission");
    tagged.tags = vec![99];
    let missing = downloads::update_download_client(
        &mut pool.acquire().await.unwrap(),
        denkeeper_profiles::Library::Series,
        id,
        &tagged,
        &[],
    )
    .await;
    assert!(
        matches!(missing, Err(SaveProviderError::MissingTags(ref tags)) if tags == &[99]),
        "{missing:?}"
    );
    let tag = sqlx::query_scalar!("INSERT INTO tags (label) VALUES ('hd') RETURNING id")
        .fetch_one(&pool)
        .await
        .unwrap();
    tagged.tags = vec![tag];
    tagged.priority = 5;
    assert!(
        downloads::update_download_client(
            &mut pool.acquire().await.unwrap(),
            denkeeper_profiles::Library::Series,
            id,
            &tagged,
            &[]
        )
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
        !downloads::update_download_client(
            &mut pool.acquire().await.unwrap(),
            denkeeper_profiles::Library::Series,
            9999,
            &tagged,
            &[]
        )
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
        downloads::delete_download_clients(&pool, denkeeper_profiles::Library::Series, &[id, 9999])
            .await
            .unwrap(),
        1,
        "deleted"
    );
    assert!(
        downloads::download_clients(&pool, denkeeper_profiles::Library::Series)
            .await
            .unwrap()
            .is_empty(),
        "none left"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn polls_insert_update_and_mark_gone(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    let matched = MatchUpdate {
        title: "Droned.S01E01E02".to_owned(),
        series_id: Some(series_id),
        episode_ids: vec![episodes[1], episodes[0]],
        movie_id: None,
        artist_id: None,
        album_ids: Vec::new(),
        ambiguous: false,
        grabbed: None,
    };
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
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
    next.read_state = Some(TrackedState::Downloading);
    next.state = TrackedState::ImportBlocked;
    next.status = "warning".to_owned();
    next.status_messages = vec![StatusMessage {
        title: "Droned.S01E01E02".to_owned(),
        messages: vec!["Needs review".to_owned()],
    }];
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[next.clone()],
    )
    .await
    .unwrap();
    let queue = downloads::queue_downloads(&pool).await.unwrap();
    assert_eq!(queue.len(), 1, "B left the queue: {queue:?}");
    assert_eq!(queue[0].view, next.view, "client view replaced");
    assert_eq!(queue[0].state, TrackedState::ImportBlocked, "state written");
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
    // D181: a poll reads B again only when the client has it again; the
    // steps after it read their state's rows still in the client.
    let polled = |present: &'static [&'static str]| {
        let pool = pool.clone();
        async move {
            let present: Vec<String> = present.iter().map(|id| (*id).to_owned()).collect();
            downloads::tracked_downloads_for_poll(&pool, client, &present)
                .await
                .unwrap()
                .into_iter()
                .map(|row| row.view.download_id)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(polled(&["AAA"]).await, ["AAA"]);
    assert_eq!(polled(&["AAA", "BBB"]).await, ["AAA", "BBB"]);
    let blocked = downloads::tracked_downloads_in_state(&pool, client, TrackedState::ImportBlocked)
        .await
        .unwrap();
    assert_eq!(blocked.len(), 1);
    assert_eq!(blocked[0].view.download_id, "AAA");
    assert_eq!(
        downloads::delete_gone_tracked_downloads(
            &pool,
            chrono::Utc::now() - chrono::TimeDelta::days(30)
        )
        .await
        .unwrap(),
        0,
        "gone just now: kept"
    );

    // B comes back; A is ignored and leaves the queue.
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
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
        downloads::set_tracked_state(&pool, a, TrackedState::Ignored)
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

    // Gone long ago: forgotten.
    sqlx::query("UPDATE tracked_downloads SET gone_at = now() - interval '31 days' WHERE id = $1")
        .bind(a)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        downloads::delete_gone_tracked_downloads(
            &pool,
            chrono::Utc::now() - chrono::TimeDelta::days(30)
        )
        .await
        .unwrap(),
        1
    );
    assert!(
        downloads::tracked_download(&pool, a)
            .await
            .unwrap()
            .is_none(),
        "a download gone past the cutoff is forgotten"
    );
}

/// A poll writes a row's state only from the state it read: a user's
/// action committed between the poll's read and its write (the queue's
/// ignore, a manual import) stands, and the client's view is still
/// written.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_poll_doesnt_undo_a_state_changed_since_its_read(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[update("AAA", "A", None)],
    )
    .await
    .unwrap();
    let id: i32 = sqlx::query_scalar("SELECT id FROM tracked_downloads WHERE download_id = 'AAA'")
        .fetch_one(&pool)
        .await
        .unwrap();

    // The poll read it downloading and found it finished; the user ignored
    // it meanwhile.
    let mut finished = update("AAA", "A", None);
    finished.read_state = Some(TrackedState::Downloading);
    finished.view.remaining_size = 0;
    finished.view.client_status = "completed".to_owned();
    finished.state = TrackedState::ImportPending;
    assert!(
        downloads::set_tracked_state(&pool, id, TrackedState::Ignored)
            .await
            .unwrap(),
        "ignored by the user"
    );
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&finished),
    )
    .await
    .unwrap();
    let row = downloads::tracked_download(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(row.state, TrackedState::Ignored, "the user's action stands");
    assert_eq!(
        row.view.client_status, "completed",
        "the client's view is written"
    );

    // Read in the state it is in, the poll's state is written.
    finished.read_state = Some(TrackedState::Ignored);
    finished.state = TrackedState::Ignored;
    finished.status = "warning".to_owned();
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&finished),
    )
    .await
    .unwrap();
    let row = downloads::tracked_download(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.state.as_str(), row.status.as_str()),
        ("ignored", "warning"),
        "written from the state read"
    );

    // A row the poll didn't know (a grab tracked it since) keeps its state.
    sqlx::query("UPDATE tracked_downloads SET state = 'downloading' WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await
        .unwrap();
    let mut unknown = update("AAA", "A", None);
    unknown.state = TrackedState::ImportBlocked;
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&unknown),
    )
    .await
    .unwrap();
    let row = downloads::tracked_download(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        row.state,
        TrackedState::Downloading,
        "not read, not overwritten"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_poll_that_changes_nothing_writes_nothing(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let version = || async {
        sqlx::query_scalar::<_, String>(
            "SELECT xmin::text FROM tracked_downloads WHERE download_id = 'AAA'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let seeding = update("AAA", "Seeding.Show.S01E01", None);
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&seeding),
    )
    .await
    .unwrap();
    let written = version().await;
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&seeding),
    )
    .await
    .unwrap();
    assert_eq!(
        version().await,
        written,
        "the same again: no new row version"
    );

    let mut progressed = seeding;
    progressed.view.seed_ratio = Some(1.5);
    downloads::apply_poll(&pool, client, "torrent", listed(&pool).await, &[progressed])
        .await
        .unwrap();
    assert_ne!(version().await, written, "a change is written");
}

/// A new match on a row the client's view leaves as it was is still
/// written, with a grab's time and indexer read back from the history;
/// a later grab's don't replace them.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_new_match_is_written_without_a_change_in_the_client(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    let unmatched = update("AAA", "Droned.S01E01", None);
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&unmatched),
    )
    .await
    .unwrap();
    let grabbed_at = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap();
    let matched = MatchUpdate {
        title: "Droned.S01E01".to_owned(),
        series_id: Some(series_id),
        episode_ids: vec![episodes[0]],
        movie_id: None,
        artist_id: None,
        album_ids: Vec::new(),
        ambiguous: true,
        grabbed: Some(downloads::GrabbedFrom {
            added: grabbed_at,
            indexer: Some("Indexer".to_owned()),
            version: None,
        }),
    };
    let again = update("AAA", "Droned.S01E01", Some(matched.clone()));
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&again),
    )
    .await
    .unwrap();
    let row = downloads::tracked_downloads_of_client(&pool, client)
        .await
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(
        (
            row.series_id,
            row.episode_ids.clone(),
            row.matched_title.as_deref(),
            row.match_ambiguous
        ),
        (
            Some(series_id),
            vec![episodes[0]],
            Some("Droned.S01E01"),
            true
        ),
        "the match written: {row:?}"
    );
    assert_eq!(
        (row.added, row.indexer.as_deref()),
        (Some(grabbed_at), Some("Indexer")),
        "the grab's time and indexer"
    );

    let later = MatchUpdate {
        grabbed: Some(downloads::GrabbedFrom {
            added: grabbed_at + chrono::TimeDelta::days(1),
            indexer: Some("Other".to_owned()),
            version: None,
        }),
        ..matched
    };
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[update("AAA", "Droned.S01E01", Some(later))],
    )
    .await
    .unwrap();
    let row = downloads::tracked_download(&pool, row.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.added, row.indexer.as_deref()),
        (Some(grabbed_at), Some("Indexer")),
        "a grab's own stay"
    );
}

/// Records a show's grab of `download_id` holding `episode_ids`, as a
/// grab's own transaction does.
async fn grab_episodes(
    pool: &PgPool,
    client: i32,
    download_id: &str,
    series_id: i32,
    episode_ids: Vec<i32>,
) -> i32 {
    let mut transaction = pool.begin().await.unwrap();
    let id = downloads::record_grab(
        &mut transaction,
        &downloads::Grab {
            download_client_id: client,
            download_id: download_id.to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Torrent,
            title: "Droned.S01E01".to_owned(),
            indexer: "Shows".to_owned(),
            series_id,
            episode_ids,
            ambiguous: false,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    id
}

/// A grab recorded after a poll began listing its client isn't in the
/// listing; that poll doesn't mark it gone, the next one (whose listing
/// would hold it) does if the client doesn't have it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_grab_made_while_a_poll_lists_the_client_isnt_marked_gone(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    // Tracked before the poll: gone when the client doesn't list it.
    let before = grab_episodes(&pool, client, "OLD", series_id, vec![episodes[1]]).await;
    // The poll lists the client, then a grab is recorded.
    let listed_at = listed(&pool).await;
    let grabbed = grab_episodes(&pool, client, "NEW", series_id, vec![episodes[0]]).await;
    downloads::apply_poll(&pool, client, "torrent", listed_at, &[])
        .await
        .unwrap();
    let gone = |id: i32| {
        let pool = pool.clone();
        async move {
            downloads::tracked_download(&pool, id)
                .await
                .unwrap()
                .unwrap()
                .gone_at
                .is_some()
        }
    };
    assert!(gone(before).await, "tracked before the listing: gone");
    assert!(
        !gone(grabbed).await,
        "grabbed after the listing: still tracked"
    );

    // The next poll's listing came after the grab.
    downloads::apply_poll(&pool, client, "torrent", listed(&pool).await, &[])
        .await
        .unwrap();
    assert!(gone(grabbed).await, "missing from a later listing: gone");
}

/// A poll that read a download before its grab was recorded, and matched
/// it by its title, leaves the grab's series and episodes as the grab
/// wrote them (D14).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_grabs_links_survive_a_poll_that_read_the_download_before_it(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    // The poll lists the client and finds the download untracked, so it
    // matches its title (to the second episode, say)...
    let listed_at = listed(&pool).await;
    let by_title = MatchUpdate {
        title: "Droned.S01E01".to_owned(),
        series_id: Some(series_id),
        episode_ids: vec![episodes[1]],
        movie_id: None,
        artist_id: None,
        album_ids: Vec::new(),
        ambiguous: true,
        grabbed: None,
    };
    // ...while the grab, naming the first episode, commits.
    let id = grab_episodes(&pool, client, "AAA", series_id, vec![episodes[0]]).await;
    let mut polled = update("AAA", "Droned.S01E01", Some(by_title));
    polled.view.remaining_size = 50;
    downloads::apply_poll(&pool, client, "torrent", listed_at, &[polled])
        .await
        .unwrap();
    let row = downloads::tracked_download(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (row.series_id, row.episode_ids.clone(), row.match_ambiguous),
        (Some(series_id), vec![episodes[0]], false),
        "the grab's links: {row:?}"
    );
    assert!(row.added.is_some(), "still the grab's row: {row:?}");
    assert_eq!(row.view.remaining_size, 50, "the client's view written");
    assert_eq!(row.gone_at, None, "listed: not gone");
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn deleting_a_client_deletes_its_tracked_downloads(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[update("AAA", "A", None)],
    )
    .await
    .unwrap();
    downloads::delete_download_clients(&pool, denkeeper_profiles::Library::Series, &[client])
        .await
        .unwrap();
    assert!(
        downloads::queue_downloads(&pool).await.unwrap().is_empty(),
        "cascade"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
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
        command.attempts,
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

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn cleanup_reads_what_became_of_each_download(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[
            update("AAA", "Droned.S01E01E02", None),
            update("BBB", "Something.Else", None),
        ],
    )
    .await
    .unwrap();
    sqlx::query(
        "UPDATE tracked_downloads SET series_id = $1, state = 'imported' WHERE download_id = 'AAA'",
    )
    .bind(series_id)
    .execute(&pool)
    .await
    .unwrap();
    let mut files = Vec::new();
    for (episode, name) in episodes.iter().zip(["S01E01.mkv", "S01E02.mkv"]) {
        let mut connection = pool.acquire().await.unwrap();
        let file = library::insert_episode_file(
            &mut connection,
            &library::NewEpisodeFile {
                series_id,
                relative_path: name.to_owned(),
                size: 10,
                scene_name: None,
                release_group: None,
                quality: json!({"quality": {"id": 3}, "revision": {"version": 1, "real": 0}}),
            },
            &[library::Coverage {
                episode_id: *episode,
                part: 0,
            }],
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO download_files (tracked_download_id, relative_path, size, state, episode_file_id)
             SELECT id, $1, 10, 'imported', $2 FROM tracked_downloads WHERE download_id = 'AAA'",
        )
        .bind(name)
        .bind(file)
        .execute(&pool)
        .await
        .unwrap();
        files.push(file);
    }
    let outcome = |id: &str| {
        let pool = pool.clone();
        let id = id.to_owned();
        async move {
            downloads::download_outcomes(&pool, client)
                .await
                .unwrap()
                .into_iter()
                .find(|outcome| outcome.download_id == id)
        }
    };
    let both = outcome("AAA").await.unwrap();
    assert_eq!(
        (both.imported, both.in_library, both.has_item),
        (2, 2, true)
    );
    let nothing = outcome("BBB").await.unwrap();
    assert_eq!(
        (nothing.state.as_str(), nothing.imported, nothing.has_item),
        ("downloading", 0, false)
    );
    // A row rebuilt without its files' records (its client deleted and
    // added again) whose import the history shows: imported, and its
    // files taken for still in the library, never "never imported" (I2).
    sqlx::query("UPDATE tracked_downloads SET state = 'imported' WHERE download_id = 'BBB'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT INTO history (series_id, episode_id, event_type, quality_id, source_title, download_id)
         VALUES ($1, $2, 'downloadFolderImported', 3, 'Something.Else', 'BBB')",
    )
    .bind(series_id)
    .bind(episodes[0])
    .execute(&pool)
    .await
    .unwrap();
    let remembered = outcome("BBB").await.unwrap();
    assert_eq!(
        (remembered.imported, remembered.in_library),
        (1, 1),
        "the history's import counts"
    );

    let mut paths = downloads::library_file_paths(&pool).await.unwrap();
    paths.sort();
    assert_eq!(paths, ["/tv/Droned/S01E01.mkv", "/tv/Droned/S01E02.mkv"]);

    // An upgrade replaces one file: one still in the library.
    sqlx::query("DELETE FROM episode_files WHERE id = $1")
        .bind(files[0])
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(outcome("AAA").await.unwrap().in_library, 1);
    // Deleting the series clears the rest and the series.
    sqlx::query("DELETE FROM series WHERE id = $1")
        .bind(series_id)
        .execute(&pool)
        .await
        .unwrap();
    let gone = outcome("AAA").await.unwrap();
    assert_eq!(
        (gone.imported, gone.in_library, gone.has_item),
        (2, 0, false)
    );

    // A download the client no longer lists isn't read.
    sqlx::query("UPDATE tracked_downloads SET gone_at = now() WHERE download_id = 'BBB'")
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        outcome("BBB").await.is_none(),
        "a download gone from the client has no outcome"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_movie_grab_is_tracked_outside_the_shows_queue(pool: PgPool) {
    let movie_id: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'The Movie', 'movie', 'movie', 'the-movie-603', '/movies/The Movie', 1)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let mut transaction = pool.begin().await.unwrap();
    let id = downloads::record_movie_grab(
        &mut transaction,
        &downloads::MovieGrab {
            download_client_id: client,
            download_id: "MOVIEHASH".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Torrent,
            title: "The.Movie.2020.1080p.BluRay.x264-GRP".to_owned(),
            indexer: "Films".to_owned(),
            movie_id,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    let (stored_movie, series, state): (Option<i32>, Option<i32>, String) =
        sqlx::query_as("SELECT movie_id, series_id, state FROM tracked_downloads WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(
        (stored_movie, series, state.as_str()),
        (Some(movie_id), None, "downloading")
    );
    assert!(
        downloads::queue_downloads(&pool).await.unwrap().is_empty(),
        "the shows' queue lists the shows' clients only"
    );
    assert!(
        downloads::tracked_download_by_download_id(
            &pool,
            denkeeper_profiles::Library::Series,
            "MOVIEHASH"
        )
        .await
        .unwrap()
        .is_none(),
        "a movie's grab is not found among the shows' downloads"
    );
    let found = downloads::tracked_download_by_download_id(
        &pool,
        denkeeper_profiles::Library::Movies,
        "MOVIEHASH",
    )
    .await
    .unwrap();
    assert_eq!(
        found.map(|tracked| tracked.id),
        Some(id),
        "the movie clients' own"
    );
    let (series_id, _) = series_with_episodes(&pool).await;
    let both = sqlx::query("UPDATE tracked_downloads SET series_id = $2 WHERE id = $1")
        .bind(id)
        .bind(series_id)
        .execute(&pool)
        .await;
    assert!(both.is_err(), "a download is a show's or a movie's");
    sqlx::query("DELETE FROM movies WHERE id = $1")
        .bind(movie_id)
        .execute(&pool)
        .await
        .unwrap();
    let after: Option<i32> =
        sqlx::query_scalar("SELECT movie_id FROM tracked_downloads WHERE id = $1")
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(after, None, "a deleted movie leaves its download unmatched");
}

/// Music is the third library (D177): a client's copy for each joins
/// one link group, and each library lists only its own copy.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_link_group_holds_one_copy_per_library(pool: PgPool) {
    use denkeeper_profiles::Library;
    let shows = downloads::insert_download_client(
        &pool,
        Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let link = downloads::download_clients(&pool, Library::Series)
        .await
        .unwrap()[0]
        .link_id;
    let mut ids = vec![shows];
    for library in [Library::Movies, Library::Music] {
        ids.push(
            downloads::insert_download_client(
                &pool,
                library,
                &definition("Transmission"),
                Some(link),
            )
            .await
            .unwrap(),
        );
    }
    for (library, id) in [Library::Series, Library::Movies, Library::Music]
        .into_iter()
        .zip(&ids)
    {
        let rows = downloads::download_clients(&pool, library).await.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.id, row.link_id))
                .collect::<Vec<_>>(),
            [(*id, link)],
            "{library:?}"
        );
    }
    assert!(
        downloads::insert_download_client(
            &pool,
            Library::Music,
            &definition("Transmission"),
            Some(link),
        )
        .await
        .is_err(),
        "one copy per library in a group"
    );
}

/// D130: a save keeps the linked copies in step only on the shared
/// settings the saved copy has; one it lacks (a row stored before the
/// setting existed, saved in bulk from what is stored) stays on the other
/// copies.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_save_leaves_a_shared_setting_it_lacks_on_the_linked_copy(pool: PgPool) {
    use denkeeper_profiles::Library;
    let shows = downloads::insert_download_client(
        &pool,
        Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let link = downloads::download_clients(&pool, Library::Series)
        .await
        .unwrap()[0]
        .link_id;
    let mut movie = definition("Transmission");
    movie
        .settings
        .insert("password".to_owned(), json!("secret"));
    movie
        .settings
        .insert("movieCategory".to_owned(), json!("radarr"));
    let movies = downloads::insert_download_client(&pool, Library::Movies, &movie, Some(link))
        .await
        .unwrap();

    let mut edited = definition("Transmission");
    edited.settings.insert("host".to_owned(), json!("seedbox"));
    assert!(
        downloads::update_download_client(
            &mut pool.acquire().await.unwrap(),
            Library::Series,
            shows,
            &edited,
            &["host", "password"],
        )
        .await
        .unwrap(),
        "updated"
    );
    let stored = downloads::download_client(&pool, movies)
        .await
        .unwrap()
        .unwrap()
        .definition
        .settings;
    assert_eq!(stored.get("host"), Some(&json!("seedbox")), "{stored:?}");
    assert_eq!(stored.get("password"), Some(&json!("secret")), "{stored:?}");
    assert_eq!(
        stored.get("movieCategory"),
        Some(&json!("radarr")),
        "{stored:?}"
    );
}

/// D192: the stall clock counts only time a download could move. Letting
/// a held download go, a gone one coming back (by a poll or a new grab)
/// and a restart all start it over; a grab in another library's history
/// doesn't make a download this client's to fail.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_stall_clock_counts_only_what_could_move(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let stand_still = || async {
        sqlx::query("UPDATE tracked_downloads SET progress_at = now() - interval '2 hours'")
            .execute(&pool)
            .await
            .unwrap();
    };
    let restarted = || async {
        sqlx::query_scalar::<_, bool>(
            "SELECT progress_at > now() - interval '1 minute' FROM tracked_downloads
             WHERE download_id = 'AAA'",
        )
        .fetch_one(&pool)
        .await
        .unwrap()
    };
    let mut held = update("AAA", "Droned.S01E01", None);
    held.on_hold = true;
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&held),
    )
    .await
    .unwrap();
    stand_still().await;
    let mut let_go = held;
    let_go.on_hold = false;
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&let_go),
    )
    .await
    .unwrap();
    assert!(restarted().await, "let go by the client");

    stand_still().await;
    downloads::apply_poll(&pool, client, "torrent", listed(&pool).await, &[])
        .await
        .unwrap();
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&let_go),
    )
    .await
    .unwrap();
    assert!(restarted().await, "back after a poll without it");

    stand_still().await;
    downloads::apply_poll(&pool, client, "torrent", listed(&pool).await, &[])
        .await
        .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    let mut transaction = pool.begin().await.unwrap();
    downloads::record_grab(
        &mut transaction,
        &downloads::Grab {
            download_client_id: client,
            download_id: "AAA".to_owned(),
            protocol: denkeeper_profiles::DownloadProtocol::Torrent,
            title: "Droned.S01E01".to_owned(),
            indexer: "Shows".to_owned(),
            series_id,
            episode_ids: vec![episodes[0]],
            ambiguous: false,
        },
    )
    .await
    .unwrap();
    transaction.commit().await.unwrap();
    assert!(restarted().await, "grabbed again while gone");

    stand_still().await;
    assert_eq!(
        downloads::restart_stall_clocks(&pool, client)
            .await
            .unwrap(),
        1
    );
    assert!(restarted().await, "the first poll after a pause");

    // Grabbed by the movies only: not the shows' client's to fail.
    let movie_id: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'The Movie', 'movie', 'movie', 'the-movie-603', '/movies/The Movie', 1)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO movie_history (movie_id, event_type, quality_id, source_title, download_id)
         VALUES ($1, 'grabbed', (SELECT min(quality) FROM movie_quality_definitions),
                 'Droned.S01E01', 'AAA')",
    )
    .bind(movie_id)
    .execute(&pool)
    .await
    .unwrap();
    // The movies' client tracks the same download: its grab is theirs.
    let movie_client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &definition("Transmission Movies"),
        None,
    )
    .await
    .unwrap();
    downloads::apply_poll(
        &pool,
        movie_client,
        "torrent",
        listed(&pool).await,
        std::slice::from_ref(&let_go),
    )
    .await
    .unwrap();
    stand_still().await;
    assert!(
        downloads::mark_stalled_downloads(&pool, 60, "stalled", &[client])
            .await
            .unwrap()
            .is_empty(),
        "another library's grab, and a client this poll didn't read"
    );
    sqlx::query("UPDATE download_clients SET enable = false WHERE id = $1")
        .bind(movie_client)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        downloads::mark_stalled_downloads(&pool, 60, "stalled", &[movie_client])
            .await
            .unwrap()
            .is_empty(),
        "a disabled client"
    );
    sqlx::query("UPDATE download_clients SET enable = true WHERE id = $1")
        .bind(movie_client)
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        downloads::mark_stalled_downloads(&pool, 60, "stalled", &[client, movie_client])
            .await
            .unwrap(),
        [(movie_client, "movies".to_owned())],
        "only the movies' copy"
    );
}

/// A grab of a download already tracked starts it over, gone or still in
/// the client: what an earlier grab's import settled (D8), the client's
/// imported mark (D201) and the blocked notice no longer hold, so its
/// files are imported again.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_grab_again_starts_the_download_over(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let (series_id, episodes) = series_with_episodes(&pool).await;
    let grab = downloads::Grab {
        download_client_id: client,
        download_id: "AAA".to_owned(),
        protocol: denkeeper_profiles::DownloadProtocol::Torrent,
        title: "Droned.S01E01".to_owned(),
        indexer: "Shows".to_owned(),
        series_id,
        episode_ids: vec![episodes[0]],
        ambiguous: false,
    };
    let record = |grab: downloads::Grab| {
        let pool = pool.clone();
        async move {
            let mut transaction = pool.begin().await.unwrap();
            let id = downloads::record_grab(&mut transaction, &grab)
                .await
                .unwrap();
            transaction.commit().await.unwrap();
            id
        }
    };
    // Imported and done with: marked in the client, announced, its file
    // settled, its clock long stopped.
    let finish = |id: i32, gone: bool| {
        let pool = pool.clone();
        async move {
            sqlx::query(
                r#"UPDATE tracked_downloads
                   SET state = 'imported', status = 'warning',
                       status_messages = '[{"title": "Droned.S01E01", "messages": ["late"]}]',
                       client_marked_imported = true, manual_interaction_notified = true,
                       progress_at = now() - interval '2 hours',
                       gone_at = CASE WHEN $2 THEN now() END
                   WHERE id = $1"#,
            )
            .bind(id)
            .bind(gone)
            .execute(&pool)
            .await
            .unwrap();
            sqlx::query(
                "INSERT INTO download_files (tracked_download_id, relative_path, size, state)
                 VALUES ($1, 'Droned.S01E01.mkv', 10, 'imported')",
            )
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
        }
    };
    let row = |id: i32| {
        let pool = pool.clone();
        async move {
            sqlx::query_as::<_, (String, String, String, bool, bool, bool, bool)>(
                "SELECT state, status, status_messages::text, client_marked_imported,
                        manual_interaction_notified, progress_at > now() - interval '1 minute',
                        gone_at IS NULL
                 FROM tracked_downloads WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap()
        }
    };
    let fresh = (
        "downloading".to_owned(),
        "ok".to_owned(),
        "[]".to_owned(),
        false,
        false,
        true,
        true,
    );

    let id = record(grab.clone()).await;
    assert_eq!(row(id).await, fresh, "a new grab");
    for gone in [false, true] {
        finish(id, gone).await;
        let again = downloads::Grab {
            episode_ids: vec![episodes[1]],
            ..grab.clone()
        };
        assert_eq!(record(again).await, id, "the same download's row");
        assert_eq!(
            row(id).await,
            fresh,
            "grabbed again (gone from the client: {gone}): started over"
        );
        let files = downloads::download_files(&pool, id).await.unwrap();
        assert!(
            files.is_empty(),
            "an earlier import's outcomes no longer count (gone: {gone}): {files:?}"
        );
        let tracked = downloads::tracked_download(&pool, id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            tracked.episode_ids,
            [episodes[1]],
            "the new grab's episodes (gone: {gone})"
        );
    }

    // A movie grab of a download it had starts over the same way.
    let movie_id: i32 = sqlx::query_scalar(
        "INSERT INTO movies (tmdb_id, title, sort_title, clean_title, title_slug, path,
                             quality_profile_id)
         VALUES (603, 'The Movie', 'movie', 'movie', 'the-movie-603', '/movies/The Movie', 1)
         RETURNING id",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    let movie_client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Movies,
        &definition("Transmission Movies"),
        None,
    )
    .await
    .unwrap();
    let movie_grab = downloads::MovieGrab {
        download_client_id: movie_client,
        download_id: "MOVIEHASH".to_owned(),
        protocol: denkeeper_profiles::DownloadProtocol::Torrent,
        title: "The.Movie.2020.1080p.BluRay.x264-GRP".to_owned(),
        indexer: "Films".to_owned(),
        movie_id,
    };
    let record_movie = || {
        let pool = pool.clone();
        let movie_grab = movie_grab.clone();
        async move {
            let mut transaction = pool.begin().await.unwrap();
            let id = downloads::record_movie_grab(&mut transaction, &movie_grab)
                .await
                .unwrap();
            transaction.commit().await.unwrap();
            id
        }
    };
    let movie_row = record_movie().await;
    finish(movie_row, false).await;
    assert_eq!(record_movie().await, movie_row, "the same download's row");
    assert_eq!(row(movie_row).await, fresh, "the movie's grab started over");
    let files = downloads::download_files(&pool, movie_row).await.unwrap();
    assert!(
        files.is_empty(),
        "the movie's earlier outcomes no longer count: {files:?}"
    );
}

/// A download waiting for removal (migration 138): out of the searches'
/// queue, in the API's listing; its later removal kept while it waits and
/// cleared, with its waiting time, once it leaves the state.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_download_waiting_for_removal_keeps_its_removal_while_it_waits(pool: PgPool) {
    use denkeeper_db::downloads::RemoveLater;
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    downloads::apply_poll(
        &pool,
        client,
        "torrent",
        listed(&pool).await,
        &[update("AAA", "Droned.S01E01.720p.HDTV", None)],
    )
    .await
    .unwrap();
    let id = downloads::queue_downloads(&pool).await.unwrap()[0].id;
    assert!(
        !downloads::set_remove_later(&pool, id, Some(RemoveLater::SeedGoal))
            .await
            .unwrap(),
        "only a waiting download takes a later removal"
    );

    let messages = [StatusMessage {
        title: "Droned.S01E01.720p.HDTV.mkv".to_owned(),
        messages: vec!["Not an upgrade for existing episode file(s)".to_owned()],
    }];
    assert!(
        downloads::set_awaiting_removal(&pool, &read(&pool, id).await, &messages)
            .await
            .unwrap(),
        "waits"
    );
    let waiting = downloads::awaiting_removal(&pool, id)
        .await
        .unwrap()
        .expect("it waits");
    assert_eq!(waiting.remove_later, None, "waits until the user acts");
    assert_eq!(waiting.status_messages, messages);
    assert_eq!(waiting.client_name, "Transmission");
    assert!(
        downloads::queue_downloads(&pool).await.unwrap().is_empty(),
        "the searches treat it as done"
    );
    let listed = downloads::queue_listing(&pool).await.unwrap();
    assert_eq!(listed.len(), 1, "the API's queue shows it");
    assert_eq!(listed[0].state, TrackedState::AwaitingRemoval);

    let at = chrono::DateTime::from_timestamp(2_000_000_000, 0).unwrap();
    assert!(
        downloads::set_remove_later(&pool, id, Some(RemoveLater::After(at)))
            .await
            .unwrap(),
        "set while it waits"
    );
    // Waiting again (an import anyway in dry run, say) keeps the choice
    // and the time it started waiting.
    assert!(
        downloads::set_awaiting_removal(&pool, &read(&pool, id).await, &messages)
            .await
            .unwrap(),
        "waits again"
    );
    let again = downloads::awaiting_removal(&pool, id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again.remove_later, Some(RemoveLater::After(at)));
    assert_eq!(again.since, waiting.since);
    let refused = sqlx::query("UPDATE tracked_downloads SET remove_after = NULL WHERE id = $1")
        .bind(id)
        .execute(&pool)
        .await;
    assert!(refused.is_err(), "a date removal needs its date");

    // Out of the state, its waiting columns go.
    assert!(
        downloads::set_import_outcome(
            &pool,
            &read(&pool, id).await,
            TrackedState::Imported,
            "ok",
            &[]
        )
        .await
        .unwrap(),
        "imported"
    );
    let cleared: (Option<String>, bool, bool) = sqlx::query_as(
        "SELECT remove_when, remove_after IS NULL, awaiting_since IS NULL
         FROM tracked_downloads WHERE id = $1",
    )
    .bind(id)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cleared, (None, true, true));
    assert_eq!(downloads::awaiting_removal(&pool, id).await.unwrap(), None);

    // The setting: a download that starts waiting goes on its seed goal.
    assert!(
        !downloads::remove_awaiting_on_seed_goal(&pool)
            .await
            .unwrap(),
        "off by default"
    );
    downloads::save_remove_awaiting_on_seed_goal(&pool, true)
        .await
        .unwrap();
    assert!(
        downloads::set_awaiting_removal(&pool, &read(&pool, id).await, &messages)
            .await
            .unwrap(),
        "waits on the seed goal"
    );
    assert_eq!(
        downloads::awaiting_removal(&pool, id)
            .await
            .unwrap()
            .unwrap()
            .remove_later,
        Some(RemoveLater::SeedGoal)
    );
}

/// An import's outcome is written only on the download as the import
/// read it: a queue action taken while it ran (ignored, marked failed,
/// removed from the client) stands.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_queue_action_during_an_import_stands(pool: PgPool) {
    let client = downloads::insert_download_client(
        &pool,
        denkeeper_profiles::Library::Series,
        &definition("Transmission"),
        None,
    )
    .await
    .unwrap();
    let mut updates = Vec::new();
    for download_id in ["IGNORED", "FAILED", "REMOVED", "LEFT"] {
        let mut pending = update(download_id, "Droned.S01E01", None);
        pending.state = TrackedState::ImportPending;
        updates.push(pending);
    }
    downloads::apply_poll(&pool, client, "torrent", listed(&pool).await, &updates)
        .await
        .unwrap();
    let rows = downloads::tracked_downloads_of_client(&pool, client)
        .await
        .unwrap();
    let id = |download_id: &str| {
        rows.iter()
            .find(|row| row.view.download_id == download_id)
            .unwrap()
            .id
    };
    // Each import reads its download, then the user acts on it.
    let ignored = read(&pool, id("IGNORED")).await;
    let failed = read(&pool, id("FAILED")).await;
    let removed = read(&pool, id("REMOVED")).await;
    let left = read(&pool, id("LEFT")).await;
    downloads::set_tracked_state(&pool, ignored.id, TrackedState::Ignored)
        .await
        .unwrap();
    downloads::set_tracked_state(&pool, failed.id, TrackedState::Failed)
        .await
        .unwrap();
    assert!(
        downloads::stop_tracking(&pool, removed.id).await.unwrap(),
        "removed from the queue"
    );

    // The imports finish.
    let messages = [StatusMessage {
        title: "Droned.S01E01.mkv".to_owned(),
        messages: vec!["Not an upgrade for existing episode file(s)".to_owned()],
    }];
    assert!(
        !downloads::set_import_outcome(&pool, &ignored, TrackedState::Imported, "ok", &[])
            .await
            .unwrap(),
        "an ignored download isn't marked imported"
    );
    assert!(
        !downloads::set_awaiting_removal(&pool, &failed, &messages)
            .await
            .unwrap(),
        "a download marked failed doesn't wait for removal"
    );
    assert!(
        !downloads::set_import_outcome(
            &pool,
            &removed,
            TrackedState::ImportBlocked,
            "warning",
            &[]
        )
        .await
        .unwrap(),
        "a removed download isn't blocked"
    );
    assert!(
        downloads::set_import_outcome(&pool, &left, TrackedState::Imported, "ok", &[])
            .await
            .unwrap(),
        "untouched: the outcome is written"
    );

    let state = |id: i32| {
        let pool = pool.clone();
        async move {
            let row = read(&pool, id).await;
            (row.state, row.gone_at.is_some())
        }
    };
    assert_eq!(
        state(ignored.id).await,
        (TrackedState::Ignored, false),
        "ignored stands"
    );
    assert_eq!(
        state(failed.id).await,
        (TrackedState::Failed, false),
        "failed stands"
    );
    assert_eq!(
        state(removed.id).await,
        (TrackedState::ImportPending, true),
        "the removal stands"
    );
    assert_eq!(
        state(left.id).await,
        (TrackedState::Imported, false),
        "the import's outcome"
    );
}

/// D216: a reflinked library file's source, recorded again at the same
/// path, replaced; numbers past `i64::MAX` read back as they were; the
/// paths forgotten go, the others stay.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn reflinked_sources_are_recorded_replaced_and_forgotten(pool: PgPool) {
    let source = |path: &str, ino: u64| downloads::ReflinkedSource {
        library_path: path.to_owned(),
        source_dev: u64::MAX - 1,
        source_ino: ino,
        source_size: 5,
        library_dev: u64::MAX - 2,
        library_ino: ino ^ 1,
    };
    let first = source("/tv/Show/Season 1/e01.mkv", 7);
    downloads::record_reflinked_source(&pool, &first)
        .await
        .unwrap();
    let replaced = source("/tv/Show/Season 1/e01.mkv", u64::MAX);
    downloads::record_reflinked_source(&pool, &replaced)
        .await
        .unwrap();
    let other = source("/tv/Show/Season 1/e02.mkv", 8);
    let mut transaction = pool.begin().await.unwrap();
    downloads::record_reflinked_source(&mut *transaction, &other)
        .await
        .unwrap();
    transaction.commit().await.unwrap();
    assert_eq!(
        downloads::reflinked_sources(&pool).await.unwrap(),
        [replaced.clone(), other.clone()],
        "one row per library path, the last recorded"
    );
    let forgotten = downloads::forget_reflinked_sources(
        &pool,
        &[replaced.library_path.clone(), "/tv/never.mkv".to_owned()],
    )
    .await
    .unwrap();
    assert_eq!(forgotten, 1, "only the recorded path");
    assert_eq!(
        downloads::forget_reflinked_sources(&pool, &[])
            .await
            .unwrap(),
        0,
        "nothing to forget"
    );
    assert_eq!(
        downloads::reflinked_sources(&pool).await.unwrap(),
        [other],
        "the other path stays"
    );
}
