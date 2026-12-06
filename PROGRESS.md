# Progress

## State
Steps 0 to 5d are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and
API v5 commands, root folders, series (list, get, add, delete, lookup) and
episode reads behind API key auth, runs a persistent command queue, and
refreshes series from TMDB with the user's own key. Adding a series commits
the series, its choices and its refresh together; the first successful
refresh applies the choices (D18). No UI yet. Decisions D1 to D18, gotchas
G1 to G3.

## Next
PLAN.md step 5e, editing series and monitoring. Expand its section first:
read upstream's `SeriesController.UpdateSeries` and `UpdateSeasonMonitored`,
`Series.ApplyChanges`, `SeriesEditedService`, `SeriesSeasonTypeValidator`, and
`EpisodeController` PUT routes, then contract-test every new response.
