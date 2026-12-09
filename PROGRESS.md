# Progress

## State
Steps 0 to 7h and 8a to 8f are done: the web UI covers every sidebar page but System > Events. Step 9: daily log files, archived after 7 days into `log/archive.log.zst` (one zstd frame per day; D33). `sonarr-rs` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring),
`/api/v5/parse`, download clients, indexers, the queue, interactive release
search and grabbing, history, quality definitions and quality profiles. It refreshes series from TMDB with the
user's own key. `sonarr-parser` ports upstream's parser; `sonarr-matching`
reads a release in every ordering (D21). Transmission is polled every minute
into `tracked_downloads` (D22). Newznab and Torznab indexers (the owner's
Jackett) answer searches; a grab goes to Transmission and is recorded with
its episodes, matched or declared (D23). Releases are judged by the
series' quality profile (wanted qualities, sizes, upgrades over files and
the queue; D24). RSS sync runs every 15 minutes and the search commands
(episode, season, series, missing) grab on their own, anime seasons packs
first (D10, D25). Failed downloads are blocklisted and searched again;
failing indexers back off (D26). Custom formats (group, title, source,
resolution, size, release type) score releases per profile (D27). Finished
downloads are imported into the series folders (hardlink for torrents),
replacing upgraded files, with each file's outcome kept so a download leaves
the queue once nothing needs the user; `RescanSeries` finds files already on
disk (D28). The web UI has its shell: forms sign-in (first account at
start, lockout, sessions in the database), the layout, the series index,
series details (monitoring, refresh and searches), edit, delete and add
from TMDB, the queue (live progress, remove and blocklist), history and
blocklist, the Wanted lists (missing, cutoff unmet; with their API
routes), settings for root folders, sign-in, the account, the API key, indexers,
download clients, quality profiles, quality titles and custom formats; pages go through the API in process where it has a shape (D30); other pages show "not built
yet" (D29, D30). Decisions D1 to D47, gotchas G1 to G4.

## Next
The owner's review (2026-12-09) set the order of work, one stacked PR
each on top of #83 (import list sync, which includes the review's three
sync fixes): `/api/v5/parse` scoring custom formats (done, this PR);
next, keep one HTTP client per download client and indexer until its
settings change (now rebuilt on every poll, grab, search and cleanup, so
qBittorrent signs in every minute); then series pages looking up the one
series by its slug instead of loading the library (11 places in
`src/ui/`); then series delete with `deleteFiles=true` and path change
with `moveFiles=true` (both answer 400 now); then `/episodefile`,
`/queue/grab/{id}`, `/series/editor`; then the missing `/settings/*`
(general, mediamanagement, indexer, downloadclient, ui). Later:
`/diskspace`, `/filesystem`, `/language`, `/history/episode`,
`/manualimport`, `/system/backup`, restart and shutdown; a v3 layer (D2)
for Prowlarr, Overseerr and the rest. TMDB lists with our own key stay an
owner decision.
