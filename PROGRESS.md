# Progress

## State
Steps 0 to 7a are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring) and
`/api/v5/parse`. It refreshes series from TMDB with the user's own key.
`sonarr-parser` ports upstream's parser (1,692 upstream cases pass);
`sonarr-matching` finds the series and reads a release in every ordering,
choosing by evidence and flagging defaults as ambiguous (D21). Nothing
downloads yet; no UI. Decisions D1 to D21, gotchas G1 to G3.

## Next
The rest of D14's evidence (declared contents from the grab override,
release group history, the review list) needs downloads to exist, so the
next step is the download lifecycle (D8): tracked downloads as persistent
state, and the first download clients. Write its PLAN.md section first from
PLAN.md's "Later steps" and FINDINGS.md's "Queue items stuck on already
imported", and confirm the client order with the owner.
