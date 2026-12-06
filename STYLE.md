# Style

- `rustfmt` defaults. `cargo clippy -- -D warnings` must be clean.
- Edition 2024, MSRV in the root `Cargo.toml`.
- Errors: `thiserror` enums in library crates, `anyhow` only in the binary's
  top level. No `unwrap()`/`expect()` outside tests, except on invariants
  with a comment saying why it cannot fail.
- Async: tokio. No blocking calls on the runtime; use `spawn_blocking` for
  filesystem walks and other blocking work.
- State changes that must survive a restart are written to Postgres in a
  transaction before anything else acts on them. No state lives only in memory
  unless it is a cache that can be rebuilt from the database.
- Database: SQL in `sqlx` queries, checked at compile time (offline data
  committed). Constraints and foreign keys in the schema, not in housekeeping jobs.
- API DTOs match `openapi.json` field names and casing exactly; internal types
  are free to differ. Convert at the edge.
- Logging: `tracing`, structured fields, no secrets in fields or messages.
- Comments say why, not what. Doc comments on public items.
- Tests next to the code (`mod tests`); cross-crate and HTTP tests in `tests/`.
- Names: no abbreviations beyond common ones (`id`, `db`, `url`).
