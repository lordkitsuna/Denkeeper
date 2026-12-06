# Progress

## State
Steps 0 to 5c are done. `sonarr-rs` needs PostgreSQL 19, serves `/ping` and
API v5 commands, root folders, series and episode reads and series lookup
behind API key auth, runs a persistent command queue, and refreshes series
from TMDB with the user's own key. Root folder disk details are read with a
time limit; series find their root folder by path (D17). There is still no
way to add a series through the API and no UI. Decisions D1 to D17, gotchas
G1 to G3.

## Next
PLAN.md step 5d, adding and deleting series. The section is written; read
upstream's `AddSeriesService`, `SeriesScannedHandler`, `EpisodeMonitoredService`
and `EpisodeRepository.SetMonitored` again before coding. Then 5e (editing).
