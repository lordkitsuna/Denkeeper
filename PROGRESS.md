# Progress

## State
Steps 0 to 5e are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring) and episodes (list, get, monitoring).
It runs a persistent command queue and refreshes series from TMDB with the
user's own key. A v5 client can now manage a library end to end; nothing
downloads yet and there is no UI. Decisions D1 to D19, gotchas G1 to G3.

## Next
Pick the next step from PLAN.md's "Later steps" with the owner; the natural
order is the release-title parser and its test corpus (ported from upstream's
`NzbDrone.Core.Test/ParserTests`), which matching, search and import all need.
Write its PLAN.md section first.
