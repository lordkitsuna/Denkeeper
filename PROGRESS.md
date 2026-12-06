# Progress

## State
Steps 0 to 2 are done, and all code follows the owner's STYLE.md (its lints
are on in `Cargo.toml`/`clippy.toml`). `sonarr-rs` needs PostgreSQL 19, migrates on start, runs a
persistent command queue (only `MessagingCleanup` registered), and serves
`/ping` with a database health check on a Unix socket and/or TCP. No API v5
endpoints beyond `/ping`, no domain tables, no UI yet. Decisions D1 to D10 and
gotcha G1 are in docs/DECISIONS.md; upstream evidence in FINDINGS.md.

## Next
PLAN.md step 3, API v5 contract harness. Expand the step 3 section of PLAN.md
first. Scope: vendor Sonarr's `src/Sonarr.Api.V5/openapi.json` (reference commit
in AGENTS.md) into the repo; API key auth exactly as Sonarr does it (`X-Api-Key`
header or `apikey` query, where the key is stored and generated, which routes are
anonymous); Sonarr's error response shape; a contract test that checks each
implemented route and response against the spec. First real endpoints worth
doing because the queue exists: `GET/POST /api/v5/command`, `GET
/api/v5/command/{id}`, `DELETE /api/v5/command/{id}` (cancel → 409 when not
queued). Files: new crate `crates/sonarr-api` (DTOs), routes in
`crates/sonarr-server`. Open question for the owner: none known.
