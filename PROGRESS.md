# Progress

## State
Steps 0 to 3 are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and the
API v5 command endpoints (`/api`, `/api/v5/command`) behind Sonarr-style API key
auth on a Unix socket and/or TCP, runs a persistent command queue, and tests
API responses against Sonarr's vendored spec. No library data (series,
episodes, files) and no UI yet. Decisions D1 to D12 in docs/DECISIONS.md.

## Next
PLAN.md step 4, core library schema. Expand its PLAN.md section first. Scope:
tables for series, seasons, episodes, episode files, root folders, tags, quality
definitions and profiles, custom formats, with constraints and foreign keys
(episode ↔ file links that can't dangle), shaped so the v5 resources
(`SeriesResource`, `EpisodeResource`, `EpisodeFileResource`, ...) map onto them;
read upstream's v5 resources and `NzbDrone.Core` models first. Open question for
the owner before coding: the metadata source (Sonarr's Skyhook, or TVDB/TMDB
directly), since series and episode ids depend on it.
