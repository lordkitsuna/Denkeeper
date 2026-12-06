# Progress

## State
Steps 0 to 5e and 6a are done. `sonarr-rs` needs PostgreSQL 19 and serves,
behind API key auth: `/ping`, commands, root folders, series (list, get,
lookup, add, edit, delete, season monitoring) and episodes (list, get,
monitoring). It refreshes series from TMDB with the user's own key. The new
`sonarr-parser` crate runs upstream's regexes unchanged (D20) and parses
quality and languages, passing all of upstream's quality, language and ISO
test cases that don't need title parsing. Decisions D1 to D20, gotchas G1 to G3.

## Next
PLAN.md step 6b, title and episode parsing (`Parser.cs`, release group, scene
checks, validation). Expand its PLAN.md section first; convert the remaining
fixtures with `corpus/convert.py`, then port `Parser.cs` and run the 19
language cases deferred to it (`corpus/DIFFERENCES.md`).
