# History

One "as built" entry per finished step, newest at the bottom.

## 2026-12-06: Step 0, bootstrap (cloud session)
Added GPLv3 `LICENSE`, `AGENTS.md`, `STYLE.md`, `PLAN.md`, `PROGRESS.md`,
`docs/DECISIONS.md` (D1 to D7: license, API v5 target, PostgreSQL 19, socket-first
listeners, server-rendered UI, persistent state, pure Rust), GitHub Actions CI
(fmt, clippy with `-D warnings`, test), and a Cargo workspace with a placeholder
`sonarr-server` crate building the `sonarr-rs` binary. Upstream reference: Sonarr
`develop` at `03f822c7`.
