# Progress

## State
Steps 0 to 7b are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring),
`/api/v5/parse`, download clients and the queue. It refreshes series from
TMDB with the user's own key. `sonarr-parser` ports upstream's parser (1,692
upstream cases pass); `sonarr-matching` reads a release in every ordering
(D21). Transmission is the first download client: a scheduler polls it every
minute into `tracked_downloads`, matches what it holds and works out each
download's state (D22). Nothing is grabbed or imported yet; no UI.
Decisions D1 to D22, gotchas G1 to G3.

## Next
Step 7c: indexers, Torznab first (the owner uses Jackett), then Newznab;
RSS sync, release search and the decision engine with packs first (D10),
grabbing into the download client, history and the blocklist. Grabs carry
their declared contents (D14). Write its PLAN.md section first from "Later
steps"; upstream: `Indexers/Torznab`, `Indexers/Newznab`, `DecisionEngine`,
`Download/DownloadService`, `History`, `Blocklisting`.
