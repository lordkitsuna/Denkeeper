# Feature research: what Sonarr, Radarr and Lidarr users ask for

Collected 2026-12-23 (after the D183 UX pass) to choose what Denkeeper
builds beyond upstream. The owner's order and choices are D184; this file
keeps the evidence.

Gathered by three read-only research agents from GitHub issues (sorted by 👍),
forums.sonarr.tv and Reddit (Reddit only through search summaries and mirrors;
reddit.com blocked the fetches). Each agent grepped Denkeeper for the feature
and dropped ones it already has. Counts are 👍 on the issue as the agents read
them; I did not re-check every link.

## Asked for in more than one of the three
| Request | Evidence | Effort | Denkeeper |
|---|---|---|---|
| Several versions of one item (4K + 1080p) | Sonarr #4551 (76), Radarr #1910 (72), Lidarr #729 (18) | large | yes, series and movies (D186) |
| Handle stalled downloads (fail, blocklist, search again) | Sonarr #958 (50), Radarr #5407 (29); Decluttarr, Cleanuparr, Swaparr exist only for this | medium | yes (D187) |
| Remove the download when its item is deleted | Radarr #3918 (54) | medium | yes, every library (D188) |
| Custom filters with OR, combined, as quick tabs | Sonarr #4987, #5044; Radarr #9365 | small–medium | OR yes (D189); one filter at a time |
| Dismiss or snooze health warnings | Radarr #7570, #11387 | small | yes (D190) |
| SSO / LDAP sign-in | Radarr #7047 (42) | medium–large | partial (trusted-proxy sign-in) |
| Prometheus `/metrics` | Radarr #4253 | small–medium | no |

## Sonarr
- Keep last N episodes / delete after watching: #314 (29, 100 comments). Medium.
- Hardlink-only import (fail instead of copying): #6260 (22). Small. Done (D191).
- Recycle bin page (browse, restore, empty): #1984 (22). Small–medium. Done (D191).
- Notification message templates: #328 (21). Medium.
- Unpack RAR downloads: #784 (21). Medium–large; may clash with pure-Rust rule.
- Custom formats compared reliably between release and file (upgrade loops): #5598 (22). Medium.
- Discover for TV: #5481, forum 16848 (11.9k views). Medium (movies have it).
- Pause/cancel all tasks ("panic button"): #1194 (8). Small. Done (D191).
- Health message says why a provider was disabled: #6836 (8). Small. Done (D191), indexers.
- RSS sync interval above 120 minutes: forums 5900 (11.7k views), 40433. Small. Done (D191).
- Override the query in interactive search: forum 41230, #332. Small–medium. Done (D191), series.
- Next/previous episode in interactive search: forum 39837. Small. Done (D191).
- Warn before leaving an unsaved form: #6102. Small. Done (D191).

## Radarr
- Choose an alternate/original title for display and folder: #1447 (67). Small–medium. Done (D191): pages, file names and new folders; an existing folder moves only through Edit's path or Move.
- Multi-part movies (cd1/cd2): #145 (33, 81 comments). Medium–large.
- Folder per collection: #153 (35, 292 comments). Medium; unsure whether a token covers it.
- Custom format condition on the indexer: #6697 (22). Small. Done (D191), series and movies.
- Skip movies on the user's streaming services (TMDB watch providers): #3333 (24). Medium.
- Fix a wrong TMDB match without re-adding: #355 (10). Medium.
- Blocklist a release straight from search results: #5911 (13). Small. Done (D191), series and movies.
- Preview a mass rename before it runs: #5566 (12). Small (the API preview exists). Done (D191).
- Library Import of nested folders: #1170 (12). Medium; Denkeeper has no movie Library Import page.
- Download trailers: #494 (32, won't fix upstream). Medium.

## Lidarr
- Single-file albums with a .cue sheet: #515 (58). Large. Done (D191): cut into per-track FLAC by downloads and Downloaded Albums Scan.
- Track/song mode: #3047 (45). Large; fights the album model.
- Artist aliases used in indexer searches: #3481 (39), #804 (29). Medium; partial (matching uses aliases, searches don't). Done (D191): a last tier of up to three alias searches.
- YouTube Music / Apple Music import lists: #1543 (28), #1766. Medium.
- Soulseek (slskd) client: #444 (27, 99 comments). Large.
- Full artist credit ("feat.") in tags: #1580 (20). Medium.
- Unmonitor singles already on an album: #1025 (13). Medium.
- Bulk monitor/unmonitor by release type on the artist page: #5409. Small. Done (D191).
- Paste a MusicBrainz URL into Add New: #5689 (11). Small. Done (D191): artist and release group links.
- DSD quality (.dsf/.dff): #4655 (12). Small (tags already read). Done (D191): quality 38, in no profile by default.
- Unknown/Cancelled/Withdrawn release statuses in metadata profiles: #3731, #3741. Small. Done (D191), with Expunged.
- Self-hosted MusicBrainz base URL: #5546. Small (`mb_client::with_base_url` exists, not in config). Done (D191): `musicbrainz_url`.
- Separate primary/secondary album type naming tokens: #1024, #3520. Small. Done (D191).
- Album-art grid for the artist index: #3708. Medium.
- Add artist/album from unmapped files; an Unmapped Files page: #2286, #2548. Medium.
- Artist folders by sort name: #590. Small. Done (D191): `{Artist SortName}`.

## Gaps in Denkeeper's own UI found by the D183 UX pass
- The album page has no interactive search, track file list or manual import (Lidarr's has all three).
- The Movies list has no sorting, filters, select mode or bulk editing (the Series list has them).
- A missing local poster shows the browser's broken image.
- Reloading the Series list after a select-mode action shows the browser's 405 page.
