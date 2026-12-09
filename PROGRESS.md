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
Steps 10 (database performance, D34), 11 (import from Sonarr, D35; tested
on the owner's real Sonarr v4 database) and 12 (download folder cleanup,
D15; health checks, D36) are complete, with cutoff unmet search. Step 13,
connections (D37): 13a the providers, Discord and Webhook, Settings >
Connect; 13b1 the outbox, delivery and the first events (grab, import and
upgrade, series add and delete, health); 13b2 the other events (import
complete, episode file delete, manual interaction); 13c the Sonarr import
bringing connections over. Step 13 is complete. Next, in the order
agreed with the owner: language and indexer flag conditions (done, D27),
then delay profiles (step 14, D38, complete: the profiles, the delay with
pending releases, the queue, the tag API and the UI), then more download
clients (step 15, D39, complete: qBittorrent, SABnzbd with the usenet
grab, NZBGet). Next, in the order the owner chose: release profiles
(step 16a, D40, done: matching, the decision specifications, the API,
tag usage, Settings > Profiles and the Sonarr import), remote path
mappings (step 16b, D41, done: remapping client paths, the API, Settings
> Download Clients and the Sonarr import), renaming and organizing files
(step 16c: 16c1 naming settings done, D42: the `sonarr-organizer` name
builder, `/api/v5/settings/naming` with examples, Settings > Media
Management, the Sonarr import; 16c2 done, D43: imports and new series
folders named by the settings; 16c3 done, D44: the rename preview,
`RenameFiles` and `RenameSeries`, the Rename event, Organize), then
import lists (step 16d: 16d1 done, D45: the `sonarr-importlists` crate
with Sonarr, Custom and Plex RSS lists, `/api/v5/importlist`, Settings >
Import Lists, the Sonarr import; 16d2 done, D46: exclusions, their API
and UI, exclusion on series delete, the Sonarr import; 16d3 done, D47:
`ImportListSync` on its schedule and after a list changes, items
matched to TMDB and added with the list's options, tags on existing
series, the clean library and `/api/v5/settings/importlist`). Step 16d
is complete, and with it the owner's feature list (release profiles,
remote path mappings, renaming, import lists). Next: ask the owner what
comes next; a possible easy addition is TMDB lists with our own key
(a deviation from upstream's OAuth lists, so the owner decides first).
