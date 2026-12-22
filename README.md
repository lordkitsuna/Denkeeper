# Denkeeper

A rewrite of [Sonarr](https://sonarr.tv) in Rust, compatible with the Sonarr v5
API. It is the sister project of Foxden (a Rust rewrite of Jellyfin) and shares
its look. Formerly called sonarr-rs. It uses PostgreSQL 19, keeps download and job state in the database so it
survives restarts, renders its web UI on the server, and is meant to run behind
nginx on a Unix socket.

Besides Sonarr's API v5 it serves Radarr's API v3 (movies) and Lidarr's
API v1 (music), each library with its own pages.

- Installing: [docs/install.md](docs/install.md)
- Using it: [docs/usage.md](docs/usage.md)
- Configuration: [docs/config.example.toml](docs/config.example.toml)

Progress and plans: `PROGRESS.md`, `PLAN.md`.

Not affiliated with the Sonarr project.

License: GPL-3.0-only (see `LICENSE`).
