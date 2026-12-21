# Progress

## State
Steps 0 to 7h and 8a to 8f are done: the web UI covers every sidebar page, in the light, dark or browser theme the UI settings pick (D125). Step 9: daily log files, archived after 7 days into `log/archive.log.zst` (one zstd frame per day; D33). `denkeeper` needs PostgreSQL 19 and serves, behind
API key auth: `/ping`, commands, root folders, series (list, get, lookup,
add, edit, delete, season monitoring), episodes (list, get, monitoring),
`/api/v5/parse`, download clients, indexers, the queue, interactive release
search and grabbing, history, quality definitions and quality profiles. It refreshes series from TMDB with the
user's own key. `denkeeper-parser` ports upstream's parser; `denkeeper-matching`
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
yet" (D29, D30). Decisions D1 to D120, gotchas G1 to G5.

## Next
The owner's review list (2026-12-09) is done: import list sync fixes,
`/api/v5/parse` scoring, kept client connections (D48), series pages by
slug, moving and deleting series folders (D49), `/api/v5/episodefile`
(D50), `/queue/grab` (D51), `/series/editor` (D52), indexer and download
client settings (D53), media management with the recycle bin (D54), UI
settings (D55), general settings (D56), disk space and file system browsing (D57), languages (D58), episode history, restart and shutdown (D59), backups with an optional
`pg_dump` (D60) and restoring them (D61), manual import's listing and
reprocessing (D62), its command (D63) and its page (D64), importing series on disk
(D65, D66), series images (D67), the downloads-folder scan (D68): extra files (D69), the metadata consumers' API (D70), Kodi NFOs and series images (D71) with their settings page (D72), TMDB's cast, season posters and episode stills and ratings kept (D73) and written into the NFOs and images (D74), the calendar feed (D75), pushed releases (D76), XEM scene numbering (D77), searching by it (D78) and XEM's scene names (D79), the Deluge (D80), rTorrent (D81) and blackhole (D82) clients, Telegram (D83) and Emby / Jellyfin (D84); renamed to Denkeeper (D85) with the Ember theme (D86); extras already on disk (D87) and recycled with vanished episode files (D88), source folders deleted after imports (D89), season and episode images in the API (D90), Roksbox, WDTV and Plex metadata (D91), the settings options pages (D92), media management folders, dates, permissions and rescans (D93) and decisions (D94), rejected extensions with Fail Downloads (D95) script import (D96) and the outbound proxy (D97). The owner's leftovers (2026-12-15) are done. Movies (Radarr), PLAN.md step 17 (D98): 17b1 done (movie tables, TMDB movies; D99), 17b2 done (movie qualities; D100), 17b3 done (the first `/api/v3` routes; D101), 17c done (the Movies pages; D102), 17d1 done (editing movie qualities and profiles; D103), 17d2 done (movie custom formats; D104), 17d3 done (movie delay and release profiles; D105), 17e1 done (Radarr's quality parser; D106), 17e2 done (Radarr's title parser; D107). Step 18 (D108, the Sonarr UI's missing tools) runs first, by the owner's choice: 18a done (Wanted air dates), 18b1 done (the series index's views, filters and sorting; D109), 18b2 done (custom filters; D110), 18b3 done (the series table's columns; D111), 18c1 done (series details: files, seasons, links; D112), 18c2 done (episode details, series history; D113), 18c3 done (interactive search; D114), 18d1 done (Season Pass API; D115), 18d2 done (series select mode; D116), 18e done (calendar views; D117), 18f1 done (queue tools; D118), 18f2 done (history and blocklist tools; D119), 18f3 done (Wanted tools; D120), 18g1 done (Settings > Tags; D121), 18g2a done (auto tagging rules and API; D122), 18g2b done (auto tagging on the Tags page; D123), 18g3 done (the database log, System > Events; D124), 18h done (the UI settings' style in use; D125). Step 18 is done. 17e3 done (Radarr's languages and language parser; D126), 17e4a done (movie translations, Radarr's clean titles; D127), 17e4b done (matching a release to a movie; D128), 17f1 done (indexers per library, linked; D129), 17f2 done (download clients per library, linked; D130), 17f3 done (connections per library, linked; D131), 17f4 done (the settings pages list each linked provider once, a checkbox per library; D132), 17g1 done (judging a movie release; D133), 17g2 done (movie searches; D134), 17g3a done (grabbing a movie; D135), 17g3b done (movie history and blocklist; D136), 17g3c done (pending and pushed movie releases; D137), 17g4a done (tracked movie downloads and the queue's reads; D138), 17g4b done (failed movie downloads, queue removal and grabs, MoviesSearch; D139), 17g4c done (RSS sync for movies, the missing movie search; D140), 17h1 done (movie files, Radarr's naming, the cutoff unmet search; D141), 17h2 done (importing finished movie downloads; D142), 17h3a done (renaming movie files; D143), 17h3b done (the movie disk scan; D144), 17h3c done (moving movie folders; D145), 17h4a done (movie subtitles and other extras; D146), 17h4b1 done (movie covers and credits; D147), 17h4b2 done (metadata consumers per library; D148), 17h4b3 done (Kodi's movie NFOs and images; D149), 17h4b4 done (the other consumers' movie files, existing metadata files; D150), 17h5a done (manual import for movies: the API and commands; D151), 17h5b done (the pages: movie manual import, movie naming, the movie's file; D152), 17i1 done (the movie editor, a new movie's refresh and search, the shows' searches after an add; D153), 17i2 done (the movie calendar, its iCal feed, the movies' Wanted lists; D154), 17i3 done (alternative titles, the certification country; D155). Found then: series and movies were never refreshed on a schedule; fixed (D156). 17i4a done (movie collections kept, refreshed and edited; D157), 17i4b done (monitored collections adding their movies, Movies > Collections; D158). 17i5a done (movie import list exclusions; D159), 17i5b1 done (movie import lists stored and served; D160), 17i5b2 done (the movie list sync; D161), 17i5b3a done (discover's API; D162), 17i5b3b done (Settings > Movies > Import Lists; D163), 17i5b4 done (Movies > Discover; D164), 17i5b5 done (the TMDb lists; D165), 17i5b6a done (Radarr's notification messages; D166), 17i5b6b done (movie notices queued; D167), 17i5b7 done (health for movies; D168), 17i5b8a done (Radarr's system routes; D169), 17i5b8b1 done (filesystem, download client settings, path mappings, languages, flags; D170), 17i5b8b2 done (the host, UI and media management settings; D171), 17i5b8c done (custom filters, parse, movie import and folder; D172). Next: 17i5b8d, auto tagging for movies. No v3 layer (D2: v5 only, by the owner's choice).
