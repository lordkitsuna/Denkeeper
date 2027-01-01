//! Command queue against a real PostgreSQL 19 (one fresh database per test).
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]
// Test code, which STYLE.md exempts from `expect` over `unwrap`; clippy's
// in-test allowance doesn't reach helper functions outside `#[test]`.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use denkeeper_db::commands::{
    self, CancelError, CommandFlags, NewCommand, Outcome, Priority, Pushed, Registry, Status,
    Trigger, Worker, WorkerOptions,
};
use serde_json::json;
use sqlx::PgPool;
use tokio::sync::oneshot;
use uuid::Uuid;

const LEASE: Duration = Duration::from_secs(60);

fn new(name: &str, body: serde_json::Value) -> NewCommand {
    NewCommand {
        name: name.to_owned(),
        body,
        priority: Priority::Normal,
        trigger: Trigger::Manual,
        flags: CommandFlags::default(),
        send_updates_to_client: false,
        update_scheduled_task: true,
        client_user_agent: None,
        max_attempts: 2,
        suppress_messages: false,
    }
}

fn with_flags(name: &str, flags: CommandFlags) -> NewCommand {
    NewCommand {
        flags,
        ..new(name, json!({}))
    }
}

async fn push(pool: &PgPool, command: &NewCommand) -> i32 {
    commands::push(pool, command).await.unwrap().command().id
}

async fn status(pool: &PgPool, id: i32) -> Status {
    commands::get(pool, id).await.unwrap().unwrap().status
}

/// Pretends the lease ran out.
async fn expire(pool: &PgPool, id: i32) {
    sqlx::query("UPDATE commands SET lease_expires_at = now() - interval '1 second' WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn duplicate_push_returns_the_active_command(pool: PgPool) {
    let first = commands::push(&pool, &new("RefreshSeries", json!({"seriesIds": [1, 2]})))
        .await
        .unwrap();
    assert!(
        matches!(first, Pushed::Created(_)),
        "the first push creates a command: {first:?}"
    );
    let again = commands::push(&pool, &new("RefreshSeries", json!({"seriesIds": [1, 2]})))
        .await
        .unwrap();
    assert_eq!(again, Pushed::Existing(first.command().clone()));

    // Different arguments are a different command; key order is not.
    let other = commands::push(&pool, &new("RefreshSeries", json!({"seriesIds": [3]})))
        .await
        .unwrap();
    assert!(
        matches!(other, Pushed::Created(_)),
        "other arguments make another command: {other:?}"
    );
    let a = commands::push(&pool, &new("X", json!({"a": 1, "b": null})))
        .await
        .unwrap();
    let b = commands::push(&pool, &new("X", json!({"b": null, "a": 1})))
        .await
        .unwrap();
    assert_eq!(a.command().id, b.command().id);
    // Sonarr's comparer bug: a shared null made these equal. Here they differ.
    let c = commands::push(&pool, &new("X", json!({"a": 2, "b": null})))
        .await
        .unwrap();
    assert_ne!(a.command().id, c.command().id);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn finished_command_can_be_pushed_again(pool: PgPool) {
    let owner = Uuid::new_v4();
    let id = push(&pool, &new("Backup", json!({}))).await;
    commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    // Still running: a push returns it.
    assert_eq!(push(&pool, &new("Backup", json!({}))).await, id);
    assert!(
        commands::finish(&pool, id, owner, 1, &Outcome::Completed { message: None })
            .await
            .unwrap(),
        "the running command finishes for its owner"
    );
    assert_ne!(push(&pool, &new("Backup", json!({}))).await, id);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn claims_follow_priority_then_queue_order(pool: PgPool) {
    let owner = Uuid::new_v4();
    let low = push(
        &pool,
        &NewCommand {
            priority: Priority::Low,
            ..new("A", json!({}))
        },
    )
    .await;
    let normal_1 = push(&pool, &new("B", json!({}))).await;
    let normal_2 = push(&pool, &new("C", json!({}))).await;
    let high = push(
        &pool,
        &NewCommand {
            priority: Priority::High,
            ..new("D", json!({}))
        },
    )
    .await;

    let mut order = Vec::new();
    while let Some(command) = commands::claim(&pool, owner, LEASE).await.unwrap() {
        assert_eq!(command.status, Status::Started);
        assert_eq!(command.attempts, 1);
        order.push(command.id);
    }
    assert_eq!(order, vec![high, normal_1, normal_2, low]);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn exclusive_command_runs_alone(pool: PgPool) {
    let owner = Uuid::new_v4();
    let exclusive = CommandFlags {
        is_exclusive: true,
        ..CommandFlags::default()
    };
    let plain = push(&pool, &new("Plain", json!({}))).await;
    let alone = push(&pool, &with_flags("Alone", exclusive)).await;
    let later = push(&pool, &new("Later", json!({}))).await;

    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        plain
    );
    // The exclusive one is next but must wait for `plain`; nothing jumps it.
    assert!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .is_none(),
        "nothing jumps the waiting exclusive command"
    );
    commands::finish(
        &pool,
        plain,
        owner,
        1,
        &Outcome::Completed { message: None },
    )
    .await
    .unwrap();
    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        alone
    );
    // Nothing starts beside it.
    assert!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .is_none(),
        "nothing starts beside an exclusive command"
    );
    commands::finish(
        &pool,
        alone,
        owner,
        1,
        &Outcome::Completed { message: None },
    )
    .await
    .unwrap();
    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        later
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn disk_access_commands_do_not_overlap(pool: PgPool) {
    let owner = Uuid::new_v4();
    let disk = CommandFlags {
        requires_disk_access: true,
        ..CommandFlags::default()
    };
    let first = push(&pool, &with_flags("Scan1", disk)).await;
    let _second = push(&pool, &with_flags("Scan2", disk)).await;
    let other = push(&pool, &new("Rss", json!({}))).await;

    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        first
    );
    // Scan2 waits; the non-disk command behind it may go first.
    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        other
    );
    assert!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .is_none(),
        "a second disk command waits for the first"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn long_running_command_holds_back_exclusive_ones_only(pool: PgPool) {
    let owner = Uuid::new_v4();
    let long = push(
        &pool,
        &with_flags(
            "Long",
            CommandFlags {
                is_long_running: true,
                ..CommandFlags::default()
            },
        ),
    )
    .await;
    let _exclusive = push(
        &pool,
        &with_flags(
            "Excl",
            CommandFlags {
                is_exclusive: true,
                ..CommandFlags::default()
            },
        ),
    )
    .await;
    let plain = push(&pool, &new("Plain", json!({}))).await;

    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        long
    );
    assert_eq!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .unwrap()
            .id,
        plain
    );
    assert!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .is_none(),
        "the exclusive command waits for the long-running one"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn expired_lease_is_retried_then_orphaned(pool: PgPool) {
    let owner = Uuid::new_v4();
    let id = push(&pool, &new("Crashy", json!({}))).await; // max_attempts 2

    commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    expire(&pool, id).await;
    let recovered = commands::recover_expired(&pool).await.unwrap();
    assert_eq!((recovered.requeued, recovered.orphaned), (1, 0));
    assert_eq!(status(&pool, id).await, Status::Queued);
    // The dead owner can no longer touch it.
    assert!(
        !commands::heartbeat(&pool, id, owner, 1, LEASE)
            .await
            .unwrap(),
        "the dead owner's heartbeat is refused after the lease expired"
    );
    assert!(
        !commands::finish(&pool, id, owner, 1, &Outcome::Completed { message: None })
            .await
            .unwrap(),
        "the dead owner cannot finish a requeued command"
    );

    let second = commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    assert_eq!(second.attempts, 2);
    // The same owner claimed it again: its first run still can't touch it.
    assert!(
        !commands::heartbeat(&pool, id, owner, 1, LEASE)
            .await
            .unwrap(),
        "an earlier attempt's heartbeat is refused"
    );
    assert!(
        commands::heartbeat(&pool, id, owner, 2, LEASE)
            .await
            .unwrap(),
        "the current attempt's heartbeat is accepted"
    );
    expire(&pool, id).await;
    let recovered = commands::recover_expired(&pool).await.unwrap();
    assert_eq!((recovered.requeued, recovered.orphaned), (0, 1));
    let orphan = commands::get(&pool, id).await.unwrap().unwrap();
    assert_eq!(orphan.status, Status::Orphaned);
    assert!(
        orphan.ended_at.is_some(),
        "an orphaned command has ended: {orphan:?}"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn heartbeat_keeps_the_lease_and_only_for_its_owner(pool: PgPool) {
    let owner = Uuid::new_v4();
    let id = push(&pool, &new("Busy", json!({}))).await;
    commands::claim(&pool, owner, Duration::from_millis(1))
        .await
        .unwrap()
        .unwrap();
    assert!(
        !commands::heartbeat(&pool, id, Uuid::new_v4(), 1, LEASE)
            .await
            .unwrap(),
        "another owner's heartbeat is refused"
    );
    assert!(
        commands::heartbeat(&pool, id, owner, 1, LEASE)
            .await
            .unwrap(),
        "the owner's heartbeat renews the lease"
    );
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(commands::recover_expired(&pool).await.unwrap().requeued, 0);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn only_queued_commands_can_be_cancelled(pool: PgPool) {
    let owner = Uuid::new_v4();
    let running = push(&pool, &new("Running", json!({}))).await;
    commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    let waiting = push(&pool, &new("Waiting", json!({}))).await;

    let cancelled = commands::cancel(&pool, waiting).await.unwrap();
    assert_eq!(cancelled.status, Status::Cancelled);
    assert!(
        matches!(
            commands::cancel(&pool, running).await,
            Err(CancelError::NotQueued(_))
        ),
        "a running command cannot be cancelled"
    );
    assert!(
        matches!(
            commands::cancel(&pool, 999_999).await,
            Err(CancelError::NotFound(_))
        ),
        "cancelling an unknown command is not found"
    );
}

/// D191's panic buttons: a paused queue starts nothing; cancelling all
/// leaves the started command alone.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_paused_queue_starts_nothing_and_queued_commands_cancel_together(pool: PgPool) {
    let owner = Uuid::new_v4();
    let running = push(&pool, &new("Running", json!({}))).await;
    commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    let first = push(&pool, &new("First", json!({}))).await;
    assert!(
        !commands::paused(&pool).await.unwrap(),
        "the queue starts unpaused"
    );
    commands::set_paused(&pool, true).await.unwrap();
    assert!(
        commands::paused(&pool).await.unwrap(),
        "the queue reads as paused once paused"
    );
    assert!(
        commands::claim(&pool, owner, LEASE)
            .await
            .unwrap()
            .is_none(),
        "a paused queue starts nothing"
    );
    commands::set_paused(&pool, false).await.unwrap();
    let claimed = commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    assert_eq!(claimed.id, first);

    let second = push(&pool, &new("Second", json!({}))).await;
    let third = push(&pool, &new("Third", json!({}))).await;
    assert_eq!(commands::cancel_queued(&pool).await.unwrap(), 2);
    assert_eq!(status(&pool, second).await, Status::Cancelled);
    assert_eq!(status(&pool, third).await, Status::Cancelled);
    assert_eq!(status(&pool, running).await, Status::Started);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn trim_removes_only_old_finished_commands(pool: PgPool) {
    let owner = Uuid::new_v4();
    let old = push(&pool, &new("Old", json!({}))).await;
    commands::claim(&pool, owner, LEASE).await.unwrap();
    commands::finish(&pool, old, owner, 1, &Outcome::Completed { message: None })
        .await
        .unwrap();
    sqlx::query("UPDATE commands SET ended_at = now() - interval '2 days' WHERE id = $1")
        .bind(old)
        .execute(&pool)
        .await
        .unwrap();
    let queued = push(&pool, &new("Queued", json!({}))).await;

    assert_eq!(
        commands::trim(&pool, Duration::from_secs(86_400))
            .await
            .unwrap(),
        1
    );
    assert!(
        commands::get(&pool, old).await.unwrap().is_none(),
        "an old finished command is trimmed"
    );
    assert!(
        commands::get(&pool, queued).await.unwrap().is_some(),
        "a queued command is never trimmed"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn schema_rejects_impossible_states(pool: PgPool) {
    // Started without a lease.
    let error = sqlx::query(
        "INSERT INTO commands (name, status, started_at) VALUES ('x', 'started', now())",
    )
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("commands_lease_iff_started"),
        "{error}"
    );
    // Finished without an end time.
    let error = sqlx::query(
        "INSERT INTO commands (name, status, started_at) VALUES ('x', 'completed', now())",
    )
    .execute(&pool)
    .await
    .unwrap_err();
    assert!(
        error.to_string().contains("commands_ended_iff_finished"),
        "{error}"
    );
    // A status the API doesn't have.
    assert!(
        sqlx::query("INSERT INTO commands (name, status) VALUES ('x', 'paused')")
            .execute(&pool)
            .await
            .is_err(),
        "the schema refuses a status the API does not have"
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn status_changes_are_notified(pool: PgPool) {
    let mut listener = sqlx::postgres::PgListener::connect_with(&pool)
        .await
        .unwrap();
    listener.listen(commands::NOTIFY_CHANNEL).await.unwrap();
    let id = push(&pool, &new("Notify", json!({}))).await;
    let note = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    let payload: serde_json::Value = serde_json::from_str(note.payload()).unwrap();
    assert_eq!(payload, json!({"id": id, "status": "queued"}));

    commands::cancel(&pool, id).await.unwrap();
    let note = tokio::time::timeout(Duration::from_secs(5), listener.recv())
        .await
        .unwrap()
        .unwrap();
    assert!(
        note.payload().contains("cancelled"),
        "the cancel is notified with its status: {}",
        note.payload()
    );
}

fn fast_options() -> WorkerOptions {
    WorkerOptions {
        concurrency: 2,
        reserved_for_high: 0,
        lease: Duration::from_secs(3),
        poll_interval: Duration::from_millis(200),
        shutdown_grace: Duration::from_millis(300),
    }
}

async fn wait_for(pool: &PgPool, id: i32, wanted: Status) {
    for _ in 0..100 {
        if status(pool, id).await == wanted {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!(
        "command {id} never reached {wanted:?}, is {:?}",
        status(pool, id).await
    );
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn worker_runs_commands_and_records_results(pool: PgPool) {
    let runs = Arc::new(AtomicUsize::new(0));
    let mut registry = Registry::new();
    let counter = runs.clone();
    registry.register("Ok", CommandFlags::default(), move |_| {
        let counter = counter.clone();
        async move {
            counter.fetch_add(1, Ordering::SeqCst);
            Ok(Some("done".to_owned()))
        }
    });
    registry.register("Fails", CommandFlags::default(), |_| async {
        Err(denkeeper_db::commands::CommandError {
            message: "no luck".to_owned(),
            detail: Some("trace".to_owned()),
        })
    });
    registry.register("Panics", CommandFlags::default(), |_| async {
        panic!("kaboom")
    });
    let registry = Arc::new(registry);

    let (stop, stopped) = oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(pool.clone(), registry.clone(), fast_options()).run(async {
            let _ = stopped.await;
        }),
    );

    let ok = push(
        &pool,
        &registry
            .new_command("ok", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;
    let fails = push(
        &pool,
        &registry
            .new_command("Fails", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;
    let panics = push(
        &pool,
        &registry
            .new_command("Panics", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;
    let unknown = push(&pool, &new("NoSuchCommand", json!({}))).await;

    wait_for(&pool, ok, Status::Completed).await;
    wait_for(&pool, fails, Status::Failed).await;
    wait_for(&pool, panics, Status::Failed).await;
    wait_for(&pool, unknown, Status::Failed).await;

    let ok = commands::get(&pool, ok).await.unwrap().unwrap();
    assert_eq!(ok.message.as_deref(), Some("done"));
    assert_eq!(ok.result, denkeeper_db::commands::CommandResult::Successful);
    assert_eq!(runs.load(Ordering::SeqCst), 1);
    let fails = commands::get(&pool, fails).await.unwrap().unwrap();
    assert_eq!(
        (fails.message.as_deref(), fails.exception.as_deref()),
        (Some("no luck"), Some("trace"))
    );
    let panics = commands::get(&pool, panics).await.unwrap().unwrap();
    assert_eq!(panics.exception.as_deref(), Some("kaboom"));

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn shutdown_returns_unfinished_commands_to_the_queue(pool: PgPool) {
    let mut registry = Registry::new();
    registry.register("Forever", CommandFlags::default(), |_| async {
        tokio::time::sleep(Duration::from_secs(3600)).await;
        Ok(None)
    });
    let registry = Arc::new(registry);
    let id = push(
        &pool,
        &registry
            .new_command("Forever", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;

    let (stop, stopped) = oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(pool.clone(), registry, fast_options()).run(async {
            let _ = stopped.await;
        }),
    );
    wait_for(&pool, id, Status::Started).await;
    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(5), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();

    let command = commands::get(&pool, id).await.unwrap().unwrap();
    assert_eq!(command.status, Status::Queued);
    assert_eq!(
        command.attempts, 0,
        "an interrupted run must not use up an attempt"
    );
    assert_eq!(command.started_at, None);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn worker_wakes_on_notification_without_waiting_for_the_poll(pool: PgPool) {
    let mut registry = Registry::new();
    registry.register("Quick", CommandFlags::default(), |_| async { Ok(None) });
    let registry = Arc::new(registry);
    let options = WorkerOptions {
        poll_interval: Duration::from_secs(3600),
        ..fast_options()
    };

    let (stop, stopped) = oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(pool.clone(), registry.clone(), options).run(async {
            let _ = stopped.await;
        }),
    );
    // Let the worker reach its first wait, then queue: only NOTIFY can wake it.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let id = push(
        &pool,
        &registry
            .new_command("Quick", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;
    wait_for(&pool, id, Status::Completed).await;

    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}

/// D181: a disk-access command holds `DISK_ACCESS` while it runs, so work
/// outside the queue (the poll's imports, rescans) can wait for it.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_disk_access_command_holds_the_disk_lock(pool: PgPool) {
    let mut registry = Registry::new();
    let flags = CommandFlags {
        requires_disk_access: true,
        ..CommandFlags::default()
    };
    let (inside, entered) = oneshot::channel::<()>();
    let inside = std::sync::Mutex::new(Some(inside));
    let (release, released) = oneshot::channel::<()>();
    let released = Arc::new(tokio::sync::Mutex::new(Some(released)));
    registry.register("Disky", flags, move |_| {
        let inside = inside.lock().unwrap().take();
        let released = released.clone();
        async move {
            if let Some(inside) = inside {
                let _ = inside.send(());
            }
            if let Some(released) = released.lock().await.take() {
                let _ = released.await;
            }
            Ok(None)
        }
    });
    let registry = Arc::new(registry);
    let (stop, stopped) = oneshot::channel::<()>();
    let worker = tokio::spawn(
        Worker::new(pool.clone(), registry.clone(), fast_options()).run(async {
            let _ = stopped.await;
        }),
    );
    let id = push(
        &pool,
        &registry
            .new_command("Disky", json!({}), Priority::Normal, Trigger::Manual)
            .unwrap(),
    )
    .await;
    entered.await.unwrap();
    assert!(
        commands::DISK_ACCESS.try_lock().is_err(),
        "held while the command runs"
    );
    release.send(()).unwrap();
    wait_for(&pool, id, Status::Completed).await;
    let _free = tokio::time::timeout(Duration::from_secs(5), commands::DISK_ACCESS.lock())
        .await
        .expect("released when it ends");
    stop.send(()).unwrap();
    worker.await.unwrap().unwrap();
}

/// The audit's P5 (D236): the UI's `commands` notification comes when a
/// command is added or changes, not on the lease recovery's empty update
/// every few seconds or a heartbeat that only moves the lease.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_ui_hears_of_changes_not_of_leases(pool: PgPool) {
    let mut listener = sqlx::postgres::PgListener::connect_with(&pool)
        .await
        .unwrap();
    listener.listen("sonarr_ui").await.unwrap();
    let mut heard = async || {
        tokio::time::timeout(Duration::from_millis(500), listener.recv())
            .await
            .ok()
            .map(|note| note.unwrap().payload().to_owned())
    };
    let id = push(&pool, &new("Leased", json!({}))).await;
    assert_eq!(
        heard().await.as_deref(),
        Some("commands"),
        "an added command"
    );
    let owner = Uuid::new_v4();
    commands::claim(&pool, owner, LEASE).await.unwrap().unwrap();
    assert_eq!(heard().await.as_deref(), Some("commands"), "a started one");

    commands::recover_expired(&pool).await.unwrap();
    assert_eq!(heard().await, None, "nothing expired, nothing said");
    assert!(
        commands::heartbeat(&pool, id, owner, 1, LEASE)
            .await
            .unwrap(),
        "the heartbeat renews the lease"
    );
    assert_eq!(heard().await, None, "a lease renewed, nothing said");

    commands::finish(&pool, id, owner, 1, &Outcome::Completed { message: None })
        .await
        .unwrap();
    assert_eq!(heard().await.as_deref(), Some("commands"), "a finished one");
}

/// D261: the worker's kept slot takes only high-priority commands, the
/// oldest normal one staying queued.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_kept_slot_takes_only_high_priority_commands(pool: PgPool) {
    let owner = Uuid::new_v4();
    let normal = push(&pool, &new("Rescan", json!({}))).await;
    assert!(
        commands::claim_from(&pool, owner, LEASE, Priority::High)
            .await
            .unwrap()
            .is_none(),
        "a normal command waits for an ordinary slot"
    );
    let high = push(
        &pool,
        &NewCommand {
            priority: Priority::High,
            ..new("RefreshMonitoredDownloads", json!({}))
        },
    )
    .await;
    assert_eq!(
        commands::claim_from(&pool, owner, LEASE, Priority::High)
            .await
            .unwrap()
            .map(|command| command.id),
        Some(high)
    );
    assert_eq!(status(&pool, normal).await, Status::Queued);
}
