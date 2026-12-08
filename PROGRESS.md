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
yet" (D29, D30). Decisions D1 to D37, gotchas G1 to G4.

## Next
Step 10, the database performance pass (PLAN.md, D34): 10a measured the
baseline (`docs/db-performance.md`), 10b fixed plans and indexes, 10c history paging, 10d display
columns on episodes, 10e the Wanted lists in SQL, 10f the series list, 10g cutoff unmet;
every bench case is within budget. 10h slimmer history rows,
10i the history archive. Step 10 is complete. Next: step 11, importing
from Sonarr's SQLite database (D35): 11a reads it, 11b plans it (dry run), 11c
applies the settings, 11d the library, 11e indexers and download
clients, 11f `--import-sonarr` on the command line, 11g the
Settings > Import page: step 11 is complete. Tested on the owner's real
Sonarr v4 database (528 series): the reader names its columns, the plan
no longer doubles a year in the title, and only rows that do something
are reported as not imported; episodes match by a unique title first;
a stale TMDB id is found again by TVDB or IMDb id. Cutoff unmet search
is done (`CutoffUnmetEpisodeSearch`, "Search All" on its page). Step 12,
download folder cleanup (D15): 12a the read-only list, 12b the
Activity > Cleanup page and removal, 12c1 health checks (D36), 12c2
D15's folder checks: step 12 is complete. Step 13, connections (D37):
13a the providers, Discord and Webhook, Settings > Connect; 13b1 the
outbox, delivery and the first events. Next: 13b2, the other events.
13a the providers, Discord and Webhook, Settings > Connect. Next: 13b,
delivering events.
D15's folder checks: step 12 is complete. Next: the later steps
(PLAN.md): more download clients, notifications, delay profiles.
Activity > Cleanup page and removal. Next: 12c, the health checks.
