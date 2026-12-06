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

## Step 2: database foundation
sqlx + PostgreSQL 19, migrations, test harness with a throwaway PG19, job
queue table and worker loop.

## Step 3: API v5 contract harness
Vendor `openapi.json`, API key auth, error shape, contract tests that check
routes and response schemas against the spec.

## Step 4: core library schema
Series, seasons, episodes, episode files, root folders, tags, quality
definitions/profiles, custom formats; with constraints. Metadata source decision.

## Later steps (order to be confirmed)
Parser and its test corpus; download lifecycle state machine and download
clients (SABnzbd, NZBGet, qBittorrent, Transmission); indexers
(Newznab/Torznab) and the decision engine; import pipeline and disk scan;
server-rendered UI; importer from an existing Sonarr database; notifications.
