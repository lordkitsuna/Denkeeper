# Plan

Roadmap in steps. Only the current step is detailed; later steps get detailed
when they start. Decisions behind this plan: `docs/DECISIONS.md`.

Planned crates (create each when its step starts):
- `sonarr-server`: binary; config, listeners, routing, API v5 handlers, UI pages.
- `sonarr-db`: sqlx pool, migrations, queries, job queue.
- `sonarr-core`: domain types and state machines (series, episodes, files,
  downloads, commands).
- `sonarr-api`: v5 DTOs matching `openapi.json`, conversions to and from core.
- `sonarr-parser`: release and file name parsing.
- Later: `sonarr-indexers`, `sonarr-download-clients`, `sonarr-metadata`,
  `sonarr-import`, `sonarr-notifications`, `sonarr-ui`.

## Step 0: bootstrap (done)
License, docs, workspace skeleton, CI.

## Step 1: server shell (done)
Goal: a `sonarr-rs` binary that serves `GET /ping` on a Unix socket and/or TCP,
shuts down cleanly, and has an nginx example config.
- Config: file plus environment overrides (socket path, socket mode/group, TCP
  bind address, URL base, trusted proxies, log level).
- Unix socket listener: remove a stale socket file at start only if nothing is
  listening on it; set the file mode; remove it at shutdown.
- TCP listener: HTTP/1.1; optional, and on by default only when no socket is set.
- Both listeners share one axum `Router`.
- `X-Forwarded-For`/`-Proto`/`-Host` honoured only from trusted sources
  (connections on the socket count as trusted).
- URL base support (Sonarr's `UrlBase`), since nginx may serve under a sub-path.
- Graceful shutdown on SIGINT/SIGTERM.
- `tracing` logging.
- `GET /ping` returns what Sonarr v5 returns (check `openapi.json` and the
  upstream controller).
- `docs/nginx.example.conf`: socket upstream, TCP fallback upstream, sub-path,
  `X-Accel-Buffering` for later SSE.
Tests: config parsing, socket lifecycle (stale file, permissions), ping over
socket and over TCP, forwarded-header trust rules.

## Step 2: database foundation (done)
Goal: sonarr-rs connects to PostgreSQL 19, migrates, and runs commands from a
persistent queue that survives restarts (D6). `/ping` reflects database health.
- New crate `sonarr-db`: sqlx 0.9 (tokio, rustls, postgres, macros, migrate,
  json, chrono, uuid), queries checked at compile time, offline data in `.sqlx/`.
- `Database::connect`: retries until reachable or shutdown, refuses servers
  older than 19 (D3), runs embedded migrations.
- `commands` table mirroring Sonarr's `CommandModel` plus queue columns:
  flags `requires_disk_access`/`is_exclusive`/`is_long_running`, `attempts`,
  `max_attempts`, `lease_owner`, `lease_expires_at`. Status, trigger, result as
  text with CHECK constraints using the v5 enum strings.
- Duplicate guard: unique partial index on `(name, md5(body::text))` while
  queued or started; pushing a duplicate returns the existing command
  (Sonarr's `Push`, without its comparer bug, see FINDINGS.md).
- Claim: one transaction holding an advisory lock, applying Sonarr's
  exclusivity rules (`CommandQueue.TryGet`), ordered by priority then queue time.
- Lease with heartbeat; expired leases are requeued while `attempts <
  max_attempts`, otherwise `orphaned`. Clean shutdown waits a grace period,
  then puts unfinished commands back to `queued` without using an attempt.
- `NOTIFY sonarr_commands` from a trigger on insert and status change; the
  worker `LISTEN`s and also polls as a fallback.
- Cancel (queued only), trim (ended more than a day ago, like Sonarr).
- Worker: registry of command definitions (name, flags, handler), names matched
  case-insensitively, a concurrency limit, unknown names fail the command.
- Server: `[database]` config (`url` secret, from `SONARR_RS_DATABASE_URL`,
  never logged), `/ping` runs `SELECT 1` cached 5 s and returns 500
  `{"status":"Error"}` when it fails.
- Tests: unit tests in the regular suite; database tests behind the
  `db-tests` feature, run against a throwaway PG19 with `DATABASE_URL`.
  CI gets a database job.

## Step 3: API v5 contract harness
Vendor `openapi.json`, API key auth, error shape, contract tests that check
routes and response schemas against the spec.

## Step 4: core library schema
Series, seasons, episodes, episode files, root folders, tags, quality
definitions/profiles, custom formats; with constraints. Metadata source decision.

## Later steps (order to be confirmed)
Parser and its test corpus; download lifecycle state machine and download
clients (SABnzbd, NZBGet, qBittorrent, Transmission); indexers
(Newznab/Torznab) and the decision engine, with season searches that try
packs first (D10); import pipeline and disk scan;
server-rendered UI; importer from an existing Sonarr database; notifications.
