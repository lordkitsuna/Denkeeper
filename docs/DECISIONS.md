# Decisions

Each entry: the decision, why, and what it rules out. Newest at the bottom.

## D1. License: GPL-3.0-only (2026-12-06)
Sonarr is GPLv3 (plain v3 text, no "or later" notice), and we port its
behaviour, parser rules and test cases. A derived work must stay GPLv3, so we use
`GPL-3.0-only`.

## D2. API compatibility target: Sonarr API v5 only (2026-12-06)
We match `/api/v5` as defined by `src/Sonarr.Api.V5/openapi.json` at the
reference commit in `AGENTS.md`. This is a rewrite, not a drop-in clone, so v5 is
the compromise. `/api/v3` is not served.
Known gap: clients that still speak only v3 (Prowlarr app sync,
Overseerr/Jellyseerr, Recyclarr and others at the time of writing) won't work
until they support v5. Revisit if a v3 shim becomes worth it.
Compatibility means same paths, methods, field names, casing, enum strings,
status codes and auth (`X-Api-Key` header or `apikey` query). Behaviour behind
the contract may differ where Sonarr's behaviour is a known bug.

## D3. Database: PostgreSQL 19 only (2026-12-06)
No SQLite. One database for main data and logs, with separate schemas. The
schema carries the integrity rules: foreign keys, unique constraints, `jsonb`,
`timestamptz`. Driver: `sqlx` (pure Rust, compile-time checked queries, offline
data committed).

## D4. Listeners: Unix socket first, TCP HTTP/1.1 fallback (2026-12-06)
Every instance sits behind nginx. The primary listener is a Unix domain socket
that nginx proxies to; a TCP listener (HTTP/1.1) is the fallback for setups
that can't use the socket. nginx handles TLS, HTTP/2 and HTTP/3 and compression;
the app does none of these. Forwarded headers are trusted only from the socket or
from configured proxy addresses.
Consequence: no TLS stack in the app; static files and images may be served by
nginx through `X-Accel-Redirect`.

## D5. Web UI: server-rendered with axum, minimal JS (2026-12-06)
The UI is rendered on the server and should look and feel like Sonarr's. JS only
where the interaction can't be done without it (for example live queue
progress, drag-and-drop ordering). Templating crate is decided in the UI step.
Live updates: proposed Server-Sent Events (fine over HTTP/1.1 behind nginx with
buffering off) instead of Sonarr's SignalR; to confirm in the UI step.

## D6. State is persistent and explicit (2026-12-06)
Sonarr keeps tracked downloads and parts of the command queue in memory and
reconstructs state from history, which causes stuck imports, lost queue items
and duplicate commands after restarts. Here:
- downloads are a persisted state machine keyed on `(download_client_id,
  download_id)`, every transition logged in the same transaction;
- history is an append-only event log, never the source of current state;
- commands are a Postgres job table (`FOR UPDATE SKIP LOCKED`, leases with
  heartbeat, `LISTEN/NOTIFY` wake-ups, unique key against duplicates).

## D7. Pure Rust where reasonable (2026-12-06)
`unsafe` forbidden workspace-wide. rustls instead of OpenSSL. A C dependency
needs a decision entry saying why.
