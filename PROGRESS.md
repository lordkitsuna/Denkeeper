# Progress

## State
Steps 0 to 5a are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and the
API v5 command endpoints behind API key auth, runs a persistent command queue,
has the library schema (D13, D14), and can refresh a series from TMDB with the
user's own key (`RefreshSeries`): episodes, the aired ordering and every TMDB
episode-group ordering, TVDB/IMDb ids. There is still no way to add a series
through the API and no UI. Decisions D1 to D15, gotchas G1 to G3.

## Next
PLAN.md step 5b, series and episode read routes. Expand its PLAN.md section
first. Scope: `GET /api/v5/series`, `/api/v5/series/{id}`,
`/api/v5/episode?seriesId=` (and `episodeIds`, `seasonNumber` filters as
upstream), `/api/v5/episode/{id}`, `/api/v5/series/lookup?term=` (TMDB search;
`tmdb:`/`tvdb:` prefixes as upstream). Map the library onto `SeriesResource`
(`seasonType` = display ordering kind, `seasonTypes` from all orderings,
seasons from the display ordering, statistics from coverage) and
`EpisodeResource` (display numbers, `tvdbId` from episode external ids when
present). Read upstream's `Sonarr.Api.V5/Series` and `Episodes` controllers and
mappers first. Contract-test every response against the spec. Then adding a
series (`POST /api/v5/series`) is the step after.
