# History

One "as built" entry per finished step, newest at the bottom.

## 2026-12-06: Step 0, bootstrap (cloud session)
Added GPLv3 `LICENSE`, `AGENTS.md`, `STYLE.md`, `PLAN.md`, `PROGRESS.md`,
`docs/DECISIONS.md` (D1 to D7: license, API v5 target, PostgreSQL 19, socket-first
listeners, server-rendered UI, persistent state, pure Rust), GitHub Actions CI
(fmt, clippy with `-D warnings`, test), and a Cargo workspace with a placeholder
`sonarr-server` crate building the `sonarr-rs` binary. Upstream reference: Sonarr
`develop` at `03f822c7`.

## 2026-12-06: Step 1, server shell (cloud session)
`sonarr-server` became a library plus the `sonarr-rs` binary. Config from TOML
and `SONARR_RS_*` variables (socket path and mode, TCP bind, URL base, trusted
networks, log level); TCP defaults to 127.0.0.1:8989 only when no socket is set.
Unix socket binding removes a stale socket only when nothing answers on it,
refuses to touch non-socket files, applies the mode, and deletes the file on
shutdown or failed start. One router serves both listeners; `ClientInfo` comes
from the peer plus `X-Forwarded-*` only from loopback, the socket, or trusted
networks (walked right to left). URL base is stripped before routing, with 307
for paths outside it (G1). `/ping` matches Sonarr v5 (no database check yet).
Added `docs/nginx.example.conf` and `docs/config.example.toml`, both tested with
nginx 1.24 proxying to the socket.
