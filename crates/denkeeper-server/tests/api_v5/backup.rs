//! Backups and restores.

use std::time::Duration;

use axum::http::StatusCode;
use denkeeper_db::{Secret, commands};
use denkeeper_server::folders::Folders;
use denkeeper_test_support::app::KEY;
use denkeeper_test_support::spec::Spec;
use serde_json::{Value, json};
use sqlx::PgPool;
use tower::ServiceExt;

use crate::SPEC;
use crate::common::{app, app_with_folders, library_with_show, send};

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backups_are_listed_and_deleted(pool: PgPool) {
    let spec: &Spec = &SPEC;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(
        &pool,
        &json!({"backupFolder": root, "backupInterval": 7, "backupRetention": 28}),
    )
    .await
    .unwrap();
    let app = app(pool);
    let empty = send(&app, "GET", "/api/v5/system/backup", None).await;
    spec.check("get", "/api/v5/system/backup", empty.status, &empty.body);
    assert_eq!(empty.body, json!([]));

    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    std::fs::create_dir_all(format!("{root}/scheduled")).unwrap();
    let manual = "sonarr_backup_v5.0.0.0_2026.12.14_02.30.00.zip";
    let scheduled = "sonarr_backup_v5.0.0.0_2026.12.07_02.30.00.zip";
    std::fs::write(format!("{root}/manual/{manual}"), b"zip!").unwrap();
    std::fs::write(format!("{root}/scheduled/{scheduled}"), b"zip").unwrap();
    std::fs::write(format!("{root}/manual/notes.txt"), b"not a backup").unwrap();
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
    std::fs::File::options()
        .write(true)
        .open(format!("{root}/scheduled/{scheduled}"))
        .unwrap()
        .set_modified(old)
        .unwrap();

    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    spec.check("get", "/api/v5/system/backup", listed.status, &listed.body);
    let backups = listed.body.as_array().unwrap();
    assert_eq!(backups.len(), 2, "{}", listed.body);
    assert_eq!(backups[0]["name"], manual);
    assert_eq!(backups[0]["type"], "manual");
    assert_eq!(backups[0]["size"], 4);
    assert_eq!(backups[0]["path"], format!("/backup/manual/{manual}"));
    assert_eq!(backups[1]["type"], "scheduled");

    let id = backups[0]["id"].as_i64().unwrap();
    let deleted = send(&app, "DELETE", &format!("/api/v5/system/backup/{id}"), None).await;
    spec.check(
        "delete",
        "/api/v5/system/backup/{id}",
        deleted.status,
        &deleted.body,
    );
    assert_eq!(deleted.status, StatusCode::NO_CONTENT);
    assert!(
        !std::path::Path::new(&format!("{root}/manual/{manual}")).exists(),
        "deleting a backup removes its file"
    );
    let again = send(&app, "DELETE", &format!("/api/v5/system/backup/{id}"), None).await;
    assert_eq!(again.status, StatusCode::NOT_FOUND);
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn backup_settings_follow_upstreams_rules(pool: PgPool) {
    denkeeper_db::host_settings::api_key(&pool).await.unwrap();
    let app = app(pool.clone());
    let mut settings = send(&app, "GET", "/api/v5/settings/general", None)
        .await
        .body;
    settings["backupFolder"] = json!("/srv/../etc");
    settings["backupInterval"] = json!(0);
    settings["backupRetention"] = json!(91);
    let refused = send(
        &app,
        "PUT",
        "/api/v5/settings/general/1",
        Some(settings.clone()),
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    let properties: Vec<&str> = refused
        .body
        .as_array()
        .unwrap()
        .iter()
        .map(|failure| failure["propertyName"].as_str().unwrap())
        .collect();
    assert_eq!(
        properties,
        ["BackupFolder", "BackupInterval", "BackupRetention"]
    );

    settings["backupFolder"] = json!("/srv/backups");
    settings["backupInterval"] = json!(3);
    settings["backupRetention"] = json!(30);
    let saved = send(&app, "PUT", "/api/v5/settings/general/1", Some(settings)).await;
    assert_eq!(saved.status, StatusCode::ACCEPTED, "{}", saved.body);
    let tasks = commands::scheduled_tasks(&pool).await.unwrap();
    let backup = tasks.iter().find(|task| task.name == "Backup").unwrap();
    assert_eq!(backup.interval_minutes, 3 * 1440);
}

/// The test database's URL, from `DATABASE_URL` with the pool's database.
fn test_database_url(pool: &PgPool) -> String {
    let base = std::env::var("DATABASE_URL").unwrap();
    let mut url = url::Url::parse(&base).unwrap();
    url.set_path(pool.connect_options().get_database().unwrap());
    url.to_string()
}

/// With PostgreSQL's programs at hand: a backup's dump, restored, brings
/// back the library as it was, through the API's staging and the start's
/// restore (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn restoring_a_backup_reloads_the_database(pool: PgPool) {
    use denkeeper_server::backup::{self, BackupKind, DumpSetup, Sources};
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    // The server's own programs: `pg_dump` on PATH may be an older major
    // version, which can't dump a newer server. `PG_BIN` names their folder.
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let program = |name: &str| format!("{bin}/{name}");
    if std::process::Command::new(program("pg_dump"))
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no pg_dump in {bin} (set PG_BIN); skipped");
        return;
    }
    let show = library_with_show(&pool).await;
    let app = app(pool.clone());
    let url = test_database_url(&pool);
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().join("Backups");
    let sources = Sources {
        config: None,
        dump: Some(DumpSetup {
            pg_dump_command: program("pg_dump"),
            database_url: Some(Secret::new(url.clone())),
        }),
    };
    let created = tokio::task::spawn_blocking({
        let root = root.clone();
        move || backup::create(&root, BackupKind::Manual, 7, chrono::Local::now(), &sources)
    })
    .await
    .unwrap()
    .unwrap();
    assert_eq!(created.dump_failure, None);

    // Changed after the backup: the series is deleted.
    let deleted = send(
        &app,
        "DELETE",
        &format!("/api/v5/series/{}", show.series),
        None,
    )
    .await;
    assert_eq!(deleted.status, StatusCode::NO_CONTENT, "{}", deleted.body);
    let count = || async {
        let fresh = PgPool::connect(&url).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM series")
            .fetch_one(&fresh)
            .await
            .unwrap();
        fresh.close().await;
        count
    };
    assert_eq!(count().await, 0);

    let setup = RestoreSetup {
        pg_restore_command: program("pg_restore"),
        psql_command: program("psql"),
        database_url: Some(Secret::new(url.clone())),
        ..RestoreSetup::default()
    };
    let staging = folder.path().join("staging");
    let staged = tokio::task::spawn_blocking({
        let (staging, setup) = (staging.clone(), setup.clone());
        move || backup_restore::stage(&created.path, &staging, None, &setup)
    })
    .await
    .unwrap()
    .unwrap();
    assert!(
        staged.database && !staged.config,
        "a database backup stages the database and not the config"
    );
    let applied = tokio::task::spawn_blocking(move || backup_restore::apply_from(&staging, &setup))
        .await
        .unwrap();
    assert_eq!(applied, Ok(true));
    assert_eq!(count().await, 1, "the series is back");
    let fresh = PgPool::connect(&url).await.unwrap();
    denkeeper_db::MIGRATOR.run(&fresh).await.unwrap();
    fresh.close().await;
}

/// With psql at hand: a `pg_restore` that fails part way through its
/// script leaves the database as it was. The drops and the part it wrote
/// ran in a transaction that is never committed (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_failing_pg_restore_leaves_the_database_as_it_was(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_server::backup::DUMP_NAME;
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let psql = format!("{bin}/psql");
    if std::process::Command::new(&psql)
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no psql in {bin} (set PG_BIN); skipped");
        return;
    }
    sqlx::query("CREATE TABLE restore_canary (note text NOT NULL)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO restore_canary VALUES ('kept')")
        .execute(&pool)
        .await
        .unwrap();
    let folder = tempfile::tempdir().unwrap();
    // Writes complete statements, which psql would run, then fails as a
    // dump cut short does.
    let pg_restore = folder.path().join("pg_restore");
    std::fs::write(
        &pg_restore,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
         echo 'CREATE TABLE half_restored (id integer);'\n\
         echo 'INSERT INTO half_restored VALUES (1);'\n\
         echo 'pg_restore: error: could not read from input file: end of file' >&2\n\
         exit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&pg_restore, std::fs::Permissions::from_mode(0o700)).unwrap();
    let staging = folder.path().join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
    let url = test_database_url(&pool);
    let setup = RestoreSetup {
        pg_restore_command: pg_restore.display().to_string(),
        psql_command: psql,
        database_url: Some(Secret::new(url.clone())),
        ..RestoreSetup::default()
    };
    let applied = tokio::task::spawn_blocking({
        let staging = staging.clone();
        move || backup_restore::apply_from(&staging, &setup)
    })
    .await
    .unwrap();
    let failure = applied.unwrap_err();
    assert!(
        failure.contains("could not read from input file"),
        "pg_restore's failure is named: {failure}"
    );
    assert!(
        staging.join(format!("{DUMP_NAME}.failed")).exists(),
        "the dump is set aside"
    );

    let fresh = PgPool::connect(&url).await.unwrap();
    let notes: Vec<String> = sqlx::query_scalar("SELECT note FROM restore_canary")
        .fetch_all(&fresh)
        .await
        .unwrap();
    assert_eq!(notes, ["kept"], "the table and its row are still there");
    let half: bool = sqlx::query_scalar("SELECT to_regclass('public.half_restored') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(!half, "nothing of the partial script was committed");
    let series: bool = sqlx::query_scalar("SELECT to_regclass('public.series') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(series, "the migrated schema is still there");
    fresh.close().await;
}

/// With psql at hand: another session's lock makes the restore's drops
/// give up after the lock timeout instead of keeping the start waiting,
/// and the database stays as it was (D61).
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn a_restore_blocked_by_a_lock_gives_up_and_changes_nothing(pool: PgPool) {
    use std::os::unix::fs::PermissionsExt;

    use denkeeper_server::backup::DUMP_NAME;
    use denkeeper_server::backup_restore::{self, RestoreSetup};
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let psql = format!("{bin}/psql");
    if std::process::Command::new(&psql)
        .arg("--version")
        .output()
        .is_err()
    {
        eprintln!("no psql in {bin} (set PG_BIN); skipped");
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let pg_restore = folder.path().join("pg_restore");
    std::fs::write(
        &pg_restore,
        "#!/bin/sh\n\
         [ \"$1\" = --version ] && { echo 'pg_restore (PostgreSQL) 19.0'; exit 0; }\n\
         echo 'CREATE TABLE never_restored (id integer);'\n",
    )
    .unwrap();
    std::fs::set_permissions(&pg_restore, std::fs::Permissions::from_mode(0o700)).unwrap();
    let staging = folder.path().join("staging");
    std::fs::create_dir_all(&staging).unwrap();
    std::fs::write(staging.join(DUMP_NAME), b"PGDMP").unwrap();
    let url = test_database_url(&pool);
    let setup = RestoreSetup {
        pg_restore_command: pg_restore.display().to_string(),
        psql_command: psql,
        database_url: Some(Secret::new(url.clone())),
        // Short, so the test doesn't wait out the 30 seconds a start does.
        lock_timeout: Duration::from_secs(1),
    };
    // Another session holds a lock the drops need.
    let mut holder = pool.begin().await.unwrap();
    sqlx::query("LOCK TABLE series IN ACCESS SHARE MODE")
        .execute(&mut *holder)
        .await
        .unwrap();
    let applied = tokio::time::timeout(
        Duration::from_secs(120),
        tokio::task::spawn_blocking(move || backup_restore::apply_from(&staging, &setup)),
    )
    .await
    .expect("the restore gives up instead of waiting for the lock")
    .unwrap();
    holder.rollback().await.unwrap();
    let failure = applied.unwrap_err();
    assert!(
        failure.contains("lock timeout"),
        "the lock timeout is named: {failure}"
    );

    let fresh = PgPool::connect(&url).await.unwrap();
    let series: bool = sqlx::query_scalar("SELECT to_regclass('public.series') IS NOT NULL")
        .fetch_one(&fresh)
        .await
        .unwrap();
    assert!(series, "the schema is still there");
    let restored: bool =
        sqlx::query_scalar("SELECT to_regclass('public.never_restored') IS NOT NULL")
            .fetch_one(&fresh)
            .await
            .unwrap();
    assert!(!restored, "nothing of the dump was committed");
    fresh.close().await;
}

#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn restore_requests_follow_upstream(pool: PgPool) {
    // Uploads land in the app's staging folder: a temporary one, as
    // without a config file it would be the working directory (the
    // crate's).
    let own = tempfile::tempdir().unwrap();
    let folders = Folders::under(own.path());
    let staging = folders.restore_staging().to_path_buf();
    assert!(
        staging.starts_with(std::env::temp_dir()),
        "staged in a temporary folder: {staging:?}"
    );
    let spec: &Spec = &SPEC;
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().to_str().unwrap().to_owned();
    denkeeper_db::client_settings::save_general_settings(&pool, &json!({"backupFolder": root}))
        .await
        .unwrap();
    let app = app_with_folders(pool, None, &folders);
    let missing = send(&app, "POST", "/api/v5/system/backup/restore/12345", None).await;
    assert_eq!(missing.status, StatusCode::NOT_FOUND);

    // A listed file that isn't a backup's zip is refused with upstream's body.
    std::fs::create_dir_all(format!("{root}/manual")).unwrap();
    std::fs::write(
        format!("{root}/manual/sonarr_backup_v5.0.0.0_2026.12.14_11.00.00.zip"),
        b"not a zip",
    )
    .unwrap();
    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    let id = listed.body[0]["id"].as_i64().unwrap();
    let refused = send(
        &app,
        "POST",
        &format!("/api/v5/system/backup/restore/{id}"),
        None,
    )
    .await;
    assert_eq!(refused.status, StatusCode::BAD_REQUEST);
    assert!(
        refused.body["error"]
            .as_str()
            .unwrap()
            .starts_with("Not a Denkeeper backup"),
        "{}",
        refused.body
    );

    // Only a config file, and the server runs without one: nothing in it
    // can be restored, which is refused rather than answered as done.
    let config_only = "sonarr_backup_v5.0.0.0_2026.12.15_11.00.00.zip";
    {
        use std::io::Write as _;
        let mut zip = zip::ZipWriter::new(
            std::fs::File::create(format!("{root}/manual/{config_only}")).unwrap(),
        );
        zip.start_file("denkeeper.toml", zip::write::SimpleFileOptions::default())
            .unwrap();
        zip.write_all(b"[server]\n").unwrap();
        zip.finish().unwrap();
    }
    let listed = send(&app, "GET", "/api/v5/system/backup", None).await;
    let id = listed
        .body
        .as_array()
        .unwrap()
        .iter()
        .find(|backup| backup["name"] == config_only)
        .unwrap()["id"]
        .as_i64()
        .unwrap();
    let nothing = send(
        &app,
        "POST",
        &format!("/api/v5/system/backup/restore/{id}"),
        None,
    )
    .await;
    assert_eq!(nothing.status, StatusCode::BAD_REQUEST, "{}", nothing.body);
    assert!(
        nothing.body["error"]
            .as_str()
            .unwrap()
            .starts_with("Unable to restore database file from backup"),
        "{}",
        nothing.body
    );

    // Uploads: only a .zip, as the first file of a multipart form.
    let boundary = "XyZ";
    let form = |name: &str, bytes: &str| {
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n{bytes}\r\n--{boundary}--\r\n"
        )
    };
    let upload = |body: String| {
        let app = app.clone();
        async move {
            let request = axum::http::Request::post("/api/v5/system/backup/restore/upload")
                .header("X-Api-Key", KEY)
                .header(
                    "Content-Type",
                    format!("multipart/form-data; boundary={boundary}"),
                )
                .body(axum::body::Body::from(body))
                .unwrap();
            let response = app.oneshot(request).await.unwrap();
            let status = response.status();
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            (status, serde_json::from_slice::<Value>(&bytes).unwrap())
        }
    };
    let (status, body) = upload(form("backup.db", "x")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    spec.check(
        "post",
        "/api/v5/system/backup/restore/upload",
        status,
        &body,
    );
    assert_eq!(
        body,
        json!({"error": "Invalid extension, must be one of: .zip"})
    );
    let (status, body) = upload(form("backup.zip", "not a zip")).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    assert!(
        body["error"]
            .as_str()
            .unwrap()
            .starts_with("Not a Denkeeper backup"),
        "an upload that is not a backup is refused as such: {}",
        body
    );
    assert!(
        staging.is_dir(),
        "the upload went to the staging folder: {staging:?}"
    );
    assert_eq!(
        std::fs::read_dir(&staging).unwrap().count(),
        0,
        "the refused upload is removed"
    );
}
