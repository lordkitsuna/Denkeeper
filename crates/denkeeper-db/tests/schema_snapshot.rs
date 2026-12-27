//! The committed schema snapshot, `schema.sql`, against what the migrations
//! build: `tools/schema-snapshot.sh` dumps the test's freshly migrated
//! database, and the result must match the file byte for byte. The script
//! does the normalising for both, so the check and the file can't drift.
//! Run: DATABASE_URL=postgres://... cargo test -p denkeeper-db --features db-tests
#![cfg(feature = "db-tests")]

use std::fs;
use std::path::Path;
use std::process::Command;
use std::process::Output;

use sqlx::PgPool;

/// What the lead runs to bring `schema.sql` up to date.
const REFRESH: &str = "crates/denkeeper-db/tools/schema-snapshot.sh \"$DATABASE_URL\" \
    (against a database holding only the migrations; PG_BIN names PostgreSQL 19's programs)";

/// `base` (`DATABASE_URL`) with its database swapped for `database`: the
/// server and role `#[sqlx::test]` used. Its query is kept as it is, so
/// it must be in libpq's spelling, as `pg_dump` reads it.
fn database_url(base: &str, database: &str) -> String {
    let (scheme, rest) = base
        .split_once("://")
        .expect("DATABASE_URL is a postgres:// URL");
    let (location, query) = match rest.split_once('?') {
        Some((location, query)) => (location, Some(query)),
        None => (rest, None),
    };
    let authority = location
        .split_once('/')
        .map_or(location, |(authority, _)| authority);
    match query {
        Some(query) => format!("{scheme}://{authority}/{database}?{query}"),
        None => format!("{scheme}://{authority}/{database}"),
    }
}

/// The first line where the fresh dump and the committed file part.
struct Difference<'text> {
    /// Counted from 1.
    line: usize,
    dumped: &'text str,
    committed: &'text str,
}

fn first_difference<'text>(dumped: &'text str, committed: &'text str) -> Difference<'text> {
    let mut dumped_lines = dumped.lines();
    let mut committed_lines = committed.lines();
    let mut line = 1;
    loop {
        match (dumped_lines.next(), committed_lines.next()) {
            (Some(left), Some(right)) if left == right => line += 1,
            (left, right) => {
                return Difference {
                    line,
                    dumped: left.unwrap_or("(end of file)"),
                    committed: right.unwrap_or("(end of file)"),
                };
            }
        }
    }
}

/// Runs the script into standard output; `None` when `pg_dump` isn't in
/// `bin`.
fn snapshot(bin: &str, url: &str) -> Option<Output> {
    let pg_dump = Path::new(bin).join("pg_dump");
    if Command::new(&pg_dump).arg("--version").output().is_err() {
        return None;
    }
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("tools/schema-snapshot.sh");
    let output = Command::new("sh")
        .arg(&script)
        .arg(url)
        .arg("-")
        .env("PG_BIN", bin)
        .output()
        .expect("sh runs the schema snapshot script");
    Some(output)
}

#[test]
fn database_urls_keep_the_server_and_swap_the_database() {
    assert_eq!(
        database_url("postgres://user@127.0.0.1:5432/postgres", "_sqlx_test_1"),
        "postgres://user@127.0.0.1:5432/_sqlx_test_1",
        "the path is the database"
    );
    assert_eq!(
        database_url("postgres://user@127.0.0.1:5432", "_sqlx_test_1"),
        "postgres://user@127.0.0.1:5432/_sqlx_test_1",
        "a URL without a database gets one"
    );
    assert_eq!(
        database_url("postgres:///postgres?host=/run/postgresql", "_sqlx_test_1"),
        "postgres:///_sqlx_test_1?host=/run/postgresql",
        "a socket URL keeps its query"
    );
}

/// `schema.sql` is the schema the migrations build. When this fails, a
/// migration changed the schema without the snapshot: refresh it, as
/// `.sqlx/` is refreshed.
#[sqlx::test(migrator = "denkeeper_db::MIGRATOR")]
async fn the_schema_snapshot_is_current(pool: PgPool) {
    // `pg_dump` on PATH may be an older major version, which can't dump a
    // newer server. `PG_BIN` names the folder of PostgreSQL 19's programs.
    let bin = std::env::var("PG_BIN").unwrap_or_else(|_| "/usr/lib/postgresql/19/bin".to_owned());
    let base = std::env::var("DATABASE_URL").expect("the database suites read DATABASE_URL");
    let database = pool
        .connect_options()
        .get_database()
        .expect("#[sqlx::test] names its database")
        .to_owned();
    let url = database_url(&base, &database);
    let output = tokio::task::spawn_blocking({
        let bin = bin.clone();
        move || snapshot(&bin, &url)
    })
    .await
    .expect("the snapshot task finishes");
    let Some(output) = output else {
        eprintln!("no pg_dump in {bin} (set PG_BIN); skipped");
        return;
    };
    assert!(
        output.status.success(),
        "schema-snapshot.sh failed ({}): {}",
        output.status,
        String::from_utf8_lossy(&output.stderr).trim()
    );
    let dumped = String::from_utf8(output.stdout).expect("pg_dump writes UTF-8");
    let committed = tokio::task::spawn_blocking(|| {
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("schema.sql"))
    })
    .await
    .expect("the read task finishes")
    .unwrap_or_default();
    let difference = first_difference(&dumped, &committed);
    assert!(
        dumped == committed,
        "crates/denkeeper-db/schema.sql isn't the schema the migrations build; \
         refresh it with {REFRESH} and commit it. First difference, line {}:\n  \
         migrations: {}\n  schema.sql: {}",
        difference.line,
        difference.dumped,
        difference.committed
    );
}
