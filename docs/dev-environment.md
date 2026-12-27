# Development environment

What you need to build Denkeeper, run its tests and read the upstream code
it follows. Running it for real is `docs/install.md`.

## Toolchain

- **Rust, the latest stable release.** Never nightly or unstable features
  (D31). `clippy` and `rustfmt` from the same toolchain.
- **No C libraries.** Everything builds from crates.io, so there's nothing
  to install for TLS, compression or audio.
- **Optional programs** that some tests use where installed (they skip
  their checks without them):
  - `sqlite3`: the Sonarr, Radarr and Lidarr imports' reader tests;
  - `zstd`/`zstdcat`: the log archive's compatibility checks;
  - `flac`: not needed by tests; handy to check cut cue sheet tracks
    by hand (`flac -t`).

## Building without a database

The `sqlx` macros check every query against the committed `.sqlx/` data
when `SQLX_OFFLINE=true` is set:

```sh
SQLX_OFFLINE=true cargo build --workspace --locked
SQLX_OFFLINE=true cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
SQLX_OFFLINE=true cargo test --workspace --locked
```

## The test database

The database suites (the `db-tests` features) need a PostgreSQL 19
server and a role allowed to create databases: each `#[sqlx::test]`
creates and drops its own database. A throwaway cluster is enough:

```sh
initdb -D /tmp/denkeeper-pg -A trust -U postgres
pg_ctl -D /tmp/denkeeper-pg -l /tmp/denkeeper-pg.log -o "-p 54320 -k /tmp -c listen_addresses=127.0.0.1" start
export DATABASE_URL=postgres://postgres@127.0.0.1:54320/postgres
```

Never commit connection details. Run the database suites on their own,
not in parallel with another test run:

```sh
SQLX_OFFLINE=true cargo test --workspace --locked --features denkeeper-server/db-tests,denkeeper-db/db-tests
SQLX_OFFLINE=true cargo test -p denkeeper-metadata --features db-tests --locked
```

One suite at a time, for example while working on one area:

```sh
cargo test -p denkeeper-db --features db-tests --locked
cargo test -p denkeeper-server --features db-tests --test api_v5 --locked   # also api_v3, api_v1
cargo test -p denkeeper-server --features db-tests --test ui --locked
cargo test -p denkeeper-server --features db-tests --test dry_run --locked
cargo test -p denkeeper-server --features db-tests --test sonarr_import --locked  # also radarr_import, lidarr_import
cargo test -p denkeeper-metadata --features db-tests --test refresh --locked
```

`api_v5`'s backup restore test runs PostgreSQL's own `pg_dump`,
`pg_restore` and `psql` from `PG_BIN` (default
`/usr/lib/postgresql/19/bin`, since `PATH`'s may be an older major
version), and is skipped without them.

Each test app has folders of its own (`folders::Folders`: the covers,
the restore staging folder): `TestApp` puts them in a temporary folder
it removes with the router. A test that runs commands or imports itself
makes a `TestFolders` (test-support's `app.rs`; a temporary folder
removed when it drops), gives them to the registry or function
(`folders.cloned()`, `&folders`) and to the app
(`TestApp::with_folders`), so the commands write what the routes serve.
Nothing is shared between tests, so no test needs ids of its own to
keep clear of another's covers. Folders beside no config file are in
the working directory, the crate's while tests run:
`no_test_stages_in_the_crate_directory` fails on the next run if a test
staged a restore there.

No test calls a real outside service. The fakes several crates' tests
share are in `crates/denkeeper-fakes` (dev-only): TMDB (also XEM),
MusicBrainz (also the cover services), Transmission, a Newznab/Torznab
indexer and a webhook receiver. A crate's tests depend on it as a
dev-dependency. Fakes only one test file needs stay in that file (the
other download clients', AcoustID's, the import lists'). What the
server's test binaries share besides (the app builder, requests, the
spec checks, fixtures) is `crates/denkeeper-test-support`, which only
the server's `tests/` may use: it depends on the server.

## Migrations and the offline query data

- A new migration goes in `crates/denkeeper-db/migrations/` with the next
  number. Touch `crates/denkeeper-db/src/database.rs` afterwards, so the
  embedded migrator is rebuilt (G5).
- After changing any `sqlx::query!`/`query_as!` or a migration,
  regenerate `.sqlx/` against a migrated database and commit it:

```sh
cargo install sqlx-cli --no-default-features --features rustls,postgres --locked
export DATABASE_URL=postgres://postgres@127.0.0.1:54320/denkeeper_prepare
sqlx database create && sqlx migrate run --source crates/denkeeper-db/migrations
cargo sqlx prepare --workspace -- --all-targets --all-features
```

## The schema snapshot

`crates/denkeeper-db/schema.sql` is the schema the migrations build, as
`pg_dump` prints it: each table, function and trigger once, as the latest
migration left it. Read it instead of searching the migrations for the
highest `CREATE OR REPLACE`. It's generated; never edit it by hand.

After adding or changing a migration, refresh it with `.sqlx/`, against
the same migrated database, and commit it:

```sh
PG_BIN=/usr/lib/postgresql/19/bin crates/denkeeper-db/tools/schema-snapshot.sh "$DATABASE_URL"
```

The database must hold the migrations and nothing else, and its URL must
use libpq's spelling (`sslmode`, not sqlx's `ssl-mode`). The script
drops what changes from one dump to the next (the version lines,
the session settings, the `\restrict` keys) and leaves out sqlx's
`_sqlx_migrations` table. `denkeeper-db`'s `schema_snapshot` test runs
the same script against its own freshly migrated database and fails when
the file differs; like the backup restore test, it's skipped without
`pg_dump` in `PG_BIN`.

## Performance checks

`tools/db-perf/` seeds a synthetic library and runs query budgets
(`db-bench` feature; `docs/db-performance.md`). `tools/compare/` has
the timing and memory scripts against upstream Sonarr
(`docs/upstream-comparison.md`).

## Upstream sources

Behaviour follows upstream's `develop` branches at fixed reference
commits (see `AGENTS.md`). Clone them read-only, outside this
repository, and never vendor them:

```sh
git clone --depth 1 --branch develop https://github.com/Sonarr/Sonarr ../sonarr-ref
git clone --depth 1 --branch develop https://github.com/Radarr/Radarr ../radarr-ref
git clone --depth 1 --branch develop https://github.com/Lidarr/Lidarr ../lidarr-ref
```

`git -C ../sonarr-ref fetch --depth 1 origin <commit> && git -C ../sonarr-ref checkout <commit>`
puts one at its reference commit.
