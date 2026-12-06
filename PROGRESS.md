# Progress

## State
Steps 0 to 6b are done. `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring) and episodes (list, get, monitoring).
It refreshes series from TMDB with the user's own key. `sonarr-parser` is a
complete port of upstream's release parser (titles, paths, quality,
languages, release groups) running upstream's regexes unchanged (D20) and
passing all 1,692 converted upstream test cases. Nothing yet matches a parse
to library episodes. Decisions D1 to D20, gotchas G1 to G3.

## Next
Matching (PLAN.md "Later steps", D14): from a parsed release to library
episodes through orderings, evidence and user-declared contents, including
multi-part seasons and upstream's `ParsingService` and
`ValidateParsedEpisodeInfo` (its fixture waits there, see
`crates/sonarr-parser/corpus/DIFFERENCES.md`). Write its PLAN.md section
first and confirm the step order with the owner.
