# Vendored API spec

`v5.json` is Sonarr's `src/Sonarr.Api.V5/openapi.json`, copied unchanged from
the `develop` branch at commit `03f822c78293981e6e1459fbce59d11476b2107f`
(2026-11-22). Sonarr is GPL-3.0, as is this project.

It is the contract the API v5 routes are tested against. When the reference
commit in AGENTS.md moves, copy the file again from that commit and update this
note.

`radarr-v3.json` is Radarr's `src/Radarr.Api.V3/openapi.json`, copied
unchanged from the `develop` branch at commit
`6aaf5d3880c5a8bf090c00e437ac3b313c8f2425` (2026-12-14). Radarr is GPL-3.0
too. It is the contract the movie routes under `/api/v3` are tested
against (D98).

`lidarr-v1.json` is Lidarr's `src/Lidarr.Api.V1/openapi.json`, copied
unchanged from the `develop` branch at commit
`f6025269321d67784e22215ec97e108a37d8099c` (2026-12-20). Lidarr is
GPL-3.0 too. It is the contract the music routes under `/api/v1` are
tested against (D177).

`sonarr-v3.json` is Sonarr's `src/Sonarr.Api.V3/openapi.json`, copied
unchanged from the same Sonarr commit as `v5.json`. It is the contract
the routes under `/sonarr/api/v3` are tested against (D230): Sonarr's v3
for clients that need it, under a prefix because `/api/v3` is Radarr's.
