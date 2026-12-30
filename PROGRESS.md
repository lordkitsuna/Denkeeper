# Progress

## State
Steps 0 to 24 of `PLAN.md` are done (2026-12-25). Decisions D1 to D227,
gotchas G1 to G8 (`docs/DECISIONS.md`); one `HISTORY.md` entry per finished
step or fix.

Denkeeper is one program for TV (Sonarr's API v5), movies (Radarr's API v3,
D98) and music (Lidarr's API v1, D177) on PostgreSQL 19, behind a reverse
proxy on a Unix socket or over TCP. What it does:
- **Libraries.** Series from TMDB on the user's key, with every ordering
  kept side by side (aired, episode groups, XEM scene numbering; D14, D77);
  movies from TMDB with collections, alternative titles and certification
  (D99, D155, D157); artists, albums and tracks from MusicBrainz or a
  mirror (D177, D191). Several versions of a series or movie, each searched,
  imported and renamed on its own (D186). Root folders, tags, auto tagging,
  monitoring and editing per library.
- **Finding releases.** Newznab and Torznab indexers shared between the
  libraries (D129); RSS sync, automatic and interactive searches, pushed
  releases; each program's decision rules: quality profiles, custom formats,
  delay and release profiles, the blocklist, pending releases (D24 to D27,
  D38, D40, D133, D177). Season searches take the whole season before its
  episodes (D195). Failing indexers back off (D26).
- **Downloads.** Transmission, qBittorrent, SABnzbd, NZBGet, Deluge,
  rTorrent and the blackholes, shared between the libraries (D22, D39,
  D80 to D82, D130); the queue, failed and stalled downloads (D187),
  remote path mappings, Activity > Cleanup for what the library no longer
  needs, paged with Clean All, and of downloads a deleted item leaves
  (D15, D188, D197).
- **Importing files.** Finished downloads, manual import and disk scans for
  every library; each program's naming, renames and moves; extra files,
  metadata consumers (Kodi, Emby, Plex and others), music tags written,
  cue sheet albums cut into FLAC tracks (D28, D42 to D44, D142, D177,
  D191); the recycle bin (D54).
- **Lists and connections.** Import lists for all three with their
  exclusions (D45 to D47, D160, D177); Discord, Telegram, Emby / Jellyfin
  and Webhook connections through a durable outbox (D37, D83, D84).
- **Moving in.** Imports of Sonarr, Radarr and Lidarr databases on one page
  with their progress, the library added in the background (D35, D176,
  D177, D194); Music > Library Import for music that was never in Lidarr,
  album by album: MusicBrainz releases or local albums, moved, renamed,
  tagged and given covers, copies listed on Cleanup; the Albums view
  (D196, D198); Series > Library Import for series folders (D65, D66).
- **The web UI**, rendered on the server (D29): every page of the three
  programs, live updates, themes (D125), custom filters (D110, D189),
  sign-in with lockout and trusted-proxy sign-in (D29, D180).
- **Running it.** Daily log files with a compressed archive (D33), the
  database log (D124), health checks that can be dismissed (D190),
  backups and restores (D60, D61), scheduled tasks that can be paused
  (D191), dry run mode sandboxed by Landlock and proved at start (D178,
  D194). Install and usage guides: `docs/install.md`, `docs/usage.md`.

Audits found and fixed: D179 to D182, D192; the duplication audit, D200;
the behaviour audit, D201 to D203; the data safety audit, D204 to D207;
the audit of D216 to D224, D225 to D227 (open: RSS and import still
place an absolute-numbered title by aired position in a series of several
seasons); a UX pass: D183, D185.

## Next
- More findings from the owner's install on their own server, as they come
  (step 22 is where they've gone so far).
- Music > Library Import on the owner's own music, which was never in
  Lidarr (so the Lidarr import has only been tested on Lidarr's schema
  with made-up rows; a real `lidarr.db` would be checked if one comes).
- No Sonarr v3 layer (D2: v5 only, by the owner's choice).
