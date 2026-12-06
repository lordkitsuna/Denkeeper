# sonarr-rs

A rewrite of [Sonarr](https://sonarr.tv) in Rust, compatible with the Sonarr v5
API. It uses PostgreSQL 19, keeps download and job state in the database so it
survives restarts, renders its web UI on the server, and is meant to run behind
nginx on a Unix socket.

Early development: nothing usable yet. See `PLAN.md` and `PROGRESS.md`.

Not affiliated with the Sonarr project.

License: GPL-3.0-only (see `LICENSE`).
