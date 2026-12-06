# Progress

## State
Steps 0 to 4 are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and the
API v5 command endpoints behind API key auth, runs a persistent command queue,
and has the library schema: series, episodes as content without numbers,
orderings with merged and split entries, files with coverage (D13, D14). Nothing
fills the library yet; there is no metadata client, parser or UI. Decisions D1 to
D15 and gotchas G1, G2 in docs/DECISIONS.md.

## Next
PLAN.md step 5, TMDB metadata. Expand its PLAN.md section first. Scope: a
user-supplied TMDB key (config and later UI; D13), a TMDB client on rustls with
rate limiting and attribution text kept for the About page, series search and
details, refresh as a command that creates and updates episodes, the TMDB aired
ordering and episode-group orderings, and series/episode external ids (TVDB ids
via TMDB `external_ids`), never deleting an episode that has a file; then the
read routes `GET /api/v5/series`, `/api/v5/series/{id}`, `/api/v5/episode` and
`/api/v5/series/lookup`, contract-tested like the command routes. Tests must not
call TMDB: record fixtures. Open question: none.
