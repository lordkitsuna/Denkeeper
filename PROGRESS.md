# Progress

## State
Steps 0 to 7c are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring),
`/api/v5/parse`, download clients, indexers, the queue, interactive release
search and grabbing, and history. It refreshes series from TMDB with the
user's own key. `sonarr-parser` ports upstream's parser; `sonarr-matching`
reads a release in every ordering (D21). Transmission is polled every minute
into `tracked_downloads` (D22). Newznab and Torznab indexers (the owner's
Jackett) answer searches; a grab goes to Transmission and is recorded with
its episodes, matched or declared (D23). Nothing is grabbed automatically and
nothing is imported yet; no UI. Decisions D1 to D23, gotchas G1 to G3.

## Next
Step 7d (in progress on `feat/quality-profiles`): quality definitions and
profiles, profile-based decisions (PLAN.md, D24). Then 7e: RSS sync,
automatic search with packs first, the blocklist and D23's leftovers.
