# Progress

## State
Steps 0 to 7d are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring),
`/api/v5/parse`, download clients, indexers, the queue, interactive release
search and grabbing, history, quality definitions and quality profiles. It refreshes series from TMDB with the
user's own key. `sonarr-parser` ports upstream's parser; `sonarr-matching`
reads a release in every ordering (D21). Transmission is polled every minute
into `tracked_downloads` (D22). Newznab and Torznab indexers (the owner's
Jackett) answer searches; a grab goes to Transmission and is recorded with
its episodes, matched or declared (D23). Releases are judged by the
series' quality profile (wanted qualities, sizes, upgrades over files and
the queue; D24). Nothing is grabbed automatically and
nothing is imported yet; no UI. Decisions D1 to D24, gotchas G1 to G3.

## Next
Step 7e: RSS sync and automatic search with season packs first (D10), the
blocklist (queue `blocklistMethod`, `history/failed`), and D23's leftovers
(indexer backoff, seed goals, last search times, round robin between
clients). Write its PLAN.md section first; upstream:
`Indexers/RssSyncService`, `IndexerSearch`, `Download/ProcessDownloadDecisions`,
`Blocklisting`, `DecisionEngine` (the RSS specifications).
