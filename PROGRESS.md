# Progress

## State
Steps 0 to 5b are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and
API v5 commands, series, episodes and series lookup behind API key auth, runs a
persistent command queue, and refreshes series from TMDB with the user's own
key. Reads show the display ordering's numbers (D14, D16); lookup answers 503
without a TMDB key. There is still no way to add a series through the API and
no UI. Decisions D1 to D16, gotchas G1 to G3.

## Next
PLAN.md step 5c, adding series and series writes. Expand its PLAN.md section
first: read upstream's `SeriesController` POST/PUT/DELETE, `AddSeriesService`
and its validators, decide the quality-profile and root-folder questions there,
then contract-test every new response.
