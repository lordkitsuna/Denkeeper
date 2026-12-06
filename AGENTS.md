# AGENTS.md: sonarr-rs

## What this is
A GPLv3 rewrite of Sonarr in Rust. Compatibility target: **Sonarr API v5**
(`/api/v5`, from Sonarr v5). Main differences from Sonarr: PostgreSQL 19 as the
only database, persistent and explicit state tracking (downloads, commands,
imports), a server-rendered web UI (axum, minimal JS), and deployment behind
nginx on a Unix socket with TCP HTTP/1.1 as the fallback. Pure Rust where
reasonably possible. Decisions and their reasons: `docs/DECISIONS.md`.

## Branches and commits
- Base branch: `main`. The owner has allowed the primary agent to commit to
  `main` directly. Larger changes still go on `feat/<topic>`, `fix/<topic>`,
  `chore/<topic>` or `docs/<topic>` with a PR into `main`.
- Conventional-commit titles (`feat(api): ...`). Body says what and why.
- Each step's commit also updates `PROGRESS.md`, adds a `HISTORY.md` entry and
  any lasting gotcha in `docs/`.
- Never force-push, never rewrite pushed history.

## Build and test
Run from the repo root:
```
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
```
With no database around, prefix with `SQLX_OFFLINE=true` so the sqlx macros use
the committed `.sqlx/` query data. Clippy in CI also gets `--all-features`.
CI (`.github/workflows/ci.yml`) runs these, plus a `database` job.

Baseline (database foundation): fmt clean, clippy 0 warnings, 47 tests passed
(sonarr-db 5 unit; sonarr-server 36 lib unit, 3 bin unit, 3 in
`tests/listeners.rs`), 0 failed. Database suite: 15 passed.

Database suite: needs a PostgreSQL 19 server; never commit connection details.
Run it separately from the regular suite, never in parallel with it:
```
DATABASE_URL=postgres://... cargo test -p sonarr-db --features db-tests --locked
```
Each `#[sqlx::test]` creates and drops its own database, so the role needs
`CREATEDB`. In a cloud session, install `postgresql-19` from apt.postgresql.org
and start a throwaway cluster with `initdb -A trust` on a spare port.

After changing any `sqlx::query!` / `query_as!` or a migration, regenerate the
offline data against a migrated database and commit `.sqlx/`:
```
cargo install sqlx-cli --no-default-features --features rustls,postgres --locked
sqlx database create && sqlx migrate run --source crates/sonarr-db/migrations
cargo sqlx prepare --workspace -- --all-targets --all-features
```

## Codebase map
- `crates/sonarr-server/`: the `sonarr-rs` binary and its library.
  - `src/main.rs`: arguments, logging, runtime, SIGINT/SIGTERM.
  - `src/config.rs`: TOML file plus `SONARR_RS_*` environment overrides.
  - `src/listen.rs`: Unix socket (stale-file handling, mode) and TCP binding.
  - `src/server.rs`: serves one router on every listener, graceful shutdown.
  - `src/app.rs`: the router, URL base handling.
  - `src/forwarded.rs`: connection peer and trusted `X-Forwarded-*` → `ClientInfo`.
  - `src/ping.rs`: `GET`/`HEAD /ping`, database health cached 5 s.
  - `src/commands.rs`: built-in command registry (`MessagingCleanup` so far).
  - `tests/listeners.rs`: end-to-end over a real socket and TCP port.
- `crates/sonarr-db/`: PostgreSQL access.
  - `src/lib.rs`: `Database::connect` (retry, version gate, migrations), `Secret`.
  - `src/commands/mod.rs`: command queue SQL (push, claim, lease, finish, recover, cancel, trim).
  - `src/commands/worker.rs`: `Registry` of command definitions and the `Worker` loop.
  - `migrations/`: embedded SQL migrations.
  - `tests/commands.rs`: database suite (`db-tests` feature).
- `.sqlx/`: offline query data for the sqlx macros; regenerate, never hand-edit.
- `docs/config.example.toml`, `docs/nginx.example.conf`: deployment examples.
- `docs/DECISIONS.md`: architecture decisions and lasting gotchas.
- `PLAN.md`: roadmap; read only the section for the current step.
- `FINDINGS.md`: upstream Sonarr behaviour with `file:line` evidence.
- `PROGRESS.md`: `## State` and `## Next` only.
- `HISTORY.md`: one "as built" entry per finished step. Search it, don't read it whole.
- `STYLE.md`: code style; read before the first code edit of a session.

Planned crates are listed in `PLAN.md`; add each to this map when it exists.

## Reference: upstream Sonarr
- Behaviour and the API contract come from Sonarr's `develop` branch (v5).
  Reference commit: `03f822c78293981e6e1459fbce59d11476b2107f` (2026-11-22).
- Get it read-only: `git clone --depth 1 --branch develop https://github.com/Sonarr/Sonarr ../sonarr-ref`
  (outside this repo; never vendor the whole tree).
- The v5 contract: `src/Sonarr.Api.V5/openapi.json` (169 paths, 241 operations,
  183 schemas at the reference commit).
- Sonarr is GPLv3, as is this repo, so porting logic and test cases is allowed.
  Keep upstream's copyright notices on anything ported nearly verbatim and
  say in the commit body what was ported from where.

## Rules
- Never print, copy or commit secrets (`.env`, API keys, connection strings).
- `unsafe` is forbidden workspace-wide; needing it is a decision for
  `docs/DECISIONS.md` first.
- Prefer pure-Rust crates: rustls, not OpenSSL; no C libraries unless a
  decision records why.
- Dependency upgrades are separate changes with their own test plan.
- Minimal diffs: no drive-by reformatting, refactors or renames.
- Never weaken or delete tests to get a pass.
