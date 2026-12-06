# Progress

## State
Bootstrap is done: GPLv3 license, AGENTS.md, STYLE.md, PLAN.md, docs/DECISIONS.md
(D1 to D7), CI, and a Cargo workspace with a placeholder `sonarr-rs` binary.
No server, database or API code exists yet.

## Next
PLAN.md step 1, server shell: config loading, Unix socket listener with TCP
HTTP/1.1 fallback sharing one axum Router, trusted forwarded headers, URL base,
graceful shutdown, `GET /ping` matching Sonarr v5, and `docs/nginx.example.conf`.
Files: `crates/sonarr-server/` (new modules for config, listeners, routes),
`docs/nginx.example.conf`, `Cargo.lock`. Check `/ping` against
`src/Sonarr.Api.V5/openapi.json` and the upstream controller at the reference
commit in AGENTS.md. Decided: D4 in docs/DECISIONS.md. Open: config file format
(propose TOML).
