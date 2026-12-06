# Progress

## State
Bootstrap and PLAN.md step 1 (server shell) are done. `sonarr-rs` serves
`GET`/`HEAD /ping` on a Unix socket and/or TCP HTTP/1.1, with a URL base,
trusted forwarded headers (`ClientInfo`), graceful shutdown and socket-file cleanup;
checked through a real nginx using `docs/nginx.example.conf`. No database, API v5
or UI code exists yet. Decisions D1 to D8 and gotcha G1 are in docs/DECISIONS.md.

## Next
PLAN.md step 2, database foundation: new crate `crates/sonarr-db` with an sqlx
(rustls, Postgres) pool, embedded migrations, and the command/job table from D6
(`FOR UPDATE SKIP LOCKED`, lease with heartbeat, `LISTEN/NOTIFY`, unique key against
duplicates) with its worker loop. Add `[database]` to `config.rs` (URL from
`SONARR_RS_DATABASE_URL`, never logged), make `/ping` return 500
`{"status":"Error"}` when the database can't be queried (upstream caches the check
for 5 s, see `Sonarr.Http/Ping/PingController.cs`). Tests need a throwaway
PostgreSQL 19: in a cloud session install it from apt.postgresql.org (reachable)
into a temp dir; run database tests separately from the regular suite. Expand the
step 2 section of PLAN.md first.
