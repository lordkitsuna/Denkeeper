# Decisions

Each entry: the decision, why, and what it rules out. Newest at the bottom.
After the index, the gotchas (`G1`, ...) have their own section; the
decisions (`D1`, ...) follow in number order. A new gotcha goes at the
end of its section, a new decision at the end of the file.

## Index

One line per entry, in the file's order. Kept in step by hand: a new
entry adds its line, and an entry that amends an earlier one adds
"amended by" to that one's line here as well as an "Amended by" line
at its end. This prints nothing while every heading has its line:
`diff <(grep -oE '^##+ [DG][0-9]+\.' docs/DECISIONS.md | grep -oE '[DG][0-9]+') <(grep -oE '^- [DG][0-9]+\.' docs/DECISIONS.md | grep -oE '[DG][0-9]+')`

Gotchas:

- G1. Don't use `Router::nest` for the URL base (2026-12-06)
- G2. Cascades are checked step by step, not per statement (2026-12-06)
- G3. rustls deprecates ring's provider (2026-12-06), amended by D208
- G4. Generic plans can't use an index for optional filters (2026-12-07)
- G5. A new migration file doesn't rebuild the migrator (2026-12-16), amended 2026-12-30
- G6. `psql --single-transaction` commits whatever came before EOF (2026-12-26)
- G7. A `pg_restore` script resets the session's timeouts (2026-12-27)
- G8. Constraint names are matched in code (2026-12-27)

Decisions:

- D1. License: GPL-3.0-only (2026-12-06)
- D2. API compatibility target: Sonarr API v5 only (2026-12-06), amended by D98, amended by D230, amended by D232
- D3. Database: PostgreSQL 19 only (2026-12-06)
- D4. Listeners: Unix socket first, TCP HTTP/1.1 fallback (2026-12-06)
- D5. Web UI: server-rendered with axum, minimal JS (2026-12-06)
- D6. State is persistent and explicit (2026-12-06)
- D7. Pure Rust where reasonable (2026-12-06)
- D8. A download whose files are all handled leaves the queue (2026-12-06), amended by D212
- D9. Database stack details (2026-12-06)
- D10. Season searches try packs first, for every series type (2026-12-06)
- D11. API key: generated, stored in the database, overridable (2026-12-06)
- D12. API v5 conventions (2026-12-06)
- D13. Metadata: TMDB by default, TVDB optional, both on the user's own key (2026-12-06)
- D14. Episodes are content; orderings are labels; the release picks the ordering (2026-12-06)
- D15. Download folder cleanup from tracked downloads (2026-12-06), amended by D214, amended by D233
- D16. Library reads in API v5 (2026-12-06)
- D17. Root folders (2026-12-06)
- D18. Adding and deleting series (2026-12-06), amended by D153, D213
- D19. Editing series and monitoring (2026-12-06)
- D20. Release parsing on upstream's regexes (2026-12-06)
- D21. Matching reads a release in every ordering (2026-12-06)
- D22. Download clients and tracked downloads (2026-12-06)
- D23. Indexers, interactive search and grabbing (2026-12-06)
- D24. Quality profiles and the decision engine (2026-12-06)
- D25. RSS sync and automatic search (2026-12-06)
- D26. Blocklist, failed downloads and indexer backoff (2026-12-07)
- D27. Custom formats (2026-12-07)
- D28. Import and disk scan (2026-12-07), amended by D43
- D29. Web UI: askama, forms sign-in, sessions in the database (2026-12-07)
- D30. UI pages use the API in process (2026-12-07)
- D31. Latest stable Rust, never nightly (2026-12-07)
- D32. How sonarr-rs names itself in `/api/v5/system/status` (2026-12-07)
- D33. Log files and `archive.log.zst` (2026-12-07), amended by D124
- D34. The schema answers to our access paths, not Sonarr's (2026-12-07)
- D35. Importing an existing Sonarr database (2026-12-08), amended by D206
- D36. Health checks run on request (2026-12-08)
- D37. Connections (2026-12-08)
- D38. Delay profiles (2026-12-08), amended by D205
- D39. More download clients (2026-12-09)
- D40. Release profiles (2026-12-09)
- D41. Remote path mappings (2026-12-09)
- D42. Naming settings (2026-12-09)
- D43. Naming on import and for new series (2026-12-09)
- D44. Renaming files (2026-12-09)
- D45. Import lists, the lists themselves (2026-12-09)
- D46. Import list exclusions (2026-12-09)
- D47. The import list sync (2026-12-09)
- D48. Download client and indexer connections are kept (2026-12-09)
- D49. Moving and deleting series folders (2026-12-09)
- D50. `/api/v5/episodefile` (2026-12-09)
- D51. Grabbing a held release now (2026-12-09)
- D52. `/api/v5/series/editor` (2026-12-09)
- D53. Indexer and download client settings (2026-12-09), amended by D191
- D54. Media management settings and the recycle bin (2026-12-09)
- D55. UI settings (2026-12-09)
- D56. General settings (option B) (2026-12-09), amended by D60, D97, D201, D206
- D57. Disk space and file system browsing (2026-12-14)
- D58. Language listing (2026-12-14)
- D59. Restart and shutdown (2026-12-14)
- D60. Backups, with an optional database dump (2026-12-14), amended by D206
- D61. Restoring a backup, the database at the next start (2026-12-14), amended by D124, D204, D206, D207
- D62. Manual import: listing and reprocessing (2026-12-15)
- D63. Manual import: the `ManualImport` command (2026-12-15)
- D64. Manual import in the UI (2026-12-15)
- D65. Importing series already on disk: the API (2026-12-15), amended by D214
- D66. Add > Library Import in the UI (2026-12-15)
- D67. Series images kept on disk (2026-12-15)
- D68. The downloads-folder scan: `DownloadedEpisodesScan` (2026-12-15)
- D69. Extra files: subtitles and others (2026-12-15)
- D70. Metadata consumers: the provider API (2026-12-15)
- D71. Kodi (XBMC) / Emby metadata files (2026-12-15), amended by D74
- D72. The metadata settings page (2026-12-15)
- D73. More TMDB data for metadata files (2026-12-15)
- D74. Cast, ratings, season posters and episode thumbs in Kodi files (2026-12-15)
- D75. The calendar feed (2026-12-15)
- D76. Pushed releases (2026-12-15)
- D77. Scene numbering from TheXEM (2026-12-15), amended by D215
- D78. Searching by scene numbers (2026-12-15)
- D79. XEM's scene names (2026-12-15)
- D80. Deluge (2026-12-15)
- D81. rTorrent (2026-12-15)
- D82. Torrent and Usenet Blackhole (2026-12-15)
- D83. Telegram (2026-12-15)
- D84. Emby / Jellyfin (2026-12-15)
- D85. Renamed to Denkeeper (2026-12-15)
- D86. The Ember theme (2026-12-15), amended by D125
- D87. Extra files already on disk (2026-12-15)
- D88. Extras of episode files gone from disk (2026-12-15)
- D89. Deleting source folders after an import (2026-12-15), amended by D212
- D90. Season and episode images in the v5 API (2026-12-15)
- D91. Roksbox, WDTV and Plex metadata (2026-12-16)
- D92. Options pages for the settings resources (2026-12-16)
- D93. Media management: folders, dates, permissions, rescans (2026-12-16), amended by D201
- D94. Media management: decisions (2026-12-16)
- D95. Rejected file extensions and Fail Downloads (2026-12-16)
- D96. Script import (2026-12-16), amended by D202
- D97. The outbound proxy (2026-12-16)
- D98. Movies beside shows (Radarr) (2026-12-16), amended by D232
- D99. Movie metadata from TMDB (2026-12-16), amended by D127
- D100. Movie qualities (2026-12-16)
- D101. The first Radarr API v3 routes (2026-12-16)
- D102. The Movies pages (2026-12-16)
- D103. Editing movie qualities and profiles (2026-12-16)
- D104. Movie custom formats (2026-12-16), amended by D207
- D105. Movie delay and release profiles (2026-12-16)
- D106. Radarr's quality parser (2026-12-16)
- D107. Radarr's title parser (2026-12-16)
- D108. Sonarr's UI tools before the movie work goes on (2026-12-16)
- D109. The series index's views, filters and sorting (2026-12-16)
- D110. Custom filters (2026-12-16)
- D111. The series table's columns (2026-12-16)
- D112. Series details: files, seasons and links (2026-12-16)
- D113. Episode details and series history (2026-12-16)
- D114. Interactive search (2026-12-16)
- D115. Season Pass (2026-12-16)
- D116. Series select mode (2026-12-16)
- D117. Calendar views (2026-12-17)
- D118. Queue tools (2026-12-17)
- D119. History and blocklist tools (2026-12-17)
- D120. Wanted tools (2026-12-17)
- D121. Settings > Tags (2026-12-18)
- D122. Auto tagging (2026-12-18)
- D123. Auto tagging on the Tags page (2026-12-18)
- D124. The database log and System > Events (2026-12-18)
- D125. The UI settings' style in use (2026-12-19)
- D126. Radarr's languages and language parser (2026-12-19)
- D127. Movie translations and Radarr's clean titles (2026-12-19)
- D128. Matching a release to a movie (2026-12-19)
- D129. Indexers per library, linked (2026-12-19), amended by D214
- D130. Download clients per library, linked (2026-12-19), amended by D131, D215
- D131. Connections per library, linked (2026-12-19)
- D132. One settings entry per linked provider (2026-12-19), amended by D212
- D133. Judging a movie release (2026-12-19), amended by D141
- D134. Searching for a movie (2026-12-20)
- D135. Grabbing a movie (2026-12-20)
- D136. Movie history and blocklist (2026-12-20)
- D137. Pending and pushed movie releases (2026-12-20)
- D138. Tracked movie downloads and the movie queue (2026-12-20)
- D139. Failed movie downloads, queue removal and MoviesSearch (2026-12-20)
- D140. RSS sync for movies and the missing movie search (2026-12-20)
- D141. Movie files and Radarr's naming (2026-12-20)
- D142. Importing finished movie downloads (2026-12-20), amended by D202
- D143. Renaming movie files (2026-12-20)
- D144. The movie disk scan (2026-12-20)
- D145. Moving movie folders (2026-12-20)
- D146. Movie extras (2026-12-20)
- D147. Movie covers and credits (2026-12-20)
- D148. Metadata consumers per library (2026-12-20), amended by D229
- D149. Kodi's movie files (2026-12-20)
- D150. The other movie consumers and existing metadata (2026-12-20)
- D151. Manual import for movies (2026-12-20)
- D152. The movie pages for files, manual import and naming (2026-12-20)
- D153. The movie editor and searches after an add (2026-12-20), amended by D213
- D154. The movie calendar, its feed and Wanted (2026-12-20)
- D155. Alternative titles and the certification country (2026-12-20)
- D156. Scheduled library refreshes (2026-12-20)
- D157. Movie collections (2026-12-20)
- D158. Monitored collections add their movies (2026-12-21)
- D159. Movie import list exclusions (2026-12-21)
- D160. Movie import lists (2026-12-21)
- D161. The movie list sync (2026-12-21), amended by D214
- D162. Discover (2026-12-21)
- D163. The movie list pages (2026-12-21)
- D164. Movies > Discover (2026-12-21)
- D165. The TMDb lists (2026-12-21)
- D166. Radarr's notification messages (2026-12-21)
- D167. Movie notices queued (2026-12-21)
- D168. Health for movies (2026-12-21)
- D169. Radarr's system routes (2026-12-21), amended by D170
- D170. Radarr's shared settings routes (2026-12-21)
- D171. Radarr's host, UI and media management settings (2026-12-21)
- D172. Radarr's parse, movie import, folder and custom filters (2026-12-21)
- D173. Auto tagging for movies (2026-12-21)
- D174. The movies' auto tagging rules on Settings > Tags (2026-12-21)
- D175. Movies on the Calendar and Wanted pages (2026-12-21)
- D176. Importing a Radarr database (2026-12-21), amended by D206
- D177. Music beside shows and movies (Lidarr) (2026-12-21), amended by D205, D206, D213
- D178. Dry run mode (2026-12-22), amended by D215
- D179. The code audit's fixes (2026-12-22)
- D180. The audit's leftovers (2026-12-22), amended by D181
- D181. The final audit's fixes (2026-12-22), amended by D182, D208
- D182. The by-library audit's fixes (2026-12-22)
- D183. A UX pass over the web UI (2026-12-23)
- D184. The feature program after the UX pass (2026-12-23)
- D185. The UX pass's gaps closed (2026-12-23)
- D186. Versions: their own tables beside the main ones (2026-12-23), amended by D205, D213
- D187. Stalled downloads failed as failed ones (2026-12-23)
- D188. A deleted item's downloads removed as Cleanup removes them (2026-12-23), amended by D212, D216
- D189. OR in custom filters: groups of rows (2026-12-23)
- D190. Health issues dismissed or snoozed (2026-12-23)
- D191. The small wins (2026-12-23), amended by D192, D214, D216
- D192. The fourth audit's fixes (2026-12-23), amended by D208
- D193. Contributor documents for a public repository (2026-12-24)
- D194. Findings from installing on a real server (2026-12-25), amended by D214
- D195. A season search grabs the season before its episodes (2026-12-25)
- D196. Music > Library Import reviews folders before adding (2026-12-25), amended by D198
- D197. Cleanup's long lists: pages, a reason filter, Clean All (2026-12-25)
- D198. Album-first music, as the files are (2026-12-25), amended by D204, amended by D224, amended by D228
- D199. A limited API key, for a media server (2026-12-25)
- D200. Shared code across the libraries (2026-12-25), amended by D210
- D201. Behaviour audit fixes (2026-12-26)
- D202. TV's missing Sonarr checks; the import script everywhere (2026-12-26)
- D203. Behaviour audit, third round: API inputs and the rest (2026-12-26)
- D204. Data safety audit, first fixes (2026-12-26)
- D205. Data safety audit, second round (2026-12-26), amended by D206, D207, D212
- D206. Data safety audit, third round (2026-12-27), amended by D207, D212
- D207. The audit's open items (2026-12-27)
- D208. Maintainability, first round (2026-12-27)
- D209. Maintainability, second round: types and the database (2026-12-27)
- D210. Maintainability, third round: structure (2026-12-27)
- D211. Maintainability, fourth round: tests (2026-12-27)
- D212. Data integrity, first round: files and downloads (2026-12-27)
- D213. Data integrity, second round: records and identity (2026-12-27), amended by D215
- D214. Data integrity, third round: atomic writes and importers (2026-12-27), amended by D215
- D215. Data integrity, fourth round: the low findings (2026-12-27)
- D216. Reflinks before hardlinks, and hardlinks made reflinks (2026-12-27), amended by D221, amended by D227
- D217. Music library reset (2026-12-27), amended by D225
- D218. WMA tags read, and a busy MusicBrainz waited out (2026-12-28), amended by D225
- D219. Running tasks in the sidebar (2026-12-28), amended by D226
- D220. Interactive search opens before its results (2026-12-28), amended by D226
- D221. Cleanup knows reflinks made outside Denkeeper, through FIEMAP (2026-12-28), amended by D227
- D222. An absolute-numbered title in a standard series' episode search (2026-12-28), amended by D226
- D223. Cleanup opens before its list (2026-12-28), amended by D226
- D224. Library Import lists the files a disk scan left unmapped (2026-12-28), amended by D225
- D225. Music audit fixes: in-place adds, unreadable folders, the reset's pauses (2026-12-29)
- D226. Search and UI audit fixes (2026-12-29), amended by D228
- D227. Reflink audit fixes (2026-12-29)
- D228. The audit's last items: a title's season in the matcher, unmapped leftovers (2026-12-29)
- D229. Settings > Metadata: one row per kind, a box per library (2026-12-29)
- D230. Sonarr's API v3 after all (2026-12-29), amended by D232
- D231. Root folders imported from Sonarr are stored clean (2026-12-30)
- D232. Sonarr's v3 served by the v5 handlers (2026-12-30), amended by D233
- D233. Audit 2026-12-30, first round: urgent fixes (2026-12-30)
- D234. Audit 2026-12-30, second round: data integrity (2026-12-30)
- D235. Audit 2026-12-30, third round: security (2026-12-30)
- D236. Audit 2026-12-30, fourth round: performance (2026-12-30)
- D237. Audit 2026-12-30, fifth round: the UI on desktop and mobile (2026-12-30)
- D238. Sonarr v3 reports `/sonarr` as its URL base (2026-12-30)
- D239. A display ordering the user chose decides between readings (2026-12-30), amended by D243 and D246
- D240. Manual Import's Recheck keeps the listed size (2026-12-30)
- D241. Media info from ffprobe, when installed (2026-12-30)
- D242. Library Import's adds wait out a busy MusicBrainz (2026-12-30)
- D243. Scans move files an earlier numbering linked (2026-12-30)
- D244. Manual Import from the series page (2026-12-30)
- D245. Library Import's actions come back to the row (2026-12-30), amended by D247
- D246. The aired order can be picked; ambiguous rows keep their reading (2026-12-30)
- D247. Library Import's album actions act in place (2026-12-30), generalised by D250
- D248. An absolute number several episodes hold reads nothing (2026-12-30)
- D249. A group of specials alone doesn't compete in matching (2026-12-30)
- D250. Simple buttons act in place (2026-12-30)
- D251. One import lists page for the three libraries (2026-12-30)
- D252. The movie index's Posters view (2026-12-30)
- D253. Episode-only file names in a season pack's folder (2026-12-30)
- D254. A file's episode title finds or questions its episode (2026-12-30)
- D255. With no default reading, the one most orderings share (2026-12-31)
- D256. A large cleanup runs in the background, its progress shown (2026-12-31)
- D257. A season missing an episode moves onto its season pack (2026-12-31)
- D258. Replace with Season Pack on a season's menu (2026-12-31)
- D259. An episode title decides between readings from a word's start (2027-01-01)
- D260. Season pack fill audit: goals, fit, settling, one move per season (2027-01-01)
- D261. Background work and removal audit (2027-01-01)
- D262. Matching and import audit: title evidence, daily parts, one file per episode (2027-01-01)
- D263. Security audit: feed entities, response sizes, guarded previews (2027-01-01)
- D264. Performance audit: locks kept short, unchanged rows not rewritten (2027-01-01)
- D265. Manual Import placements kept by scans (2027-01-01)
- D266. A part title naming no season decides only when it is the only one (2027-01-01)
- D267. Rescans lock per item; RSS judging off the runtime (2027-01-01)
- D268. XEM confirms the display ordering's reading (2027-01-01)
- D269. Settings categories with a tab per library (2027-01-01)
- D270. Tags read by content; implausible tag years ignored (2027-01-01)
- D271. A movie folder's only file is its movie's; a rescan says what it refused (2027-01-01)

## Gotchas

### G1. Don't use `Router::nest` for the URL base (2026-12-06)
axum 0.8's `nest("/sonarr", ..)` matches `/sonarr` but not `/sonarr/`, so the
trailing-slash form fell through to the "outside the base" redirect and went to
`/sonarr/sonarr/`. The base is stripped by `app::url_base_layer` before routing
instead. Regression test: `app::tests::url_base_itself_is_inside_the_base`.

### G2. Cascades are checked step by step, not per statement (2026-12-06)
`NO ACTION` foreign keys are not checked only at the end of a statement when
cascades are involved: each cascade runs as its own step. Deleting a series
cascades to `episodes` while `episode_file_coverage` still holds rows (they go
with `episode_files`, a different cascade), so a plain `NO ACTION` key on
coverage → episodes failed. That key is `DEFERRABLE INITIALLY DEFERRED`: checked
at commit, where only the end state counts. Deleting a single episode that has a
file still fails, at commit. Test: `tests/library.rs`,
`episodes_with_files_survive_and_series_deletion_cleans_up`.

### G3. rustls deprecates ring's provider (2026-12-06)
rustls 0.23.48 marks `rustls::crypto::ring::default_provider` deprecated: ring
has no post-quantum key exchange; only aws-lc-rs (a C library) does. No code names
it: `denkeeper_http::install_crypto_provider` calls
`rustls::ClientConfig::builder()`, which installs the one provider compiled
in, ring, as no crate turns on `aws-lc-rs` or `custom-provider` (D208; at
first one `#[allow(deprecated)]` per crate). Turning on a second provider
makes it panic, and denkeeper-http's tests catch that. The cost is classical key exchange for
TLS to TMDB (public metadata); sqlx's rustls/ring setup makes the same choice
(D9). Revisit when ring gains post-quantum support or when a C dependency is
acceptable; switching is a one-line provider change plus reqwest's `rustls`
feature.

- Amended by D208: no code names the deprecated function; `ClientConfig::builder()` installs ring.

### G4. Generic plans can't use an index for optional filters (2026-12-07)
Reads take optional filters as `($1 IS NULL OR column = ANY($1))`. sqlx
prepares every statement, and after five runs PostgreSQL may cache a
generic plan, which can't know `$1` is set and so scans: the queue's read of
150 episodes went through all 198,000. Every server connection starts with
`plan_cache_mode = force_custom_plan` (`sonarr_db::SESSION_SETTINGS`), so
each run is planned with its values. A test pool from `#[sqlx::test]`
doesn't get the setting; the bench (`tests/db_bench.rs`) does. Planning is
well under a millisecond for these queries; if one ever plans slowly, give
it a fixed shape instead of dropping the setting.

### G5. A new migration file doesn't rebuild the migrator (2026-12-16)
`denkeeper_db::MIGRATOR` is `sqlx::migrate!("./migrations")`, embedded at
compile time, and cargo doesn't watch the folder: after adding a migration,
the `#[sqlx::test]` databases kept the old set until
`crates/denkeeper-db/src/database.rs` was touched (D91's seed rows were
missing). Touch it, or anything in the crate, after adding a migration.
- Amended 2026-12-30: `crates/denkeeper-db/build.rs` prints sqlx's
  `cargo:rerun-if-changed=migrations`, so cargo rebuilds the crate when
  a migration is added or removed. Before it, a build after `git pull`
  on the owner's server kept the old migrations: 143 never ran, so its
  root folders kept their slash (D231).

### G6. `psql --single-transaction` commits whatever came before EOF (2026-12-26)
psql wraps its input in `BEGIN`/`COMMIT` and sends the `COMMIT` when the
input ends without a failed statement. Piped from a `pg_restore` that
failed, it committed the restore's `DROP SCHEMA` with nothing after it.
A restore opens its own transaction and writes `COMMIT` only once
`pg_restore` has exited successfully (D204); an input that ends without
one is rolled back when psql disconnects.

### G7. A `pg_restore` script resets the session's timeouts (2026-12-27)
Its preamble sets `lock_timeout`, `statement_timeout` and
`transaction_timeout` to 0, so a timeout for a restore must come before
the script and only covers what runs before it: the restore's drops take
`SET LOCAL lock_timeout = '30s'` ahead of the script (D206).

### G8. Constraint names are matched in code (2026-12-27)
Saves tell violations apart by constraint name (`denkeeper_db::constraint`,
D209), many of them PostgreSQL's default names (`<table>_<column>_key`).
A migration that renames or replaces one must update `constraint.rs`;
`the_constraints_told_apart_by_name_exist` fails until it does.

## D1. License: GPL-3.0-only (2026-12-06)
Sonarr is GPLv3 (plain v3 text, no "or later" notice), and we port its
behaviour, parser rules and test cases. A derived work must stay GPLv3, so we use
`GPL-3.0-only`.

## D2. API compatibility target: Sonarr API v5 only (2026-12-06)
We match `/api/v5` as defined by `src/Sonarr.Api.V5/openapi.json` at the
reference commit in `AGENTS.md`. This is a rewrite, not a drop-in clone, so v5 is
the compromise. `/api/v3` is not served.
Known gap: clients that still speak only v3 (Prowlarr app sync,
Overseerr/Jellyseerr, Recyclarr and others at the time of writing) won't work
until they support v5. No v3 layer will be built (owner, 2026-12-09): v5 only
is a deliberate scope limit, accepted with the clients it rules out. Don't
propose one.
Compatibility means same paths, methods, field names, casing, enum strings,
status codes and auth (`X-Api-Key` header or `apikey` query). Behaviour behind
the contract may differ where Sonarr's behaviour is a known bug.

- Amended by D98: `/api/v3` serves Radarr's API v3; Sonarr's v3 still
  isn't served.
- Amended by D230: Sonarr's v3 is to be served after all (step 25).
- Amended by D232: Sonarr's v3 is served under `/sonarr/api/v3`.

## D3. Database: PostgreSQL 19 only (2026-12-06)
No SQLite. One database for main data and logs, with separate schemas. The
schema carries the integrity rules: foreign keys, unique constraints, `jsonb`,
`timestamptz`. Driver: `sqlx` (pure Rust, compile-time checked queries, offline
data committed).

## D4. Listeners: Unix socket first, TCP HTTP/1.1 fallback (2026-12-06)
Every instance sits behind nginx. The primary listener is a Unix domain socket
that nginx proxies to; a TCP listener (HTTP/1.1) is the fallback for setups
that can't use the socket. nginx handles TLS, HTTP/2 and HTTP/3 and compression;
the app does none of these. Forwarded headers are trusted only from the socket or
from configured proxy addresses.
Consequence: no TLS stack in the app; static files and images may be served by
nginx through `X-Accel-Redirect`.

## D5. Web UI: server-rendered with axum, minimal JS (2026-12-06)
The UI is rendered on the server and should look and feel like Sonarr's. JS only
where the interaction can't be done without it (for example live queue
progress, drag-and-drop ordering). Templating crate is decided in the UI step.
Live updates: proposed Server-Sent Events (fine over HTTP/1.1 behind nginx with
buffering off) instead of Sonarr's SignalR; to confirm in the UI step.

## D6. State is persistent and explicit (2026-12-06)
Sonarr keeps tracked downloads and parts of the command queue in memory and
reconstructs state from history, which causes stuck imports, lost queue items
and duplicate commands after restarts. Here:
- downloads are a persisted state machine keyed on `(download_client_id,
  download_id)`, every transition logged in the same transaction;
- history is an append-only event log, never the source of current state;
- commands are a Postgres job table (`FOR UPDATE SKIP LOCKED`, leases with
  heartbeat, `LISTEN/NOTIFY` wake-ups, unique key against duplicates).

## D7. Pure Rust where reasonable (2026-12-06)
`unsafe` forbidden workspace-wide. rustls instead of OpenSSL. A C dependency
needs a decision entry saying why.

## D8. A download whose files are all handled leaves the queue (2026-12-06)
Sonarr bug this fixes: queue items stuck in `importBlocked` with "Episode file
already imported at ...". Cause, in Sonarr at the reference commit:
- A download only becomes `Imported` when every episode *parsed from the release
  title* has a `DownloadFolderImported` history row for that download id
  (`CompletedDownloadService.VerifyImport` and
  `TrackedDownloadAlreadyImported.IsImported`). A pack missing an episode, a title
  that maps to more episodes than the files hold, or episode ids that changed
  in a metadata refresh (the code comments on this edge case) means it never
  passes.
- So the next poll imports the same folder again. Files already taken are
  rejected by `EpisodeImport/Specifications/AlreadyImportedSpecification`, and the
  rejection is treated as a blocking problem (`SetStateToImportBlocked`), so the
  item stays in the queue forever and has to be removed by hand.
How we do it:
- Track each file in a download in a table, keyed on (download, relative path)
  with size and mtime: `imported` (with the episode file it became), `skipped`
  (sample, extra, not wanted, not an upgrade) or `rejected` (needs the user).
- A file already imported from this download is `imported`, never a rejection.
- The download is done when no file is left pending or `rejected`; it moves to
  `imported` in the same transaction and leaves the queue. Episodes the title
  promised but the files didn't hold are not a queue problem: they stay missing
  and are searched for as usual. A status message notes them on the history entry.
- Only real problems keep an item in the queue as `importBlocked`, such as an
  unknown series, unparseable files or a permissions error.
- If the client can't remove the download yet (torrent still seeding, or
  removal turned off), we keep tracking it for later removal but don't list it in
  the queue. API v5's `TrackedDownloadState` enum is unchanged; we just stop
  returning finished items.
- Amended by D212: a download where nothing imported because every file was no upgrade waits for removal instead (D212).

## D9. Database stack details (2026-12-06)
- sqlx 0.9 with `tls-rustls-ring-webpki`. `ring` contains some C and assembly;
  it is the usual rustls backend and far smaller than OpenSSL or aws-lc-rs, so it
  is accepted under D7.
- Times are `chrono::DateTime<Utc>` in Rust and `timestamptz` in SQL.
- API-visible ids are `integer` (int32), like Sonarr's.
- Enum-like columns are `text` with CHECK constraints holding the API v5
  strings, not Postgres enum types: no translation layer, and adding a value is
  a constraint change, not an `ALTER TYPE`.
- Queries use the checked macros with offline data in `.sqlx/` (STYLE.md).
- Database tests run behind the `db-tests` feature against a real PostgreSQL 19,
  one fresh database per test (`#[sqlx::test]`).

## D10. Season searches try packs first, for every series type (2026-12-06)
Requested by the owner: searching anime spends many indexer API calls on
per-episode queries, which some indexers penalize. Evidence in FINDINGS.md.
How we search a season (season search command, or a missing search that groups
several episodes of one season):
1. Pack queries first: the season query for every title alias, plus for anime
   the free-text title queries that find batches, whatever the indexer's
   "standard format" setting.
2. Run the decision engine on those results. If accepted releases cover every
   wanted episode of the season, grab them and stop: no per-episode queries.
3. Otherwise search per episode, but only for wanted episodes that step 2 left
   uncovered.
Step 1 is skipped for a season that is still airing (an episode that hasn't
aired yet and isn't within 24 h), where packs can't exist yet; for anime the
search then goes per episode for what's wanted, for other types the season query
already returns single episodes. An episode with no air date counts as aired
when a later episode of the same season has aired; Sonarr treats it as not
aired, which sends whole finished seasons to per-episode search.
Also: each search logs how many indexer requests it made, and identical
queries to one indexer inside a single search are sent once.
API: unchanged; this is behaviour behind the same commands.

## D11. API key: generated, stored in the database, overridable (2026-12-06)
Sonarr generates its key into `config.xml` and shows it in Settings. Here it is
generated on first start (32 lowercase hex characters, like Sonarr's
`Guid.ToString("N")`) into a single-row `host_settings` table, so it survives
reinstalls of the binary and is shared by anything using the same database.
`[auth] api_key` / `SONARR_RS_API_KEY` override it, like Sonarr's
`SONARR__AUTH__APIKEY`. Until the UI exists, `sonarr-rs --print-api-key` shows it;
logs never do (and go to stderr, so the printed key can be captured).
Accepted as upstream: `apikey` query (any case), `X-Api-Key`, then
`Authorization` with or without `Bearer `; compared in constant time; failure
is an empty 401. Every `/api` route needs it for now. Sonarr's "disabled for
local addresses" arrives with UI auth, using `ClientInfo` so it works behind
nginx (upstream's never applies there, FINDINGS.md).

## D12. API v5 conventions (2026-12-06)
- Output as Sonarr's STJson: camelCase, enums as camelCase strings, null fields
  left out (not written as `null`), dates RFC 3339 UTC, durations as .NET
  `TimeSpan` text.
- Input: property names and enum values in any letter case
  (`sonarr_api::case_insensitive`); unknown properties ignored. Enums given as
  numbers are not accepted (upstream accepts them; their values don't match
  serde's variant order). Bodies must be JSON, or carry no content type (415
  otherwise).
- Errors: `ErrorModel` `{message, description?, content?}` without stack
  traces; validation failures as a `ValidationFailure` array with 400; 404s and
  401s with empty bodies.
- Contract: routes and response bodies are tested against the vendored spec.
  Upstream's spec lists only base properties for `Command`, so its
  `additionalProperties: false` is relaxed in tests.
- Deliberate differences, behaviour only, same shapes:
  - `DELETE /api/v5/command/{id}` for an unknown id is 404 (upstream 409).
  - `clientUserAgent` is recorded (upstream reads a header that never exists).
  - `stateChangeTime` is when the status last changed (upstream sends
    `started ?? ended`).
  - `GET /api` lists no deprecated versions (v3 isn't served, D2).
  - Recently ended commands stay listed for 5 minutes (upstream: until the next
    cleanup, 5 to 10 minutes).

## D13. Metadata: TMDB by default, TVDB optional, both on the user's own key (2026-12-06)
Owner's decision. Not Sonarr's Skyhook (run for Sonarr; using it from a rewrite
would be rude). TMDB is free for non-commercial use; each user supplies their own
TMDB API key (a key shipped in GPL source would be public, and its abuse would
break every install). TVDB is optional, also on the user's own key (TVDB offers
contracts or $12/year subscriber keys). A project key may come later.
- Our IDs are our own. Series and episodes have internal ids that never change;
  files, history, downloads and the API point at those. TMDB, TVDB, IMDb,
  TVmaze, MAL and AniList ids are attributes (v5's `SeriesResource` already
  carries them side by side).
- `tvdbId` is filled from TMDB's external ids (series and episodes) when no TVDB
  key is set, so clients and indexer searches keyed on TVDB ids keep working.
  Shows without one fall back to title search.
- Switching provider is a background re-link per series, never a reset: fetch
  the new provider's episodes, match by numbering, air date and title, keep every
  file link, flag what doesn't match for review. Each series records which
  provider it currently follows, so a half-done switch is visible and resumable.
- TMDB attribution (its logo and "This product uses the TMDB API but is not
  endorsed or certified by TMDB.") goes on the UI's About page.

## D14. Episodes are content; orderings are labels; the release picks the ordering (2026-12-06)
Owner's request: stop making users force downloads into one "true" numbering
(Kim Possible, anime). Sonarr has one numbering per series (v5 lets you pick
one `seasonType`; switching refetches everything) plus XEM scene mappings.
- An episode row is a piece of content with no numbers of its own. Every
  ordering we know (TMDB aired, each TMDB episode group, TVDB aired/DVD/absolute
  when keyed, scene) is a table of entries: "S02E05 in this ordering is episode
  X" (several episodes when an ordering merges them; a part index when it
  splits one). One ordering per series is the display ordering, which is what
  v5's `seasonType` names and what the API's season/episode numbers show;
  `seasonTypes` lists the rest.
- Files cover episodes, not numbers. An episode has at most one file (enforced
  by the schema); "missing" is an episode no file covers, the same in every
  ordering. Changing the display ordering renames files; it never re-matches.
- Matching a release or file asks which ordering makes it make sense, with
  evidence in this order: user-declared contents; episode titles in the name;
  season pack shape (file count against each ordering's season sizes); what this
  release group used before for this series; the series' track record; indexer
  hints (TVDB ids and numbers on results); runtimes after download.
- User-declared contents are authoritative. Sonarr's grab override
  (`OverrideReleaseResource`: series, episode ids) is stored with the download,
  and import assigns files within that set (parsed numbers in any ordering, then
  natural file order when counts and runtimes agree, then runtimes for merged or
  split files). The same declaration is available on a stuck queue item. Upstream
  keeps the override only for the grab (FINDINGS.md).
- Multi-part seasons (`S01 Part 2`, `S01P02`, `Vol 2`, `Cour 2`, `2nd Cour`)
  map to episode blocks: a provider season of its own when the provider splits
  it; otherwise blocks split at the season's largest air-date gaps, or a TMDB
  episode group that models the parts; at import, file numbers decide (with
  restart-at-E01 offsets). Upstream parses the part number and then rejects the
  pack as unsupported (FINDINGS.md).
- Confirmed matches are recorded as evidence (release group, series, ordering,
  offset), so the same question is not asked twice.
- Never guess when the guess could overwrite or delete a file: ambiguous cases go
  to a review list with the candidate mapping prefilled.

## D15. Download folder cleanup from tracked downloads (2026-12-06)
Owner's request: list what in the download folder no longer serves the library.
- Default setup: a category dedicated to sonarr-rs with separate downloading and
  seeding paths (set through the client's API where it allows, e.g. qBittorrent
  category paths); the setup screen says the folder must be dedicated.
- Health checks: the seeding folder shared with other categories, downloading
  and seeding paths the same, library on another filesystem (hardlinks fail).
- The download rows from D8 outlive import, so each item in the managed folder
  gets a reason: superseded (its episode was upgraded), removed from the library,
  never imported, unknown (not grabbed by sonarr-rs), or a leftover partial in
  the downloading folder. Inode comparison against the library confirms
  hardlinked files are in use regardless of history.
- Never automatic: a list with size, age and seed ratio/time; the user picks.
  Torrents are removed through the client's API with their data; only plain
  leftovers are deleted as files, after confirmation.
- Served under the UI's own routes, not `/api/v5` (v5 has no such endpoint).
- Amended by D214: a poll marks gone only downloads tracked before it listed its client, and never replaces a grab's links.
- Amended by D233: a client's completed folder is only one the category
  owns, leftovers known to Denkeeper or holding a client's folder are
  never offered, and leftovers go to the recycle bin.

## D16. Library reads in API v5 (2026-12-06)
How the library (D13, D14) shows through `SeriesResource`, `SeasonResource` and
`EpisodeResource`.
- Season and episode numbers, `seasons` and `seasonType` come from the series'
  display ordering. `seasonTypes` lists every ordering (`type` is its kind).
  Episodes the display ordering doesn't number are left out of episode lists:
  v5's `seasonNumber`/`episodeNumber` can't be empty, and inventing numbers
  would mislead clients. They stay in the library and show again when the
  display ordering changes.
- `absoluteEpisodeNumber` comes from an absolute ordering when the series has
  one, else from the display ordering's entry.
- Statistics follow upstream's `SeriesStatisticsRepository`: "episode count" is
  monitored-and-aired or has a file; specials don't count as seasons; a file
  holding several episodes counts once towards `sizeOnDisk`. TMDB has dates and
  no air times, so aired/next/previous use the air date.
- Not stored yet, so left out or empty: `language`, `originalLanguage`,
  alternate titles, translations, season images, release types and file
  qualities. `includeSubresources` and lookup's `language` are accepted and
  ignored.
- Ids a series lacks are 0, as upstream's ints. `added` of a lookup result is
  upstream's `DateTime.MinValue` (`0001-01-01T00:00:00Z`).
- Lookup goes to TMDB (`tmdb:`, `tvdb:`/`imdb:` through `/find`, else title
  search, first page). Results carry TMDB search fields only, so `tvdbId` is 0
  until the series is added. Series already in the library come back as their
  library resource. Without a TMDB key, or when TMDB fails, lookup answers 503
  with an `ErrorModel` rather than an empty list, so clients don't read
  "nothing found".

## D17. Root folders (2026-12-06)
- `/api/v5/rootfolder` follows upstream: validation rules in upstream's order
  and wording (valid path, not already a root folder, not the start-up
  folder, exists, not a system folder, writable), first failure only, as a
  `ValidationFailure` array. Upstream's mapped-drive and recycle-bin rules
  don't apply (Linux only; no recycle bin yet).
- Paths are cleaned (no trailing `/`, `//` or `/./`) and compared
  case-sensitively, as on Linux.
- Disk details (`accessible`, `isEmpty`, `statvfs` space, unmapped folders)
  are read on the blocking pool, every folder at once, each limited to 5 s;
  a folder that doesn't answer is listed as inaccessible. Upstream waits on
  each folder in turn, so one hung network mount stalls the list.
  `timeout=false` on the single-folder route waits without a limit, as
  upstream.
- Series don't store a root folder: `rootFolderPath` is the longest root
  folder holding the series path, else its parent folder (upstream's
  `GetBestRootFolderPath`). Deleting a root folder never touches series, and
  there is no stored id to go stale (migration 5 dropped `root_folder_id`).
- Unmapped folders look one level deep: the series folder format is
  `{Series Title}` until naming settings exist.

## D18. Adding and deleting series (2026-12-06)
- `POST /api/v5/series` follows upstream's validators and messages (path or
  root folder rules, quality profile id > 0, season type and title not empty,
  already added), every property's first failure in one `ValidationFailure`
  array.
- A series is identified by `tmdbId`, else by `tvdbId` resolved through TMDB's
  `/find`: clients that only know TVDB ids keep working. Upstream requires
  `tvdbId`; here either will do. "Already added" checks both ids, and the
  unique TMDB id decides a race between two adds.
- The folder is `rootFolderPath` + the TMDB title cleaned as upstream's
  default `{Series Title}` format (smart colon, illegal characters replaced,
  repeated separators collapsed). Lookup results show that `folder`.
- **State fix.** The insert, the first metadata, the user's choices
  (`pending_add`: monitor type, season flags, season type, search flags) and
  the queued `RefreshSeries` commit together. The refresh applies the choices
  in its own transaction once episodes exist, then clears them; a failed
  refresh leaves them for the next attempt. Upstream applies them after the
  disk scan, and a series whose first refresh fails sits without episodes
  and without its monitoring choice.
- Monitoring follows upstream's `SetMonitored` and `EpisodeMonitoredService`
  over the display ordering's numbers; aired means the air date (TMDB has no
  times). `addOptions` without `monitor` uses upstream's older rules; no
  `addOptions` at all leaves episodes to the seasons' flags. Episodes the
  display ordering doesn't number end up unmonitored.
- `seasonType` picks the display ordering when the series has one of that
  kind, else TMDB's aired order.
- Quality profiles don't exist yet: the id is stored and must be > 0.
  Languages aren't stored, so upstream's language rule is skipped. Unknown
  tags are a validation failure (upstream doesn't check). Searches after add
  are recorded and logged; nothing searches yet.
- `DELETE /api/v5/series/{id}` removes the series and everything under it in
  one statement. `deleteFiles=true` deletes the folder afterwards (D49;
  it answered 400 until then); `addImportListExclusion` excludes the
  series (D46). An unknown id answers 404 (upstream fails with a 500).

- Amended by D153: the searches after an add run, after the new series'
  refresh and scan.
- Amended by D213: a new series' add choices are applied after its first scan.

## D19. Editing series and monitoring (2026-12-06)
- `PUT /api/v5/series/{id}` applies upstream's `ApplyChanges` fields in one
  transaction: path, quality profile, season folder, monitored, new-item
  monitoring, series type, tags, season flags, season type. Answers 202 with
  the series. `useSceneNumbering` and provider ids aren't editable, as
  upstream.
- A season flag that changes sets all of that season's episodes to match;
  sending the same flag again leaves episodes alone (upstream compares with
  the stored season first). Seasons missing from the body are left as they
  are; upstream would drop them.
- **Season type can change with files present.** Upstream refuses ("Unable
  to change Season Type for a series with episode files") because its files
  hang off season/episode numbers. Here files cover episodes and orderings
  only number them (D14), so switching the display ordering moves no file
  and loses nothing. The season type must be one the series has (a new
  validation failure listing the ones it has). Season flags in the same
  request apply to the seasons the client saw, before the switch. Changing
  series type or season type needs no refresh here (upstream refreshes).
- `moveFiles=true` with a changed path queues `MoveSeries` (D49; it
  answered 400 until then). Without it the path just changes, as upstream.
- `PUT /api/v5/series/{id}/season`, `PUT /api/v5/episode/{id}` and
  `PUT /api/v5/episode/monitor` as upstream; unknown series, seasons and
  episodes answer 404 where upstream fails with a 500 for some of them.

## D20. Release parsing on upstream's regexes (2026-12-06)
- The parser ports upstream's regular expressions verbatim rather than
  rewriting them: they encode years of release-name cases, and upstream's
  ~1,800 test cases check the port. Engine: `fancy-regex` (pure Rust;
  backtracking with lookaround, variable-length lookbehind and conditionals).
  Every upstream parser pattern (190 at the reference commit) compiles.
- .NET behaviours `fancy-regex` lacks are added in one layer
  (`sonarr-parser::upstream_regex`), not worked around per pattern:
  capture history of repeated groups, and .NET's `IgnorePatternWhitespace`
  (whitespace inside character classes stays significant; Rust's `x` flag
  would drop it).
- Capture history splits a repeated group's span back into units by matching
  the repeated part again from each unit's end. That matches .NET whenever
  the units' own greedy matches tile the span, which holds for upstream's
  episode, season and title repeats; when it doesn't, the last capture alone
  is reported and the test corpus shows it.
- Upstream's test cases are converted by a script, not retyped, and
  deviations are listed in `corpus/DIFFERENCES.md`.

## D21. Matching reads a release in every ordering (2026-12-06)
Upstream asks one question: which episode is `S01E05` in this series'
numbering (plus XEM scene numbers). D14 keeps several orderings per series,
so matching asks every ordering and then chooses:
- Each ordering yields a candidate reading (episodes, and parts for split
  entries) or none. Orderings that read the release the same way agree, and
  most releases end there.
- When candidates differ, evidence decides, strongest first: an episode title
  in the release naming a candidate's episode; the display ordering; TMDB's
  aired order. Later steps add declared contents (grab override) and release
  group history above these.
- A choice made only by a default, with disagreeing alternatives, is marked
  ambiguous and carries the alternatives. Grabbing may go ahead on it;
  importing a file must not (review list, D14).
- Absolute numbers: an ordering with absolute numbers (TMDB's absolute
  episode groups) uses them; otherwise episodes are numbered in aired order
  across regular seasons, which is what absolute numbering means for most
  anime on TMDB.
- Partial season packs (`S01 Part 2`, upstream parses then rejects them):
  the season of an ordering whose title names that part, else the season
  split at air-date gaps of four weeks or more (a cour break). With fewer
  blocks than the part number, nothing matches.
- Series finding follows upstream (clean title, alternate titles, all titles,
  title plus year, then ids). The ids include TMDB's, which upstream lacks.

## D22. Download clients and tracked downloads (2026-12-06)
Owner's setup: Transmission, with indexers through Jackett (Torznab). Those
come first; other clients follow later.
- Tracked downloads are rows, not a cache rebuilt on start (D6). Upstream
  rebuilds them from the client and history on every start; here a restart
  changes nothing, and D8's per-file import state hangs off these rows.
- The queue id is the row id. Upstream hashes client id and download id into
  an int; a row id is stable as well and simpler.
- Downloads the client holds in our category but that sonarr-rs didn't grab
  are tracked too, matched from their title, as upstream.
- A row whose download leaves the client is kept, marked gone, and drops out
  of the queue; D15 needs the history.
- Provider settings use upstream's field names and value types, so the
  importer (later) can copy them across.
- No remote path mappings yet: output paths are what the client reports.
  Import needs them when the client sees different paths than sonarr-rs
  (another host or container). The owner's setup sees the same paths, so
  they wait until someone needs them.

## D23. Indexers, interactive search and grabbing (2026-12-06)
Owner's setup: Jackett, so Torznab first; Newznab shares the code.
- Newznab and Torznab are one implementation with two flavors, as upstream
  (Torznab is Newznab's API plus torrent attributes). Capabilities are kept
  in memory for seven days per settings, as upstream; losing them on restart
  costs one request.
- Download clients and indexers share one set of provider routes; each
  kind supplies its table, its own properties and its implementations.
- Interactive search judges releases by matching (D21) and seeders only.
  Everything that needs a quality profile (quality, upgrades, size, custom
  formats) comes with profiles in 7d, as do RSS sync and the RSS listing
  of `GET /release` (a 400 until then).
- No scene mappings: the series' alternate titles are the search titles,
  and searches always use upstream's default mode (ids, then titles).
- Search results stay in memory for 30 minutes for grabbing, as upstream.
- A grab writes the tracked download (grab time, indexer, episodes) and a
  `grabbed` history row per episode in one transaction, after the client
  accepted the torrent. A grabbed download keeps the episodes the grab
  recorded, whatever title the client later shows: they came from the
  release's match or from the user (`override`, D14's declared contents,
  marked `declared` in the history data).
- The download id is the info hash in upper case, read from the torrent
  file or the magnet link, as the client's items report it.
- Not yet: indexer failure backoff, per-indexer seed goals sent to the
  client, episodes' last search time, round robin between clients of the
  same priority. They come with 7e.

## D24. Quality profiles and the decision engine (2026-12-06)
- Profiles keep upstream's shape: an ordered list of qualities and named
  groups, a cutoff (quality id or group id, groups numbered from 1000) and
  sizes per quality in MB per minute (API v5 moved them from definitions
  to profiles). The list is jsonb, validated in Rust by upstream's rules
  (every quality once, groups named with two or more qualities, the cutoff
  allowed). Relational columns for it would buy nothing: it is always read
  and written whole.
- Quality definitions keep only the title; weights are upstream's and not
  editable, as upstream (`WithWeight`).
- Default profiles are seeded by the migration, not at startup, so a fresh
  database is complete before the server runs and the series foreign key
  can hold from the start. A test checks the seed equals the Rust defaults.
- No custom formats or delay profiles yet: `formatItems` is always empty,
  every score is 0 (so equal qualities never upgrade, as upstream with no
  formats), and torrents are the only protocol. Release profiles too.
- Settings upstream keeps in config use upstream's defaults until media
  management settings exist: propers and repacks "prefer and upgrade",
  season pack upgrades "all".
- Decisions read the files on disk from `episode_files.quality`; nothing
  writes files until import (7f), so for now only a disk scan of later steps
  or test data exercises it.

## D25. RSS sync and automatic search (2026-12-06)
- RSS sync runs every 15 minutes (upstream's default interval) as a
  scheduled command; there is no setting yet.
- No pending releases: nothing is delayed (no delay profiles), and a release
  a client refused is simply found again next run. Upstream keeps it as
  pending; with only RSS and search as sources, the next run does the same
  work. Pending releases come with delay profiles.
- D10 applied: anime season searches query packs first with the standard
  format queries (ids and titles with the season) whatever the indexer's
  "Anime Standard Format Search" setting, grab what they can, then query
  per episode only for the wanted episodes still not covered by a grab or
  the queue. Standard and daily series keep upstream's season and year
  queries, which already return single episodes. No extra free-text batch
  query yet: which one finds batches is not established (FINDINGS.md);
  the per-episode fallback covers what packs miss.
- One search sends an identical indexer URL once (memoized per search) and
  logs how many requests it made.
- Airing is judged by the episode's UTC air time, else the start of its
  air date in UTC (`EpisodeView::aired_at`): TMDB gives dates without
  times, and without this every TMDB episode would count as not aired.
- Anime searches use the indexer's anime categories, as upstream; an
  indexer without them sends no anime query.
- Not ported: scene mappings (D23), release profiles (so full season packs
  always need every episode aired), `SameEpisodesGrab` (needs import),
  `SplitEpisode` (D14 keeps parts), `AlreadyImported`, `MinimumAge` and
  `Retention` (usenet only), cutoff unmet search (needs imported files).

## D26. Blocklist, failed downloads and indexer backoff (2026-12-07)
- Marking a download failed is one transaction: blocklist row, history,
  tracked state and the redownload commands (the command queue is in the
  same database). Upstream spreads this over event handlers that can fail
  apart; here either all of it happened or none.
- Removing a failed download from the client comes after the commit and is
  best effort: if the client can't be reached the download stays there,
  but it is already failed and blocklisted here.
- Redownload follows upstream's defaults until settings exist: on, and also
  for releases grabbed from interactive search.
- A queue removal with `ignore` and a blocklist method marks the download
  failed (it leaves the queue for good); with `doNotBlocklist` it is
  ignored as before.
- Transmission never reports a download as failed (its errors are
  warnings, as upstream), so with it failures come from the queue and from
  history; the monitor's path serves clients that do report failure.
- Indexer status is stored (upstream persists it too) so a restart doesn't
  hammer a failing indexer. Request limits back off an hour at least;
  `Retry-After` isn't read yet. A connection failure escalates like any
  other failure (upstream doesn't escalate those; our errors don't tell
  them apart).

## D27. Custom formats (2026-12-07)
- Indexers (Jackett included) don't send a release group: the group comes
  from the title, through upstream's release group parser. If a feed ever
  carries one, it can take precedence then.
- All eight of upstream's condition kinds: release title, language,
  indexer flag, source, resolution, size, release group, release type
  (language and indexer flag added after step 13).
- Languages are aggregated as upstream: a release takes the indexer's
  languages, else its title's minus those only from an episode title in
  it, else the series' original language (TMDB's ISO code mapped to
  upstream's `Language`), with `Original` replaced by it; a file takes the
  series' language unless its name or the download's title says
  otherwise. The `Original` condition resolves to the series' language
  when that is known. Not ported: the per-indexer multi-language setting
  and languages from media info; queue items and history events are
  scored from their titles (upstream reads their stored languages and,
  for the queue, the grab's flags).
- Indexer flags come from the release (Torznab attributes), are recorded
  with the grab, carried to the import and stored on the file.
- Patterns are .NET regular expressions, as upstream, run by the parser's
  `UpstreamRegex`, case ignored; an invalid pattern is a validation error.
- Conditions are stored as jsonb in our own shape (name, implementation,
  negate, required, fields), checked in Rust; scores live in their own table
  with foreign keys to both sides, so a deleted format or profile takes its
  scores along without a cleanup job.
- A file's score uses its scene name (else its file name), release group
  and size; the queue's and history's use the grabbed title.
- `/api/v5/parse` lists the formats a title matches and scores them by
  the series' profile, with size 0 and the aggregated languages, as
  upstream's `ParseController`; without a series the score is 0 (it
  answered no formats and 0 until 2026-12-09). Its `languages` are the
  aggregated ones too, as upstream's.

## D28. Import and disk scan (2026-12-07)
- No media info: sonarr-rs reads no file contents (no ffprobe; pure Rust
  where reasonable). Upstream decides samples by runtime from media info;
  here a file is a sample when its name or folder says "sample" (upstream's
  own fallback words), else it is not. `mediaInfo` stays empty.
  Amended by D241: ffprobe is read when it is installed.
- Upstream's naming defaults: no renaming (the file keeps its name), season
  folders `Season {season}` and `Specials`. Naming settings come later.
- Files move before the database knows: a file is placed under a temporary
  name next to its destination, the transaction records it, then it takes
  its name and replaced files are deleted. A failed transaction removes the
  placed file; a failure after commit is logged with both paths.
- Torrents are hardlinked when the download and the library share a
  filesystem, else copied (upstream's default `copyUsingHardlinks`); usenet
  downloads are moved.
- A rejected file blocks the download (`importBlocked`) with its reason; a
  skipped one doesn't (D8). Files already imported from the same download
  are never rejected again.
- Amended by D243: a scan also moves stored files an earlier numbering
  linked.
- The disk scan only adds files whose episodes have no file and removes rows
  whose file is gone; it doesn't re-judge or replace existing files.

- Amended by D43: with renaming off a file takes its scene name, else its
  own.

## D29. Web UI: askama, forms sign-in, sessions in the database (2026-12-07)
Settles what D5 left open.
- Templates: askama (Jinja-like files under `crates/sonarr-server/templates`,
  checked at compile time, HTML escaped by default). Pages are plain HTML
  forms posting and redirecting; JS is a small hand-written file for what
  needs it (theme, sidebar, later live updates). No framework, no build step.
- Look: upstream's v5 theme variables (`themes.css`, GPLv3 like this
  project, attributed in the CSS) in one stylesheet; light and dark, by the
  system preference with a manual switch. Assets are compiled into the
  binary and served with a content-hash query and a year's cache.
- Sign-in as upstream v5: methods `forms` (default) and `external` (nginx or
  another proxy authenticates; trusted as is); required `enabled` (default)
  or `disabledForLocalAddresses` (upstream's `IsLocalAddress`: loopback,
  RFC 1918, link local, IPv6 ULA). Upstream's `none`, `basic` (obsolete)
  and OIDC are left out. One account, created at first start as upstream's
  `InitialUserService` does; the password is hashed with argon2id (pure
  Rust) instead of upstream's PBKDF2. Without `[auth] initial_password`, the
  generated password is logged once at warn level, as upstream does: the
  one exception to "no secrets in logs", since it is how the owner gets in.
  `sonarr-rs --reset-password` prints a new one (and signs out every
  session) for a lost password, in place of upstream's reset token flow.
- askama 0.16 since the workspace moved to Rust 1.100 (it was held at 0.14
  while `rust-version` was 1.85).
- Sessions live in PostgreSQL (D6): a random 256-bit token in the cookie,
  only its SHA-256 stored; 7 days, sliding (upstream's cookie lifetime);
  signing out deletes the row. Upstream's lockout (5 failures, 5 minutes per
  address) is kept in memory: losing it on restart is harmless.
- CSRF: cookies are `SameSite=Lax`, and every UI POST must come with an
  `Origin` (or `Referer`) matching the request's host.
- Live updates (later, 8c): Server-Sent Events fed by PostgreSQL
  `LISTEN/NOTIFY`, as D5 proposed.

## D30. UI pages use the API in process (2026-12-07)
UI handlers read and change data by calling the `/api/v5` router in
process (a request with the API key, never over the network), the way
upstream's frontend uses the API from the browser. So a page gets exactly
the API's validation messages, side effects and history, and the API stays
the one place where behaviour lives; the UI only maps forms to requests and
responses to templates. Reads that need no API shape (the series index
predates this) may keep using the database functions directly.
The UI's own sign-in settings and account (D29) are the exception: they
have no API v5 shape here (upstream keeps them in `config/host`), so
`/settings/general` writes them through `sonarr_db::auth`.

## D31. Latest stable Rust, never nightly (2026-12-07)
The owner wants the latest stable toolchain and no nightly or unstable
features. `rust-version` follows the stable release the project is tested
on (1.100 now); raising it is its own change, with clippy's new lints fixed
and dependencies updated to what the new version allows. CI builds on
`stable`. No `#![feature]`, no `-Z` flags, no nightly-only tools.

## D32. How sonarr-rs names itself in `/api/v5/system/status` (2026-12-07)
Clients read `appName` and `version` to decide what a server can do.
sonarr-rs answers `appName: "Sonarr"` and `version: "5.0.0.0"` (the API it
implements), and names itself in `instanceName` (`sonarr-rs`),
`packageVersion` (its own version) and `packageAuthor`. Fields about the
.NET host are answered as a Linux console app would be (`isNetCore` false,
`mode` console, `runtimeName` rust with the workspace's `rust-version`,
`packageUpdateMechanism` external); `migrationVersion` counts the applied
migrations, since theirs are dates too large for API v5's 32-bit number;
`buildTime` is the start time until a build step records one.

## D33. Log files and `archive.log.zst` (2026-12-07)
The owner's design. While serving, logs also go to a daily file in the log
folder (`[log] directory`, `log` by default): `sonarr-rs.YYYY-MM-DD.txt`
(UTC days; names fit upstream's `[-.a-zA-Z0-9]+.txt` log routes). A file
older than `file_retention_days` (upstream's `LogFileRetentionDays`, 7 by
default) isn't deleted: the hourly `ArchiveLogFiles` task compresses it
into `log/archive.log.zst` and then deletes it.
- One archive file. Each day is its own zstd frame, preceded by a
  skippable frame (magic 0x184D2A5E) holding a small JSON header: format,
  name, day, first and last entry times, last write, sizes. So the archive
  stays an ordinary `.zst` (`zstdcat`, `zstdgrep` read it as with
  journald), a day is added by appending (years aren't rewritten), and
  reading one day decompresses only its frame (the headers carry the frame
  sizes, so listing skips over the data).
- Appends are synced; a cut-short tail from a crash is trimmed before the
  next append; a day already in the archive is only deleted. One run at a
  time.
- Compression: the system `zstd` program at `archive_level` (19 by
  default; `--ultra` above 19), the owner's choice over linking libzstd, so
  the build stays pure Rust. Without the program, or if it fails, the
  pure-Rust `ruzstd` encoder (only zstd's fastest level) steps in and the
  task says so. Decompression is always `ruzstd`.
- `GET /api/v5/log/file` and `/{filename}` list and serve live files and
  archived days alike, by their original names; the UI's System > Log
  Files does the same (`/logfile/{name}` downloads). D3's database log
  (upstream's Events) is separate and not built yet.

- Amended by D124: D3's database log is built (System > Events).

## D34. The schema answers to our access paths, not Sonarr's (2026-12-07)
Only API v5 is a compatibility target; the database owes nothing to
Sonarr's (already true since D3/D6: no Sonarr table shapes, integer enums or
JSON-in-text). From here on the layout is tuned for how sonarr-rs reads and
writes, measured on a large library:
- Every hot read is checked with `EXPLAIN (ANALYZE, BUFFERS)` against a
  synthetic library well past a big real one; a query that scans the whole
  library for one page is a bug.
- Denormalising is allowed when it removes per-row work on hot paths, but
  only with the database keeping it right (generated columns, triggers,
  or columns written in the same transaction as their source), never a
  cache the application might forget to update.
- Typed columns beat `jsonb` wherever SQL filters, sorts or joins on a
  value; `jsonb` stays for what is only ever returned whole.
- The Sonarr database importer (a later step) translates into this layout;
  it never shapes it.
- Applied (step 10i): history older than `archive_after_days` is packed
  per series and year (migration 24), read with the recent rows as one
  list; the owner chose this over keeping every row in the table.
- Applied (step 10d): episodes carry trigger-kept copies of their display
  numbers and covering file (migration 19). D14 still holds: the copies
  say what the display ordering and coverage say, and nothing but
  `episode_display_refresh` writes them.

## D35. Importing an existing Sonarr database (2026-12-08)
The owner runs Sonarr v4 or v5 on its default SQLite database and wants to
move to sonarr-rs. Only the API is compatible, not the database (D34), so
the import converts.

- **Reading SQLite:** the system `sqlite3` program, opened read-only, with
  JSON output (`-readonly -json`), as `zstd` is for logs (D33). Nothing C
  is linked into sonarr-rs; `sqlite3` (3.33 or later) is needed only on
  the machine and at the time of an import. Columns are read by name and
  missing ones tolerated, so v4 and v5 databases both work.
- **What comes over:** tags, root folders, quality definitions, custom
  formats, quality profiles (with format scores), series with their
  settings and season and episode monitoring, episode files with
  Sonarr's quality, release group and languages, indexers and download
  clients we support (Newznab, Torznab, Transmission), with their keys and
  passwords, and connections we support (Discord, Webhook; step 13c) with
  their events, tags and settings, saved without the test message an API
  save sends. Not now: history, blocklist (owner's choice), and what
  sonarr-rs doesn't have yet (delay and release profiles, other
  connections, import lists, other clients): the report lists each
  skipped item.
- **Series and episodes:** sonarr-rs takes metadata from TMDB (D13). A
  series comes over by Sonarr's TMDB id, or found from its TVDB id
  (`tvdb:` lookup), then refreshed as an added series is. Sonarr's episodes
  are TVDB-numbered; they're matched to ours by season and episode in the
  aired ordering, with the air date as a check. Monitoring and files follow
  the matches; a file whose episodes don't all match is left for
  `RescanSeries` to pick up from disk, and the report says so.
- **Dry run first:** the same code plans every change and reports it
  (counts, each item's action, every warning) before anything is written;
  the apply step runs that plan.
- **What's already there:** settings take Sonarr's values (quality
  definitions, and custom formats and profiles of the same name, such as
  sonarr-rs's defaults, are updated); tags and root folders are reused;
  series (by TMDB id), indexers, download clients and connections already
  in sonarr-rs (by name) are left alone. So an import can be run again.
- **Two ways in:** `sonarr-rs --import-sonarr <sonarr.db> [--dry-run]
  [--sqlite <program>]` on the command line (flags, as the binary's other
  one-off modes; it prints the report and exits non-zero if an item
  failed), and a page under Settings that runs the same importer as a
  queued command and shows the report. The page takes a path on the
  server; the database stays where it is.
- **The `ImportSonarr` command** (`path`, `dryRun`) can be queued through
  `POST /api/v5/command` by anyone with the API key, naming any path on
  the server. That's accepted: the key already grants full control, and
  the reader only opens a file read-only with `sqlite3` and reads Sonarr's
  tables. Its report is the command's message; a `commands` live topic
  (migration 25) refreshes the page when it finishes.

The reader never uses `SELECT *`: it names the columns it reads
(EpisodeFiles.MediaInfo alone made the owner's database take minutes).
Not-imported counts leave out Sonarr's rows that do nothing (a delay
profile with no delay, a disabled metadata writer).

Episodes match by a title unique on both sides first, then by season and
episode with agreeing air dates, absolute number, and a unique air date.
On the owner's library numbers-first paired about 100 episodes wrongly
(rotated or week-shifted orders) and missed 466 that titles catch.
Shows TMDB splits in two (one TVDB series, two TMDB series) aren't
handled; their other run's files stay unlinked.

Sonarr's TMDB id is trusted, but if TMDB no longer has it (TMDB merges
duplicates) the series is found again by its TVDB, then IMDb, id.

- Amended by D206: the import also keeps a file's date added, original
  path, release type and indexer flags, and the series' Added date.

## D36. Health checks run on request (2026-12-08)
Upstream keeps health results in memory and reruns each check on events
(a provider saved, an import failed) and every six hours, so a result
can be hours old. Every check sonarr-rs has reads state it already
stores: the last download poll's error, indexer back-off, the root
folders on disk. So `GET /api/v5/health` runs them all each time (a few
milliseconds) and is never stale; nothing is stored. `CheckHealth`
exists for clients that send it and runs every six hours, logging what
it finds.
- Ported: `ApiKeyValidationCheck`, `DownloadClientCheck` (the last
  poll's error instead of a live call), `IndexerRssCheck`,
  `IndexerSearchCheck`, `IndexerStatusCheck`, `RootFolderCheck`, with
  upstream's English messages (`{appName}` is sonarr-rs) and wiki links.
- v5's `HealthCheckReason` is a closed enum. Checks of our own (D15's
  folder checks) use the closest existing reason and say the specifics
  in `message`, so clients never meet an unknown value.
- D15's folder checks need the client's folders. The download poll
  stores them (`download_clients.folders`, migration 26) at most every
  15 minutes, so health still reads only stored state. A client whose
  last poll failed gets `DownloadClientCheck`'s error and no folder
  warnings from stale data.

## D37. Connections (2026-12-08)
Upstream calls them notifications; API v5 calls them connections
(`/api/v5/connection`, no bulk routes), and so does sonarr-rs.
- A provider kind like indexers and download clients (`ProviderKind`,
  now with `BULK`), in a new crate `sonarr-notifications`: Discord and
  Webhook first (the owner uses Discord). Both handle every event, as
  upstream's classes override every hook.
- The `on…` flags are stored as one `events text[]` (names without `on`,
  checked against the 13 events), not 13 columns; `includeHealthWarnings`
  is its own column. The resource gets `supportsOn…` and `link` from the
  implementation.
- Saving tests the connection (a real message), as upstream.
- Delivery goes through an outbox (migration 28): the event and one
  delivery per connection that wants it (upstream's rules: all required
  events on, tags shared with the series, health ignoring tags, warnings
  only with `includeHealthWarnings`) are written in the transaction that
  caused it, as a `Notice` snapshot, so a message says what was true then.
  A loop (`notifications::delivery`, every 5 s) leases due deliveries for
  5 minutes, sends, and retries after 1 m, 5 m, 15 m, 1 h, 3 h and 6 h
  before giving up; finished events are trimmed after 7 days.
  Exceptions: a series add is queued after the refresh that completes it,
  in its own transaction.
- Health changes: `CheckHealth` runs every 5 minutes and compares with
  the issues last announced (migration 29); as upstream, only a source
  that starts or stops failing is announced, and nothing in the first
  15 minutes after startup.
- Import complete, file delete, manual interaction (13b2), as upstream:
  import complete is queued with the `imported` state, listing every file
  the download gave, the common folder they went to, and the release from
  the grab's history (else the client's title). A file replaced by an
  upgrade is `EpisodeFileDeleteForUpgrade` (needs both delete events on),
  one missing at a disk scan `EpisodeFileDelete` with `MissingFromDisk`;
  files with no episodes are not announced. A blocked download is
  announced once: upstream keeps `HasNotifiedManualInteractionRequired`
  in memory, here it is a column (migration 30) so a restart doesn't
  announce it again.

## D38. Delay profiles (2026-12-08)
Upstream's delay profiles, in three parts: the profiles (14a), the delay
itself with pending releases (14b), and pending releases in the queue
and the UI with tags (14c).
- Stored in `delay_profiles` and `delay_profile_tags` (migration 31).
  Profile 1 is the default: no tags, order `int.MaxValue`, created with
  upstream's values (both protocols, Usenet preferred, no delay, bypass if
  highest quality on). A tag belongs to one profile at most (a unique
  key, as upstream's `DelayProfileTagInUseValidator`).
- `/api/v5/delayprofile` as upstream: its validators and messages, 405
  for deleting the default, `reorder/{id}?after=` with upstream's
  renumbering, deletes renumbering from 1. Unlike upstream, a `PUT` keeps
  the stored order (only `reorder` moves a profile), so a client can't
  move the default off the end.
- The profile for a series is the first by order whose tags meet the
  series' or that has none. It turns a protocol off (upstream's
  `ProtocolSpecification`, permanent `protocolDisabled`) and its
  preferred protocol ranks releases right after the custom format score,
  as upstream's `DownloadDecisionComparer`.
- The Sonarr import brings them over in Sonarr's order: its default
  updates ours, tagged ones are added unless a profile here already has
  one of their tags; untagged extras can't exist here and are skipped.
- The delay (14b) is upstream's `DelaySpecification`, a temporary
  rejection (`minimumAgeDelay`, "Waiting for better quality release")
  for RSS and automatic searches, never for a search the user started
  (interactive, or a command with the manual trigger). It lets a release
  through when its protocol has no delay, it is a better revision of a
  file's quality (preferred protocol, propers preferred), it is the
  profile's best quality or meets the format score (when those bypasses
  are on, preferred protocol only), the oldest release held for its
  episodes is older than the delay, or it is itself old enough.
- Pending releases are rows (migration 32: the release as the indexer
  gave it, its indexer, the matched episodes, the reason), unlike
  upstream's in-memory list backed by a table: each use reads them.
  `process_decisions` holds temporarily rejected releases (`delay`, or
  `fallback` when something in the run already took or holds its
  episodes) and releases no client took (`downloadClientUnavailable`).
  Each RSS sync judges them again with the feeds (indexers gone or
  backing off left out); one now rejected for good, or whose torrent or
  NZB its indexer answers 404 or 410 for (upstream's
  `ReleaseUnavailableException`), goes; any other fetch failure skips it
  and it stays held (D205); and a grab drops
  held releases for its episodes at its quality or lower. Series and
  indexer deletes take theirs with them.
- In the queue (14c), as upstream's `GetPendingQueue`: held releases but
  fallbacks, the best per series and episode group (quality, then the
  preferred protocol), with the reason as `status` and no tracked state,
  download id or output path; the estimate is the release's publish time
  plus the delay, or the next RSS sync when that is later. Queue ids are a
  31-bit FNV-1a of `pending-{id}` (upstream hashes the same text with
  SHA-1; ids only need to be stable and distinct). Removing one, as
  upstream, drops every held release of the series for the same season
  and episode numbers, blocklisting it first when asked; the status
  counts include them.
- 14d: `/api/v5/tag` as upstream (labels `a-z`, `0-9`, `-`, stored lower
  case; adding a label that exists gives that tag; a tag in use can't be
  deleted, 409) and `/tag/detail` (delay profiles, connections, indexers,
  download clients and series; the lists for things sonarr-rs lacks are
  empty). A rename to a label another tag has is a 409 (upstream's unique
  index fails with a 500). Settings > Profiles lists delay profiles in
  order with move up/down, and a form where tags are typed as labels; new
  labels become tags on save.

- Amended by D205: a held release goes only on a 404 or 410; another fetch
  failure skips it for the pass.

## D39. More download clients (2026-12-09)
Step 15: the clients upstream users have most, after the owner's
Transmission. 15a qBittorrent; 15b the usenet side (grabbing NZBs) with
SABnzbd; 15c NZBGet.
- qBittorrent is ported for its Web API v2 (qBittorrent 4.1 and newer):
  upstream's v1 proxy (qBittorrent 3.x, before 2018) is left out, and an
  API older than 2.0 fails the test with a version message.
- Everything else follows upstream's `QBittorrent` and `QBittorrentProxyV2`:
  the API key (Bearer) or the login cookie, kept and renewed on a 403;
  upstream's settings, validator and test (category creation, the
  ratio-removal and queueing checks, the inactive seed time warning);
  the state table; output paths from `root_path` or `content_path` (API
  2.6.1+; before that the save path and name stand in, where upstream
  reads the file list at import time); seed limits on add (API 2.8.1+) or
  afterwards; move to top, force start and series tags once the torrent
  is visible; a 409 on add rejects the release; seed limits from the
  torrent, the global settings and the cached seeding time.
- The indexer's seed time (`SeedGoal::idle_minutes`) is qBittorrent's
  seeding or inactive seeding time limit, as upstream's `SeedTime`.
- Usenet grabs (15b), as upstream's `UsenetClientBase`: the NZB is
  fetched from the release's download URL, checked as upstream's
  `NzbValidationService` (an `nzb` root with files; an indexer's `error`
  document reported), and uploaded as `{title}.nzb`; the client's id is
  the download id. A bad NZB is a release failure.
- SABnzbd follows upstream's `Sabnzbd` and `SabnzbdProxy`: API key or
  `ma_username`/`ma_password`; queue and history (the last 60, upstream's
  `DownloadClientHistoryLimit` default, not a setting here) by category;
  upstream's status rules (a paused queue pauses all but Force; the disk
  full message is a warning); the history output path is the outermost
  folder named as the download; removal from the queue or the history (a
  failed one for good); the test's version, API key, check-before-
  download, missing category, job folder and sorting failures, with the
  page to fix it after the detail. An encrypted download (`ENCRYPTED /`)
  is reported failed with "Encrypted download detected" rather than
  through a separate flag. SABnzbd has no post-import category.
- NZBGet (15c) follows upstream's `Nzbget` and `NzbgetProxy` for NZBGet 16
  and newer (2016): `append` with the `drone` parameter as the download
  id; upstream's legacy paths for NZBGet 12 to 15 are left out, and the
  test asks for 16.0. Queue and history (the last 60) by category, sizes
  joined from their 32-bit halves, the time left counting the downloads
  ahead, upstream's history status rules and message; removal through
  `editqueue` (queue, else history; NZBGet's own ids for downloads not
  grabbed here). Upstream also deletes a removed download's files from
  disk itself; here `GroupFinalDelete` and the cleanup (D15) cover it.
  The test checks the version, credentials, the category and
  `KeepHistory`.

## D40. Release profiles (2026-12-09)
Step 16a, the first of the four next features the owner chose (release
profiles, remote path mappings, renaming, import lists). Release profiles
follow upstream's `ReleaseProfile`, `ReleaseProfileService`,
`TermMatcherService` and v5 `ReleaseProfileController`; this lifts the
"not ported" notes of D24, D25 and D35.
- Storage: `release_profiles` keeps the terms and indexer ids as arrays;
  tags go in `release_profile_tags` with an `excluded` flag, so a tag can't
  be both and the tag API sees what uses it (`restrictionIds`,
  `excludedReleaseProfileIds`; a used tag can't be deleted). Indexer ids
  aren't foreign keys: as upstream, one that's gone never matches.
- Terms (`sonarr-profiles::release_profile`): `/pattern/modifiers` is a
  .NET-dialect regex (our `UpstreamRegex`; modifiers `i`, `x`, `m`, `s`
  and `n`), anything else a case-insensitive substring. A pattern that
  doesn't compile, or an unknown modifier, is matched as plain text where
  upstream's factory throws (rejecting the release with an error).
- A profile applies when enabled, the series has one of its tags (or it
  has none) and none of its excluded tags, and the indexer is one of its
  indexers (or it has none): upstream's `EnabledForTags`.
- The specifications: `ReleaseRestrictions` (must contain one of each
  profile's required terms, none of its ignored ones), `AirDate` (the
  restricting profile with the longest grace period; each episode must
  have aired that many hours before the release's publish date; an
  episode with no air date fails) and the season pack rule of
  `FullSeason` (a pack before every episode aired only if every applying
  profile allows it). They run in every mode, as upstream. The air date
  falls back to the episode's date at midnight UTC where TMDB gave no
  time (as elsewhere, D25); dates in the message are written as RFC 3339
  rather than .NET's default.
- API: `/api/v5/releaseprofile` with upstream's validators in its order
  (something to restrict; no blank terms; the indexers must exist when
  enabled; a grace period given; no tag in both lists). Unknown tags are
  a 400.
- UI: Settings > Profiles lists them below the delay profiles; the form
  takes terms one per line, indexers as checkboxes, tags and excluded tags
  as labels (new labels become tags).
- The Sonarr import brings them over (both Sonarr schemas: `IndexerId`
  before its migration 224, `IndexerIds` after), mapping tags and
  indexers to ours. A profile that restricts nothing is skipped, as one
  already here (same name, or same terms when unnamed). A profile limited
  to indexers none of which came is added disabled rather than applying
  to every indexer.

## D41. Remote path mappings (2026-12-09)
Step 16b. Upstream's `RemotePathMappingService` and v5
`RemotePathMappingController`, for a download client on another machine
or in a container.
- `sonarr-download::remote_path`: upstream's `RemapRemoteToLocal`. The
  first mapping for the client's host (any case) whose remote path holds
  the path swaps that prefix for its local path, comparing whole
  components with `/` or `\` (a Windows client's paths map to ours).
  `DownloadClient::with_path_mappings` applies it to every item's output
  path and to the client's folders, where upstream maps in each client
  (the same places: item output paths and output root folders). The
  client's host is its `host` setting, which every client here has.
- Upstream also has `RemapLocalToRemote`, but no client of ours uses it
  (upstream's uses are in clients not ported), so it isn't ported.
- The download monitor and the cleanup list (D15) read clients with the
  mappings; the folders the health checks use are stored already mapped.
- Paths are saved as directories (one trailing separator), as upstream's
  `Add`. Upstream's `Update` doesn't do that; here both do. A host and
  remote path already mapped is a 400 with upstream's message
  ("RemotePath already configured.", its `InvalidOperationException`);
  the table's unique key holds it. `PUT` answers 200, as upstream.
- Validation as upstream: host and remote path not empty, the remote path
  without a leading or trailing space; the local path valid, existing,
  not a system folder and not `/` (stopping at the first). Upstream's
  mapped network drive rule is Windows only.
- Not ported: upstream's `RemotePathMappingCheck` health check (it
  watches failed imports and guesses the missing mapping per client
  OS); a missing folder still shows in the import failure.
- UI: Settings > Download Clients has the mapping list and a form (the
  clients' hosts offered as suggestions).
- The Sonarr import brings mappings over. A mapping whose local path
  doesn't exist here is skipped (the API would refuse it), as is one
  already mapped.

## D42. Naming settings (2026-12-09)
Step 16c, renaming and organizing files, comes in parts: 16c1 the naming
settings and the name builder (this), 16c2 naming on import and for new
series folders, 16c3 the rename preview and the rename commands.
- A new crate, `sonarr-organizer`, ports upstream's `Organizer`:
  `FileNameBuilder` (every token but media info), `NamingConfig` with
  upstream's defaults (renaming off), `FileNameSampleService` and the
  validation rules and services. It's pure: callers pass the series,
  episodes, file and matched custom formats. Patterns go through our
  .NET-dialect regex, so tokens, separators, prefixes and suffixes,
  escapes, case rules, truncation (`{Series Title:30}`), multi-episode
  styles and the episode title ellipsis behave as upstream's. Names are
  limited as upstream on Linux (255 bytes a name, 4096 a path), and
  components are joined with `/`.
- Media info tokens (`{MediaInfo ...}`) are always empty: sonarr-rs reads
  no media info (D28). Upstream's samples carry media info; ours don't.
- Season titles: the builder takes them, but sonarr-rs stores none yet, so
  `{Season Title}` is empty.
- `naming_config` is one row (id 1), seeded with upstream's defaults. The
  two enums keep upstream's numbers.
- `/api/v5/settings/naming` (GET, GET and PUT by id: any id is the row,
  as upstream), and `/examples`, which takes the settings in the query
  (the saved ones without an id). Validation follows upstream: the
  multi-episode style in range, each format's rules (not empty, no
  illegal characters, the tokens it needs; the specials folder not a
  folder the disk scan skips), the custom colon replacement's characters
  when used, then that each sample parses back ("Produces invalid file
  names"). Upstream doesn't check the colon replacement number; here it
  must be 0 to 5, as the table holds.
- UI: Settings > Media Management has the Episode Naming section, with
  the examples for the saved settings (or for what was posted when a save
  fails).
- The Sonarr import replaces our naming settings with Sonarr's when they
  pass the same validation (otherwise the report says why they were
  skipped).

## D43. Naming on import and for new series (2026-12-09)
Step 16c2: the naming settings (D42) name what sonarr-rs writes.
- Imports follow upstream's `EpisodeFileMovingService`: the file goes to
  `BuildFilePath` under the series folder: the season folder format (when
  the series uses season folders) and the episode format, with the
  file's extension. The name is built from the series (title, year, ids,
  type), the file's episodes in the display numbering, the file's scene
  name, release group and hash, the quality definition's title and
  revision, and the custom formats the file matched (`{Custom Formats}`
  takes those marked "include when renaming").
- Renaming off is upstream's too: the file is named after its scene name,
  else its own name. This replaces D28's "the file keeps its name": a
  single-file download now takes the download's title.
- The scene name follows upstream's `SceneNameCalculator` and
  `SceneChecker`: the download's title (without a video extension) when
  the file is its only video and it isn't a season pack; else the file's
  name, or its folder's, when that looks like a scene release (dots, no
  spaces, a series title, a group and a known quality). It's stored as
  before.
- An empty format for the series' type (upstream's
  `NamingFormatException`) blocks the file with that message.
- New series: the folder in the root folder comes from the series folder
  format (title, year, TMDB and TVDB ids), as does the lookup's `folder`
  and the series-folder-as-root-folder check. `POST /series` reads
  `year` for that check, as upstream's resource has it.
- The fixed `Season {season}` helper and the default-only series folder
  name are gone; `CleanFileName` with defaults stays for torrent and NZB
  file names.

## D44. Renaming files (2026-12-09)
Step 16c3, the end of step 16c. Upstream's `RenameEpisodeFileService`,
the rename half of `EpisodeFileMovingService`, the v5
`RenameEpisodeController` and the Organize modal.
- The preview (`/api/v5/rename?seriesId=&seasonNumber=`, `/rename/bulk?
  seriesIds=`) lists each stored file whose path under the series folder
  would change, with upstream's order and resource (the id is the file's).
  Names come from the naming settings as an import's would (D43), with the
  file's stored scene name, group and quality and the custom formats it
  matches now. A series that doesn't exist is a 404 on the single route
  (upstream's lookup throws); the bulk route needs positive ids (400) and
  leaves out ids that don't exist. A file's season is its first episode's
  in the display ordering. No release hash is stored, so `{Release Hash}`
  is empty for stored files.
- `RenameFiles` (`seriesId`, `files`) and `RenameSeries` (`seriesIds`)
  run as upstream's: a file already in place is left; one whose
  destination is taken (other than by itself in another letter case) is
  skipped with a warning; folders are made as needed and folders left
  empty under the series folder are removed. Each move is renamed on disk
  first, then recorded in one transaction (the new path and
  `episodeFileRenamed` history per episode, with upstream's data); a
  failed record puts the file back. The command's message is upstream's
  last progress line.
- The `Rename` connection event is sent: the webhook's `renamedEpisodeFiles`
  (each file with `previousRelativePath` and `previousPath`) and Discord's
  "Renamed" message with the series title, as upstream's.
- UI: the series page has Organize, which lists the renames with
  checkboxes and queues `RenameFiles`; it says when renaming is off.
- Download imports now report the custom formats they matched in their
  notices.

## D45. Import lists, the lists themselves (2026-12-09)
Step 16d1, the first part of step 16d (16d2: exclusions; 16d3: the
sync). AniList and MyAnimeList need a sign-in and ids TMDB doesn't map,
so the owner dropped them (2026-12-09), with IMDb. Upstream's `ImportListFactory`,
the v5 `ImportListController` and Settings > Import Lists.
- New crate `sonarr-importlists`. Its implementations, with upstream's
  settings, validators, tests and fetching: `SonarrImport` (another
  Sonarr's `/api/v3/series`, its profile, tag, root folder and language
  filters, and the `getProfiles`, `getTags`, `getRootFolders` and
  `getLanguageProfiles` actions), `CustomImport` (upstream's JSON list
  of `tvdbId`s) and `PlexRssImport` (a Plex watchlist RSS feed; tvdb,
  imdb and tmdb guids). Items carry every id a list gives; matching them
  to TMDB (D9) is 16d3's.
- Upstream has no IMDb list. Its only RSS list is Plex's watchlist feed,
  so no general RSS list is offered either.
- `/api/v5/importlist` is a provider route like the others (schema, test,
  testall, action, bulk) with the series options as top-level fields:
  `enableAutomaticAdd`, `searchForMissingEpisodes`, `shouldMonitor`,
  `monitorNewItems`, `qualityProfileId`, `seriesType`, `seasonFolder`,
  `rootFolderPath`, `tagExisting`, `language`, plus upstream's read-only
  `listType`, `listOrder` and `minRefreshInterval`. The enums are stored
  by their API names. Saving checks upstream's rules: an existing root
  folder, an existing quality profile, a known language.
- Tags count import lists in `/api/v5/tag/detail`.
- UI: Settings > Import Lists, with the series options as switches and
  selects.
- The Sonarr import brings lists of the three implementations over, with
  upstream's enum numbers turned into names, the quality profile and tags
  mapped and the settings validated; a list whose root folder isn't known
  here is skipped. Nothing is fetched yet: lists are only stored until
  16d3.

## D46. Import list exclusions (2026-12-09)
Step 16d2. Upstream's `ImportListExclusion`, its v5 controller, the
exclusions table under Settings > Import Lists and the delete modal's
"Add List Exclusion".
- Upstream keys an exclusion by TVDB id. Series here are TMDB's (D9), so
  an exclusion holds a TVDB id, a TMDB id or both, each unique, and a
  title. The resource adds `tmdbId` beside upstream's `tvdbId` (0 when
  unknown).
- `/api/v5/importlistexclusion` is upstream's: paged (newest first;
  sort by `id`, `title`, `tvdbId`, and `tmdbId`), get (404), post (201),
  put (202), delete and bulk delete (204, unknown ids ignored).
  Validation: an id (`'Tvdb Id' must not be empty.` when neither is
  given), not excluded already (`This exclusion has already been
  added.`), and a title.
- `DELETE /api/v5/series/{id}?addImportListExclusion=true` excludes the
  series by its TVDB and TMDB ids and title, in the delete's
  transaction, unless one of its ids is excluded already.
- UI: the import lists page lists the exclusions with add, edit and
  remove; the series delete page has "Add List Exclusion".
- The Sonarr import brings exclusions over by TVDB id; ones without a
  TVDB id or already excluded here are skipped.
- The sync (16d3) will skip a list item when its TVDB or TMDB id is
  excluded.

## D47. The import list sync (2026-12-09)
Step 16d3. Upstream's `ImportListSyncService`,
`FetchAndParseImportListService`, `ImportListItemService`,
`ImportListStatusService`, `ImportListUpdatedHandler` and the v5
`ImportListSettingsController`.
- `ImportListSync` runs every 5 minutes, as upstream's. Without a
  `definitionId` it fetches the automatic-add lists whose minimum refresh
  interval passed since their last good fetch (Custom and Plex: 6 hours,
  Sonarr: 5 minutes) and that aren't backing off; with one it fetches that
  list now, whatever its automatic add, as upstream's `SyncList`. A
  changed list (`PUT /api/v5/importlist/{id}`) queues the one-list sync,
  as upstream; a new one (`POST`) does too, where upstream waits for the
  schedule. The provider routes gained a `saved` hook for both. Without a TMDB key
  the command fails as `RefreshSeries` does.
- What a good fetch returned replaces the list's `import_list_items`;
  items that match none of the new ones by TVDB, TMDB or IMDb id mark the
  list `has_removed_item_since_last_clean`. A failed fetch backs off with
  the indexers' arithmetic (D26) in `import_list_status`, keeping the
  items.
- Matching: an item's TMDB id, else TMDB's `/find` for its TVDB id, then
  its IMDb id (D9). Items already in the library (by any id) are not
  added; excluded ones (D46) are skipped by TVDB or TMDB id, also after
  matching. The rest are added through the same code as `POST
  /api/v5/series` (`series_adding.rs`, shared since this step) with the
  list's root folder, quality profile, series type, season folder,
  monitoring and tags; a list that gives seasons monitors those.
- The same series on two lists is processed once per list, so each
  list's tags reach it (added or already in the library); upstream keeps
  only the first list's item and loses the other's tags. TMDB is asked
  once per run for the same ids.
- The TMDB id an item was matched to is written back to the stored items
  (every list holding it) and carried over when the list is fetched
  again, so it isn't looked up again. A miss is stored too
  (`tmdb_lookup_failed_at`) and not asked again for a day: Sonarr lists
  are fetched every 5 minutes, and upstream asks again each time. A TMDB
  error stores nothing. Series here know only their TMDB id until
  their refresh stores the others, and the tag sync and the clean library
  run in the same command as the add; without this they would treat a
  series just added as on no list (and unmonitor or untag it).
- Tags: a list with "tag existing" `add` or `sync` gives its tags to
  series it lists that are in the library already; a `sync` list's tags
  leave series that no list carrying the tag holds, unless one of those
  lists hasn't synced successfully.
- Clean library (`/api/v5/settings/importlist`, one row in
  `import_list_config`): `disabled`, `logOnly`, `keepAndUnmonitor` or
  `keepAndTag`, run once every automatic-add list has synced successfully
  and one of them lost an item since the last clean; also tried when a
  list is deleted. Nothing is ever deleted, as in v5. `keepAndTag` needs
  a tag ("Tag must be specified"); a tag that doesn't exist is stored as
  none (the column refers to `tags`). `GET /{id}` answers with the id
  asked for, as upstream's `GetResourceById`.
- UI: Settings > Import Lists has Options (clean library level and tag)
  and Sync Now, which queues the scheduled sync (lists within their
  interval wait, as upstream's button).

## D48. Download client and indexer connections are kept (2026-12-09)
From the owner's review. Every poll, grab, search, RSS sync, cleanup and
removal built a new `DownloadClient` or `Indexer`, each with its own HTTP
client: no connection was reused, and qBittorrent signed in again every
minute (Transmission asked for a new session id too).
- `client_cache.rs` keeps one built client per download client id and
  one indexer per indexer id, with the implementation and settings (and
  the remove-completed flag) it was built from; a change of any of them
  builds a new one on next use. `DownloadClient` clones share one
  connection (`Arc` inside); remote path mappings are still added per use.
- Memory only, as a cache that is rebuilt after a restart; a deleted
  provider's entry stays until the process ends (ids aren't reused).
- Sessions still renew as before (qBittorrent on 403, Transmission on
  409), so a long-lived client survives the client's restart.
- The providers' `test` routes and import lists still build fresh: they
  test settings that may not be saved, and lists are fetched at most every
  5 minutes.

## D49. Moving and deleting series folders (2026-12-09)
From the owner's review: series delete with `deleteFiles=true` and a path
change with `moveFiles=true` answered 400. Upstream's `MoveSeriesService`,
`DiskTransferService.TransferFolder`, `SeriesService.UpdateSeries` and
`MediaFileDeletionService` (`SeriesDeletedEvent`).
- Moves: `PUT /api/v5/series/{id}?moveFiles=true` with a new path keeps
  the old `path`, stores the new one in `series.pending_path` (served as
  `pendingPath`, migration 39) and queues `MoveSeries {seriesId,
  sourcePath, destinationPath}` in the same transaction. While a move is
  pending, a path change is ignored (logged), as upstream.
- `MoveSeries` (disk access): a rename when the destination doesn't exist
  and both are on one filesystem; otherwise every file is moved into place
  (copied across filesystems, through the `.partial~` name) and emptied
  folders removed, refusing to remove a source folder with more than
  100 MiB left (upstream's check). Upstream's ignored names (`.nfs*`,
  `debug.log`, `*.socket`) are left. The path becomes the new folder when
  done, the old one when the move fails (the command fails with why); a
  missing source folder only updates the path. Episode files are stored
  relative to the series folder, so they follow. A restart mid-move reruns
  the command (queued commands survive), and a source that is gone with
  the destination there counts as done.
- Deletes: the folder is removed after the delete commits, in the
  background, as upstream's async handler. Upstream's guards: not when it
  is or holds another series' folder. Added here: not when it is or holds
  a root folder, nor a system folder. It is permanent: upstream moves to
  the recycle bin when one is set, and the recycle bin comes with
  `/settings/mediamanagement` (until then, as upstream without one).
- UI: Delete Series Folder on the delete page, Move Files on the edit page.

## D50. `/api/v5/episodefile` (2026-12-09)
From the owner's review: clients couldn't list, edit or delete episode
files. Upstream's v5 `EpisodeFileController` and
`MediaFileDeletionService.DeleteEpisodeFile`.
- `GET` by `seriesId` (404 for an unknown series) or `episodeFileIds`
  (400 with neither), `GET /{id}`; the resource as upstream's: path from
  the series folder, the season of the first episode the file holds, its
  custom formats and score by the series' profile, `qualityCutoffNotMet`
  by quality alone (upstream's `QualityCutoffNotMet`). `mediaInfo` is left
  out: sonarr-rs doesn't probe files.
- `PUT /{id}` (202) sets quality, release group and a scene name only when
  it is one (upstream's `SceneChecker`); `PUT /bulk` (200) also languages
  (never `Original`), indexer flags and release type; unknown ids are
  skipped.
- `DELETE /{id}` and `/bulk` (204): refused with 409 when the series' root
  folder is missing or has no folders (upstream's guard against an
  unmounted disk); the file goes from disk when it is there (permanently,
  as D49 says of the recycle bin), the record either way, with
  `episodeFileDeleted` history per episode (reason `Manual`) and the
  `EpisodeFileDelete` connection event.

## D51. Grabbing a held release now (2026-12-09)
From the owner's review: releases held back by a delay profile couldn't
be grabbed early. Upstream's `QueueActionController.Grab`.
- `POST /api/v5/queue/grab/{id}` and `/grab/bulk` (204) take a pending
  queue item's id (D38's hashed id) and send its release to a client now.
  Any other id answers 404; in bulk the first unknown id stops with 404
  after grabbing the ones before it, as upstream.
- The release is judged again for its series as at an RSS sync, only to
  rebuild what the grab records (quality, formats, languages); its
  rejections don't stop it, as upstream's `DownloadReport` checks nothing.
  It keeps the episodes it was held for. Afterwards it, and held releases
  for its episodes at its quality or lower, are dropped (upstream's
  `RemoveGrabbed`).
- Errors: an indexer, series or release that is gone, or the indexer
  refusing the download, answer 409; no client taking it answers 503.
- UI: a Grab now button on held rows of Activity > Queue.

## D52. `/api/v5/series/editor` (2026-12-09)
From the owner's review: no bulk edit or bulk delete. Upstream's v5
`SeriesEditorController`, `SeriesEditorValidator` and
`SeriesService.UpdateSeries(list, moveFiles)`.
- `PUT` (200 with the series): monitored, monitor new items, quality
  profile, series type, season folder, tags (add, remove or replace by
  `applyTags`) and a root folder. Everything is validated first (an
  existing root folder, an existing profile, and existing tags, which
  upstream doesn't check), then applied in one transaction. `language` is
  accepted and ignored: series have no language of their own here.
- A new root folder keeps the folder name and changes the path only;
  with `moveFiles` each series gets a `MoveSeries` (D49) to the folder the
  naming settings give, where upstream queues one `BulkMoveSeries`; a
  series already being moved keeps its path, as upstream.
- `DELETE` (204): each series as `DELETE /api/v5/series/{id}` with the
  body's `deleteFiles` and `addImportListExclusion`; unknown ids skipped.

## D53. Indexer and download client settings (2026-12-09)
From the owner's review: `/api/v5/settings/indexer` and
`/settings/downloadclient` were missing. Upstream's v5 controllers and
the `ConfigService` values behind them, one row each (migration 40) with
upstream's defaults.
- Indexer: `minimumAge` (minutes, usenet; upstream's
  `MinimumAgeSpecification`, a temporary rejection, so the release is
  held and judged again), `retention` (days, usenet;
  `RetentionSpecification`), `maximumSize` (MB;
  `MaximumSizeSpecification`, unknown sizes pass) and `rssSyncInterval`
  (0, or 10 to 120 minutes; saving reschedules `RssSync` at once, 0
  removes it from the schedule). The three specifications were missing
  before. Upstream's validation, plus a maximum size of at least 0.
- Download client: `enableCompletedDownloadHandling` (off: finished
  downloads aren't imported on the poll), `autoRedownloadFailed` and
  `autoRedownloadFailedFromInteractiveSearch` (a failed download's
  replacement search, by the grab's `releaseSource`), and
  `downloadClientWorkingFolders` (upstream's `NotUnpackingSpecification`:
  a file under a folder whose name starts with one isn't imported yet).
- `GET /{id}` answers with the id asked, as upstream. No UI yet: the
  options are API-only until Settings > Indexers and Download Clients get
  their options sections.

- Amended by D191: `rssSyncInterval` allows 10 to 1,440 minutes.

## D54. Media management settings and the recycle bin (2026-12-09)
From the owner's review: `/api/v5/settings/mediamanagement` was missing.
Upstream's v5 `MediaManagementSettingsController` (its validators) and
`RecycleBinProvider`.
- Stored as the API's JSON in one row (migration 41) and read over
  upstream's defaults, so a later field needs no migration. Enums are
  checked and stored by their API names.
- Used now: `recycleBin` (deleted series folders, episode files and files
  replaced by upgrades go there, under `<series folder>/<season folder>`,
  numbered `_2`, `_3`… on a clash; empty deletes permanently, as D49 and
  D50 did), `recycleBinCleanupDays` (`CleanUpRecycleBin`, daily as
  upstream: files recycled longer ago go, then emptied folders; 0 keeps
  them), `downloadPropersAndRepacks` (was always `preferAndUpgrade`),
  `copyUsingHardlinks` (off: torrents are copied),
  `minimumFreeSpaceWhenImporting` and `skipFreeSpaceCheckWhenImporting`
  (were a fixed 100 MB), `autoUnmonitorPreviouslyDownloadedEpisodes`
  (a file deleted by hand or missing from disk unmonitors its episodes).
- Stored for clients but not acted on yet: `createEmptySeriesFolders`,
  `deleteEmptyFolders`, `fileDate`, `rescanAfterRefresh`,
  `setPermissionsLinux`, `chmodFolder`, `chownGroup`,
  `episodeTitleRequired`, `skipFreeSpaceCheckWhenGrabbing`,
  `useScriptImport`, `scriptImportPath`, `importExtraFiles`,
  `extraFileExtensions`, `enableMediaInfo`, `userRejectedExtensions`,
  `seasonPackUpgrade`, `seasonPackUpgradeThreshold`.
- Validation as upstream: cleanup days ≥ 0; the recycle bin a valid,
  writable, existing folder that is not a root folder, above one, a system
  folder or a series' folder; a script path when script import is on;
  minimum free space ≥ 100; no archive or media extension among the
  rejected ones; a threshold of 0 to 100.

## D55. UI settings (2026-12-09)
From the owner's review: `/api/v5/settings/ui` was missing. Upstream's v5
`UiSettingsController`. Stored as the API's JSON over upstream's defaults
(migration 42; the first day of the week defaults to Sunday, the
invariant culture's), with upstream's rules: a known UI language id of
at least 1, a header colour of `gradient` or `fullColor`. Kept for API
clients: the server-rendered UI doesn't read them yet (dates, times and
the theme could follow).

## D56. General settings (option B) (2026-12-09)
From the owner's review, with the owner's choice of option B
(2026-12-09). Upstream's v5 `HostConfigController`.
- Config file fields: `bindAddress` and `port` (`[server] tcp_bind`; port
  0 means no TCP listener, the Unix socket only), `urlBase`,
  `trustedNetworks` (comma-separated), `allowedHosts` (comma-separated,
  D201) and `logLevel` (trace, debug, info, warn, error). A `PUT` that changes them rewrites the `--config` file
  through `toml_edit`, keeping comments and other keys, via a temporary
  file; they apply after a restart, as upstream's. `GET` and the `PUT`
  answer show what the file holds, read as the next start reads it, and a
  change is taken against that, so changing a field back before the
  restart is written too (D206; at first against what ran). A field left
  out of a v5 `PUT` body, or null, keeps the file's value; an explicit
  `port` 0 is still the Unix socket only (upstream refuses 0). Saves run
  one at a time, each through its own temporary file, the folder synced
  after the rename; a restore's config file takes the same turn. Without a
  config file the change answers 400. `SONARR_RS_*` variables still win over the file.
- Sign-in (`authenticationMethod` forms or external,
  `authenticationRequired` enabled or disabledForLocalAddresses) and the
  account (username, password with confirmation) change at once, as the
  UI's pages (D29). The password is never sent back.
- The API key can't be changed here (D11): a different `apiKey` answers
  400 naming `[auth] api_key`.
- Kept for clients (migration 43): instance name, application URL, proxy
  settings and certificate validation; the outbound clients don't use the
  proxy yet.
- Accepted and ignored: SSL (nginx terminates TLS), updates, backups,
  OIDC, analytics, launch browser, console log level, log size limit.
- New dependency: `toml_edit` (pure Rust, the `toml` crate's family).

- Amended by D60: backups are made; they are no longer accepted and
  ignored.
- Amended by D97: the outbound clients use the proxy settings.
- Amended by D201: `allowedHosts` is a config file field.
- Amended by D206: a change is taken against the config file, not what
  runs; a field left out keeps its value.

## D57. Disk space and file system browsing (2026-12-14)
From the owner's review list. Upstream's v5 `DiskSpaceController` and
`FileSystemController`, read-only, behind the API key as upstream's.
- `/diskspace`: the mounts from `/proc/self/mountinfo`, kept when they are
  storage (not a pseudo filesystem such as `proc` or `tmpfs`) and not under
  upstream's excluded folders (`/boot`, `/etc`, container runtimes' storage,
  `/docker/aufs`, `.timemachine`). Each root folder holding a series adds
  the mount it is on: upstream adds `Path.GetPathRoot`, always `/` on
  Linux, which says nothing about a library on its own disk. The label is
  the mount's source (`/dev/sda1`, `nas:/media`), as Mono's
  `UnixDriveInfo` gives. A disk whose space can't be read is left out.
  Sorted by path, ignoring case.
- `/filesystem`: upstream's lookup. An empty path lists `/`; a path is cut
  back to its last `/` unless `allowFoldersWithoutTrailingSlashes` is set
  and it is a folder. Folders end with `/`; upstream's special folders
  (`@eaDir`, `$Recycle.Bin`, ...) are hidden; symlinks count as what they
  point to; names sort ignoring case. A missing or unreadable folder
  answers its parent only. `parent` is null at `/`.
- `/filesystem/type`: `file` when a file is there, otherwise `folder`
  (upstream's rule, so nothing leaks about the disk).
- `/filesystem/mediafiles`: the video files under a folder at any depth,
  through the import's walker (D28), which also skips its excluded folders.

## D58. Language listing (2026-12-14)
From the owner's review list. Upstream's v5 `LanguageController`:
`/language` lists `Language.All` with Unknown and Original first, then by
name, each with `nameLower`. `/language/{id}` answers 404 for an id upstream
doesn't know, where upstream throws (a 500). `/localization/language` and
`/localization` need upstream's translation files, so they aren't served.

## D59. Restart and shutdown (2026-12-14)
From the owner's review list. Upstream's v5 `SystemController`.
- `POST /system/shutdown` flips the stop switch signals already use: the
  answer is sent, requests in flight finish, the listeners close (the
  socket file is removed), the worker and scheduler stop, exit code 0.
- `POST /system/restart` stops the same way, then `main` runs the program
  again with `exec`: same process id, arguments and environment, so
  systemd (`Type=simple`) and containers see no exit. Upstream starts a new
  process and exits; under a supervisor that would look like a crash. The
  program is `/proc/self/exe`, or the name it was started by when an
  upgrade replaced that file. If `exec` fails, the exit code is 1, so a
  supervisor's `Restart=on-failure` still brings it back.

## D60. Backups, with an optional database dump (2026-12-14)
The owner's choice: `pg_dump`, optional, off by default, never failing a
backup; a warning in the UI when it's on and can't be used.
- A backup is upstream's zip (`sonarr_backup_v{version}_{date}.zip` under
  `<folder>/scheduled|manual`) holding the config file, as upstream does
  when its database is PostgreSQL. With `[backup] database_dump = true` it
  also holds `sonarr-rs.dump`, a `pg_dump --format=custom` of the database
  (restore with `pg_restore`). `pg_dump_command` names the program
  (`pg_dump` on `PATH` by default).
- A dump that can't be made (no program, a version older than the server,
  a connection error) leaves a backup without it: the command still
  completes, its message and a warning log say why, and the
  `BackupDatabaseDumpCheck` health warning shows on System > Status until a
  dump succeeds. The check also runs `pg_dump --version`, so a missing
  program shows before the first backup. API v5 has no reason for it;
  `serverNotification` is used.
- `pg_dump` gets the database URL without its password (that goes in
  `PGPASSWORD`, out of the process list), with sqlx's spellings of libpq
  parameters (`ssl-mode`) renamed and sqlx-only ones dropped.
- Zips are stored, not compressed (the dump is compressed already), and
  owner-only (0600): they hold the database URL and the API key. They are
  written under a `.partial~` name and renamed when complete.
- The folder, interval and retention are the general settings, with
  upstream's rules (interval 1 to 7 days, retention 1 to 90, no `..`). An
  empty folder means `Backups`; a relative one is under the config file's
  folder (upstream: its app data folder). Scheduled backups older than the
  retention are removed before each scheduled backup; manual ones never.
- `Backup` is a scheduled task (the interval in days) and a command; a
  scheduled run makes a scheduled backup, any other a manual one.
- API: `GET /system/backup` and `DELETE /system/backup/{id}`, ids being
  upstream's hash of type and name. UI: System > Backup (list, Backup Now,
  download, delete); `/backup/{type}/{name}` serves a listed backup to a
  signed-in viewer, as upstream's path field points to.
- Restoring: D61.
- D56's "backups accepted and ignored" no longer holds.

- Amended by D206: retention runs only once the new backup is written, and
  the newest backup holding a dump is kept whatever its age.

## D61. Restoring a backup, the database at the next start (2026-12-14)
The owner's choice: automatic, at the next start.
- `POST /system/backup/restore/{id}` and `/restore/upload` (a `.zip`, up
  to upstream's 5 GB) answer `{"restartRequired": true}`; the UI asks
  first, then restarts (D59), as upstream's does. A file that isn't a
  sonarr-rs backup, or a dump with `pg_restore`/`psql` unable to run,
  is refused (400, upstream's `{"error"}` body) before anything changes.
- The config file is replaced at once (upstream's behaviour), written
  owner-only through a `.partial~` name. Without a config file in use it
  is skipped.
- A dump is staged in `sonarr-rs-restore/` beside the config file and
  loaded at the next start, after the server answers and before the
  migrations (`Database::connect_then`): `pg_restore --no-owner
  --no-privileges` writes the script, `psql ON_ERROR_STOP=1` runs
  `BEGIN; DROP SCHEMA public CASCADE; CREATE SCHEMA public;`, the script,
  and `COMMIT` once `pg_restore` has succeeded (D204; at first
  `--single-transaction`, which committed after a failed `pg_restore`, G6). Dropping the schema first means tables from a newer
  version don't survive into the older one; the one transaction means a
  failure leaves the database as it was. Then the migrations bring the
  restored schema up to date.
- The role must own the public schema (PostgreSQL 15+: the database
  owner), and the programs should be the server's major version (the
  `pg_restore` script of a newer one may hold commands an older `psql`
  refuses); both failures roll back.
- A failure never stops the start: the dump is renamed `.failed` so the
  next start doesn't try again, the error is logged, and the
  `BackupRestoreCheck` health error shows until the next start.
- `[backup] pg_restore_command` and `psql_command` name the programs
  (`PATH` by default); they're needed only for restoring a dump.

- Amended by D124: a restore drops the `logs` schema too.
- Amended by D204: `COMMIT` goes only after `pg_restore` succeeded, and a
  dump `pg_restore --list` can't read is refused at staging.
- Amended by D206: staging is all or nothing, the last restore wins, and
  the drops wait at most 30 seconds for locks.
- Amended by D207: one restore at a time, and a restore cut short is put
  right at the next start.

## D62. Manual import: listing and reprocessing (2026-12-15)
First part of manual import, from the owner's review list (D63 imports).
Upstream's v5 `ManualImportController` and `ManualImportService`.
- `GET /manualimport`: `seriesId` alone lists the series' files (with
  `seasonNumber`, that season's) and, with no season, the videos in its
  folder the library doesn't hold; `downloadIds` lists each download's
  output path (repeated ids once, unknown ones skipped); `folder` lists a
  folder, or one file. `filterExistingFiles` (default on) leaves out
  files the library already holds.
- A folder follows upstream's `ProcessFolder`: the series is `seriesId`,
  else the folder's name (a release title, else a clean title), else the
  download's. Known, every video under it is judged as an import would
  judge it (D8, D28); unknown, its own files are matched one by one (first
  folder, whole relative path, the download, the parsed series title) and
  each subfolder is processed on its own; over 100 files with no series,
  nothing is judged.
- Decisions are the import's (`decide_file`). Skipped files (sample, not an
  upgrade) are rejections here, since the user decides. Each rejection
  message maps to upstream's `ImportRejectionReason` and `RejectionType`
  (`rejection_reason`); an unmapped one is `unknown`. Episodes, custom
  formats and the score show only when the episodes are of one season,
  as upstream. Early rejections keep the quality the name (or download)
  gives.
- `POST /manualimport` judges items again (upstream's `ReprocessItem`):
  with `episodeIds` the file is judged for those episodes at the chosen
  quality and languages (`decide_chosen`; no multi-season check); with only
  a season it's rejected `noEpisodes`; otherwise it's processed as a file
  of the series. What the user set (languages, a known quality, release
  group, season, relative path) wins, as upstream's controller. A series
  that doesn't exist is 404; no items is 400.
- `id` is upstream's `GetHashInt31` of the path (`upstream_hash`, shared
  with backup ids); `qualityWeight` (GET only) is the default definition's
  weight plus ten per `REAL` plus the version.

## D63. Manual import: the `ManualImport` command (2026-12-15)
Second part of manual import (D62 lists). Upstream's
`ManualImportService.Execute`.
- Body as upstream's command: `files` (`path`, `folderName`, `seriesId`,
  `episodeIds`, `quality`, `languages`, `releaseGroup`, `indexerFlags`,
  `downloadId`) and `importMode` (`auto`, `move`, `copy`).
- Each file is imported at the episodes, quality, languages and release
  group chosen, without the specifications (upstream imports what the
  user picked as approved); unknown quality is parsed from the name, no
  languages fall back to the name's, then the series' original language.
  The import's own placement does the rest (D8, D28, D43): naming, season
  folder, replaced files to the recycle bin, history, notices. A file not
  there, or with no episodes, fails on its own; the command fails only
  when no file imported, its message listing why.
- Modes: `move` moves; `copy` copies (a hardlink when hardlinks are on);
  `auto` uses the download's way (usenet moves, torrents hardlink or
  copy) and moves a file no download holds. A file already inside the
  series folder always moves (a rename in place).
- With `downloadId`, history and notices carry the download, its
  `download_files` row records the file, and once the grabbed episodes
  (at least one) are all imported the download is `imported` with the
  import-complete notice. Without one, history's source title is the
  folder name, else the file's name, and `downloadId` is empty.
- Not ported: deleting a download's output folder afterwards (upstream's
  `ShouldDeleteFolder` for clients that can move files); leftovers show on
  Activity > Cleanup (D15). The untracked import-complete event isn't
  sent; each file's import notice is.

## D64. Manual import in the UI (2026-12-15)
Third part of manual import (D62 lists, D63 imports). Upstream's
`InteractiveImport` modal as a page: Wanted > Manual Import
(`/wanted/import`), over the API (D30).
- A folder field lists a folder's files (`filterExistingFiles` on); a
  queue row waiting on an import (`importPending`, `importBlocked`) links
  to the page with its `downloadId`.
- One row per file: import checkbox (checked when nothing rejects it and
  the series is known), series select, episodes as text codes (`1x02`,
  `S01E02`, several separated by spaces or commas), quality select (the
  revision kept in hidden fields), language select (one per file: the
  first one read is shown), release group, the rejections under the file
  name.
  Plain form fields named `<field>_<row>`, no script.
- Recheck posts the rows with a series to `POST /manualimport` and shows
  what comes back; codes the series doesn't have are named. Import queues
  `ManualImport` with the checked rows and the mode chosen (auto, move,
  copy) and opens System > Tasks; a checked row with no series or
  episodes is named and nothing is queued.

## D65. Importing series already on disk: the API (2026-12-15)
From the owner's gap list (2026-12-14), second after manual import.
Upstream's v5 `SeriesImportController`: `POST /series/import` takes
series resources, each with its existing folder as `path`.
- Each is checked and resolved as `POST /series` checks one (D18): the
  path rules, profile, tags, TMDB (or TVDB through TMDB). Every series is
  prepared before any is added, so one that can't be added adds none
  (upstream's `AddSeries(…, ignoreErrors: false)`); the same TMDB series
  or the same path twice in one request is refused the same way.
- 200 with the added series in the request's order; each is refreshed
  and its add options applied like a single add. A disk scan of its
  folder follows the refresh, as for any series.
- The UI (Add > Import) is D66.
- Amended by D214: an import resolves every item first and adds all or none.

## D66. Add > Library Import in the UI (2026-12-15)
Upstream's `AddSeries/ImportSeries` as a page over the API (D30, D65).
- The root folders with how many of their folders no series uses; a
  root folder's unmapped folders, ten a page, each looked up on TMDB by
  its name: a `tmdbid-`/`tvdbid-`/`imdbid-` tag as an id lookup (D16),
  else the name without a trailing `(year)`. Up to five matches in a
  select; ones already in the library are shown and can't be picked; a
  folder is checked when it has a match to add.
- One set of options for the page (monitor, quality profile, series
  type, season folder, search for missing), as upstream's footer.
  Import sends the checked folders, each at its own path, to
  `POST /series/import`; all or none (D65), its refusal shown on the page.
  Upstream looks each folder up as the row scrolls into view; here the
  page's ten are looked up when it renders.

## D67. Series images kept on disk (2026-12-15)
From the owner's gap list (2026-12-14), third. Upstream's
`MediaCoverService` and v5 `MediaCoverController`.
- Each series' poster and fanart are kept under `MediaCover/{seriesId}/`
  beside the config file (upstream's app data folder; the working
  directory without a config file, as backups, D60): `poster.jpg`,
  `poster-500.jpg`, `poster-250.jpg`, `fanart.jpg`, `fanart-360.jpg`,
  `fanart-180.jpg`, upstream's names. TMDB serves sized images, so nothing
  is resized and no image library is needed: the sizes are TMDB widths
  closest to upstream's heights (posters `w342`, `w185`; fanart `w780`,
  `w300`), the full size TMDB's `original`. TMDB has no banners.
- Fetched after every refresh (upstream's `SeriesUpdatedEvent`): a cover
  is fetched when a file is missing or TMDB's image path changed
  (`sources.json` in the folder notes the paths). A failure is logged and
  retried at the next refresh; it never fails the refresh. Files are
  written through a `.partial~` name. The image server gets no API key.
- `GET /api/v5/mediacover/{seriesId}/{filename}` and the UI's
  `/MediaCover/{seriesId}/{filename}` (the address resources carry, as
  upstream's) serve a cover, or its full size when the size asked for
  isn't there; only upstream's cover names are served.
- `GET /series` and `/series/{id}` give each kept cover a `url` with
  `?lastWrite=` (upstream's `ConvertToLocalUrls`); other resources that
  embed a series keep only `remoteUrl`. The series page shows the local
  poster when there is one.
- A deleted series' covers are removed with it.

## D68. The downloads-folder scan: `DownloadedEpisodesScan` (2026-12-15)
From the owner's gap list (2026-12-14), fourth. Upstream's
`DownloadedEpisodesScanCommand`, which download clients' post-processing
scripts and other apps send: `path`, `downloadClientId`, `importMode`.
- The path (a folder, or one file) is listed and judged as manual import
  lists it (D62, `filterExistingFiles` on); every file with a series,
  episodes and no rejection is imported as a `ManualImport` pick would be
  (D63), in the mode asked for (`auto` moves a file no download holds).
- `downloadClientId` naming a known download gives its series and grab to
  the decisions and its history and state to the import; an unknown one
  is logged and the path imported as a plain folder, as upstream.
- The message says what was imported and why the rest wasn't. Upstream
  completes a scan that imported nothing as "unsuccessful"; commands here
  have no such result, so it fails with the reasons. No path, or one that
  isn't there, fails too.
- Not ported, as for manual import (D63): deleting the source folder
  afterwards.

## D69. Extra files: subtitles and others (2026-12-15)
From the owner's gap list, first. Upstream's `ExtraService`,
`SubtitleService`, `OtherExtraService` and `ExtraFileManager`.
- Migration 44, `extra_files`: one table for upstream's three
  (`SubtitleFiles`, `ExtraFiles`, `MetadataFiles`) with a `kind`; rows go
  with their episode file and series (foreign keys), unique per path.
  Metadata files (D70) use the same table.
- When the media management settings' `importExtraFiles` is on, an
  imported episode brings the files beside it whose extension is in
  `extraFileExtensions` (`srt, nfo` → `.srt`, `.nfo`; exact case, as
  upstream): from its folder, and its subfolders when it came from a
  folder of its own (a download folder, a manual import with a folder
  name). Subtitles (upstream's 15 extensions) and other files match when
  their name starts with the video's or their season and episode numbers
  are the video's; a subtitle matching nothing is taken when the episode
  is the folder's only non-sample video (two videos at most). One `.nfo`
  per import.
- Names: the episode file's name plus upstream's suffix. Subtitles:
  `.{copy}` when several share language, tags and extension, the
  language's two-letter code, the tags (`Show - S01E02.en.forced.srt`).
  Others: `.{copy}` when several.
- Moved when the episode moved; copied (hardlinked when hardlinks are on)
  when it stays (torrents, copy mode). A file that can't be placed is
  logged and left.
- A rename moves them after the episode, keeping language, tags, title
  and copy (other extras keep their copy number, where upstream drops it
  and could collide). An upgrade or a delete sends them to the recycle bin
  with the old file; their rows go with its row.
- Not yet: picking up extras already in a series folder on a disk scan
  (upstream's `ExistingExtraFileService`), the v3-only `/extrafile` API (v5
  has none), and recycling extras when a disk scan finds an episode file
  gone (their rows go; the files stay).

## D70. Metadata consumers: the provider API (2026-12-15)
From the owner's gap list, second: metadata files, Kodi NFO first (the
owner's Jellyfin rewrite reads only the NFOs). This step is upstream's
`MetadataFactory` and v5's `MetadataController`; writing the files is D71.
- Migration 45, `metadata_consumers` with `metadata_consumer_tags`, as the
  connections' tables, plus `enable`. As upstream, which adds a definition
  for every implementation on start, the Kodi definition ("Kodi (XBMC) /
  Emby", `XbmcMetadata`) exists from the start, off, with upstream's
  `XbmcMetadataSettings` defaults.
- `/api/v5/metadata`: the shared provider routes (list, get, schema,
  create, update, delete, test, testall, action); no bulk routes, as
  upstream's v5 controller throws for them. `enable` is the resource's own
  property; testing passes (nothing to reach).
- Kodi is the only implementation for now; upstream's Roksbox, WDTV and
  Plex consumers can follow.

## D71. Kodi (XBMC) / Emby metadata files (2026-12-15)
Upstream's `MetadataService` and `XbmcMetadata`, for the enabled Kodi
consumer (D70). Files are `extra_files` rows with `kind = 'metadata'`,
consumer `XbmcMetadata`, upstream's `MetadataType` name and, for NFOs, a
SHA-256 of the contents, so an unchanged NFO isn't written again.
- When: after every refresh and rescan (upstream's
  `CreateAfterSeriesScan`): `tvshow.nfo`, series images and every episode
  file's NFO. After an import: the file's NFO, and the series' NFO when
  there is none yet (upstream's `CreateAfterEpisodeFolder`). A rename
  moves the episode's NFO and thumb to its new name.
- `tvshow.nfo` and episode NFOs as upstream writes them (declaration,
  two-space indent, element order, empty elements as `<x />`, `watched`
  kept from the NFO already there), with these differences for a
  TMDB-based library and for players that read nothing but the NFO (the
  owner's Jellyfin rewrite):
  - TMDB's id stands in where TVDB's is missing: in `<id>`, as the default
    `<uniqueid>`, and in the URL line (`https://www.themoviedb.org/tv/…`).
    A missing id has no `<uniqueid>` (upstream writes TVDB's even when 0).
  - Added: `originaltitle` when it differs, `sorttitle`, `year`,
    `runtime` (series and episode).
  - `namedseason` skips TMDB's generic names (`Season 2`, `Specials`).
  - Season and episode numbers are the display ordering's, as the files'
    names are.
- Not yet, for want of data: actors, episode ratings and stills (so
  `thumb` is empty, as upstream writes it with no image, and no
  `-thumb.jpg`), season posters, and `fileinfo` (no media info). Series
  images are the covers kept for the UI (D67): `poster.jpg` and
  `fanart.jpg` (TMDB has no banners), copied only when not there.
- A release's own `.nfo` imported as an extra (D69) where an NFO goes is
  kept as `…nfo-orig`, as upstream's `OtherExtraFileRenamer`.
- An upgraded or deleted episode file's NFO goes to the recycle bin with
  its other extras (D69), so `watched` doesn't survive an upgrade, as
  upstream.

- Amended by D74: actors, episode ratings, stills and season posters are
  written, from D73's data.

## D72. The metadata settings page (2026-12-15)
`/settings/metadata` (sidebar and settings index, after Connect, as
upstream): the consumers through the shared provider pages, with an
Enable switch and the implementation's checkboxes. Upstream keeps one
consumer per implementation, so the page offers no adding or removing;
editing and testing work as for the other kinds.

## D73. More TMDB data for metadata files (2026-12-15)
For NFOs that are all a player reads (the owner's Jellyfin rewrite), a
refresh now keeps what D71 lacked. Migration 46.
- The cast: `aggregate_credits` joins the details request (no extra
  call). `series.actors` holds upstream's `Actor` shape (`name`,
  `character`, `images` with a `headshot`), in TMDB's billing order, at
  most 50, each with the role they played in most episodes; nameless
  entries are dropped.
- Season posters: `ordering_seasons.images`, a `poster` for TMDB's own
  seasons (episode groups have none).
- Episode stills and ratings: the existing `episodes.images` gets the still
  as a `screenshot`; `episodes.ratings` (`votes`, `value`) only with votes.
- Views: `SeriesView.actors`, `SeasonView.images`, and on `EpisodeView`
  `images`, `ratings` and TMDB's episode id.
- Not yet in the API: v5's season and episode `images` stay as they were.

## D74. Cast, ratings, season posters and episode thumbs in Kodi files (2026-12-15)
D73's data, written as upstream's `XbmcMetadata` does:
- `tvshow.nfo`: an `actor` per cast member (`name`, `role`, `thumb` with
  the headshot's URL).
- Episode NFOs: `rating` when it has votes; `thumb` empty without a still,
  the still's URL with "Episode Metadata Image Thumbs", else none, as
  upstream. TMDB's episode id as a `uniqueid` (beyond upstream), the
  default when there is no TVDB id.
- Images, when not there yet: `season01-poster.jpg` /
  `season-specials-poster.jpg` and `<episode name>-thumb.jpg` from TMDB's
  original size. Fetched at refresh and rescan, which have the TMDB
  client; an import writes NFOs only and its thumb comes with the next
  refresh or rescan. A thumb follows a rename as the NFO does.

## D75. The calendar feed (2026-12-15)
Upstream's v5 `CalendarFeedController`: `GET /feed/v5/calendar/sonarr.ics`
(also `Sonarr.ics`, the name upstream's UI hands out: its routes ignore
case, axum's don't), behind the API key like `/api` (`?apikey=` works).
- Upstream's parameters and defaults: `pastDays` 7, `futureDays` 28,
  `tags` (ids or labels, any of them), `unmonitored`, `premieresOnly`,
  `asAllDay`, `includeSpecials`. Days count from today in UTC.
- Events as upstream: `UID:NzbDrone_episode_{id}`, confirmed with a file
  and tentative without, the overview, the network as category, a summary
  of `Title - 1x02 - Episode` (`Title - Episode` for daily series), an end
  after the series' runtime. RFC 5545 text: CRLF, lines folded at 75
  octets, `\`, `;`, `,` and newlines escaped (`ical.rs`, no new crate).
- Difference: TMDB gives most episodes a date and no time. Those become
  all-day events on their air date instead of events at midnight UTC.
- The UI calendar has an "iCal feed" link carrying the API key, as
  upstream's iCal link does.

## D76. Pushed releases (2026-12-15)
Upstream's v5 `ReleasePushController`: `POST /api/v5/release/push` takes
a release found elsewhere (autobrr, Prowlarr), judges it as RSS sync
judges a feed item and grabs or holds it the same way; the reply is the
decision as a `ReleaseResource`.
- Upstream's validation (title; a download or magnet URL; protocol;
  publish date) with FluentValidation's messages, and "Unable to parse"
  for a title that doesn't parse. The guid is `PUSH-` and the download URL.
  `protocol` takes names in any case or upstream's numbers; a publish
  date without an offset is UTC.
- Indexer and download client resolved as upstream: by id (which must
  exist) or by name (logged when unknown), and the two must agree. Upstream
  throws for an unknown id or a mismatch (a 500); here it's a 400.
- A named download client takes the grab (`process_decisions` gains the
  choice); history records `releaseSource` `ReleasePush`. One push is
  judged at a time (upstream's `PushLock`).
- A release from an indexer Sonarr doesn't have keeps its name, with
  priority 0 and no tags. (This said "upstream's default priority (25)"
  until 2026-12-25; that is a configured indexer's default. Upstream's
  push never sets `IndexerPriority`, so it is 0, as Denkeeper's movie and
  music pushes had it.) A push whose indexer is found takes that
  indexer's priority in all three libraries, where upstream leaves 0: a
  known indexer's releases then rank as its own feed's do. Upstream holds such a
  release with `IndexerId` 0, so migration 47 lets `pending_releases`
  hold one with no indexer; its name is kept in the stored release, and
  it is judged again with the next RSS sync like any held release.

## D77. Scene numbering from TheXEM (2026-12-15)
From the owner's gap list; the owner chose TheXEM only (not Sonarr's own
mapping service). Upstream's `XemService` and `XemProxy`, with the
mappings stored as D14 planned: a scene ordering of its own.
- After each refresh (upstream's `SeriesUpdatedEvent`): a series with a
  TVDB id that XEM maps (`/havemap?origin=tvdb`, kept three hours; a
  failed fetch keeps the old list), or that already uses scene
  numbering, gets XEM's mappings (`/all?id=…&origin=tvdb`). Upstream's
  ignored failures ("no show with the tvdb_id", "no single connection")
  mean no mappings.
- XEM's `tvdb` side is matched against TMDB's aired order, standing in for
  TVDB's: the library has no TVDB numbering. Upstream does the same match
  against its own (TVDB) numbers and only for series in official order;
  here every series has TMDB's aired order, whatever its display ordering.
  Where TMDB's aired order differs from TVDB's, mappings land on the wrong
  episodes; matching's evidence (D21) still weighs the orderings.
- Upstream's mapping and `ExtrapolateMappings` are ported as they are
  (`scene_entries`, pure). The ordering ("Scene (XEM)", provider `scene`)
  holds XEM's numbers (`mapped`), the extrapolated ones (`extrapolated`,
  upstream's unverified) and, for every other episode, TMDB's aired
  number (`fallback`, left out when a scene number took it), so it reads
  every release; migration 48 records which in `scene_source`.
  Upstream's unverified episodes that get no extrapolated number keep
  their fallback number and aren't flagged.
- `use_scene_numbering` follows XEM (upstream: `mappings.Any()`); when XEM
  stops mapping a series, its scene ordering goes, handing the display
  back to TMDB's aired order if it was the display one.
- API: episodes carry `sceneSeasonNumber`, `sceneEpisodeNumber`,
  `sceneAbsoluteEpisodeNumber` (mapped and extrapolated only, absent
  otherwise) and `unverifiedSceneNumbering`; the ordering is listed in
  `seasonTypes` (`scene`).
- Matching reads releases in the new ordering like any other (D21).
  XEM's scene names (`/allNames`) and searching indexers by scene
  numbers come next.
- Amended by D215: XEM mappings that name no episode keep the stored scene numbering.

## D78. Searching by scene numbers (2026-12-15)
Upstream's `ReleaseSearchService` asks indexers by scene numbers
(`SceneSeasonNumber ?? SeasonNumber` and so on). Here XEM's numbers
(mapped or extrapolated, D77) replace the display ordering's where there
are some:
- An episode search sends the scene season, episode and absolute number.
- A season search groups the season's episodes by scene season (upstream's
  `GetSceneSeasonMappings`, without scene titles): one search per group,
  for its own episodes; a group of one is searched as that episode, one
  the scene counts as season 0 as specials. Anime season searches cover
  every scene season of the season.
- Releases are still judged by which episodes they hold, so a scene
  season's pack counts for the episodes it holds.

## D79. XEM's scene names (2026-12-15)
Upstream's XEM scene mappings (`GetSceneTvdbNames`: `/allNames?origin=tvdb
&seasonNumbers=1`), fetched once every three hours for all series (kept
when a fetch fails), and written with each series' XEM update (D77)
whether or not XEM maps its numbers.
- They are the series' alternate titles (nothing else fills that table
  yet): the title, its parser-clean form, and the scene season it names,
  none for XEM's -1 (every season). A name whose season isn't a number is
  skipped, and Fate/Zero's later seasons, as upstream.
- Matching knows a release by any of them (series identities already read
  alternate titles).
- Searches send the names for every season, plus a season's own names for
  searches of that scene season; those that aren't the series' title are
  also its season scene titles (anime season packs), upstream's
  `SceneTitles` and `SeasonSceneTitles` without the rest of its scene
  mapping rules (no TVDB-origin mappings without XEM).
- API: the series' `alternateTitles` show them (`title`,
  `sceneSeasonNumber`).

## D80. Deluge (2026-12-15)
The owner's picks for more download clients: Deluge, rTorrent and the
blackhole folders; Deluge first. Upstream's `Deluge` and `DelugeProxy`
over the web UI's JSON RPC (`/json`).
- Settings, defaults (port 8112, password `deluge`, category
  `tv-sonarr`), labels, help text and validator as upstream (labels
  `^[-a-z0-9]*$`).
- `auth.login` keeps its cookie; the web UI is connected to the daemon at
  127.0.0.1 when it isn't; Deluge's error codes 1 and 2 (or a 408) log in
  and connect again once, as upstream.
- Adding: upstream's options (paused, no remove at ratio, the download and
  move-completed directories), a ratio goal (Deluge has no seed time), the
  label, and the top of the queue for "First" priority; the id is the hash
  Deluge returns. Items: upstream's states, removal when Deluge paused an
  auto-managed torrent past its stop ratio; torrents without a hash or
  name make the web UI reconnect once.
- Folder: upstream's order (completed directory, download directory, the
  label's move-completed folder, Deluge's move-completed folder, its
  download location). Upstream asks for the label's options even with no
  label, which fails without the Label plugin; here only with a category,
  and a failure means no label folder.
- The test: connection (version), then the Label plugin and the labels
  (added when missing), then listing torrents.

## D81. rTorrent (2026-12-15)
Upstream's `RTorrent` and `RTorrentProxy` over XML-RPC (rTorrent's SCGI
endpoint behind a web server, or ruTorrent's `plugins/rpc/rpc.php`). The
little XML-RPC needed (string and base64 parameters; strings, integers,
arrays and faults back) is written here, reading responses with
roxmltree (already used for NZBs), not a new crate.
- Settings, defaults (port 8080, path `RPC2`, priority Normal), help text
  and validator as upstream (a blank category is a warning).
- Adding: `load.start`/`load.raw_start` (`load.normal`/`load.raw` when
  adding stopped) with upstream's commands (label, priority other than
  Normal, directory), then upstream's wait for the torrent (ten tries,
  half a second apart): a magnet that doesn't resolve is logged, a file
  that doesn't appear fails the grab.
- Removal: rTorrent pauses nothing at its goals, so upstream compares the
  indexer's seed goal (from its grab history) with the ratio and time
  since finishing. Here the goal is kept with the torrent as a custom
  field (`d.custom=sonarr_rs_seed`, `ratio|minutes`) when adding, since
  the client has no history to look in; a torrent without one isn't
  removed, as upstream. Deleting data deletes the download's files here
  (upstream's `DeleteItemData`), as rTorrent won't.
- Marking imported: the post-import label and upstream's view, kept as
  `sonarr_imported` so rTorrent scripts written for Sonarr still work.
- The test: version 0.9.0 or newer, listing torrents, and the directory
  when the client is on this machine (upstream's directory validator,
  reduced to the folder existing).
- The item's seed ratio is rTorrent's thousandths divided by 1000;
  upstream passes the thousandths through.

## D82. Torrent and Usenet Blackhole (2026-12-15)
Upstream's `TorrentBlackhole`, `UsenetBlackhole` and `ScanWatchFolder`.
- Grabbing writes `<title>.torrent`, `<title>.nzb` or (with "Save Magnet
  Files") `<title>.magnet` into the drop folder; a magnet without that is
  refused, as upstream. The torrent blackhole prefers the `.torrent` file
  over a magnet (upstream's `PreferTorrentFile`, asked of the first
  candidate client), falling back to the magnet.
- There's no download id: the grab is recorded in history without one and
  nothing is tracked until the watch folder shows the result, as
  upstream. A grab with an empty id no longer makes a tracked download.
- The watch folder: its folders (not special ones) and video files
  (upstream's extensions, not extras), with upstream's file filters; an
  item is downloading until nothing in it changed for 30 seconds (a hash
  of paths, write times and sizes), and isn't hashed again after an hour
  unchanged. The category is upstream's fixed `sonarr`, so completed
  items import though nothing tracked them. Ids are the name and its
  time stamp; upstream also prefixes the client's name, which the client
  doesn't know here (ids are per client already). Locked-file checks
  (Windows) aren't ported.
- Removing deletes the item's files (the only way, as upstream); the torrent
  blackhole moves files only when "Read Only" is off.
- The test: both folders exist and take a file.

## D83. Telegram (2026-12-15)
Upstream's `Notifications/Telegram`, sending through the Bot API's
`sendMessage` with upstream's HTML text: the bold title, the message line,
then the selected metadata links (IMDb, TVDb, TVMaze, Trakt).
- Titles and message lines are upstream's (`NotificationBase` titles,
  `NotificationService.GetMessage`), in `upstream_message.rs` so later
  plain-text connections (Emby / Jellyfin) share them. Telegram titles
  Import Complete "Episode Downloaded", as upstream's does.
- "Include App Name in Title" prefixes `sonarr-rs - ` rather than
  upstream's `Sonarr - `; the test message says it's from sonarr-rs and
  links the repository instead of sonarr.tv.
- Every event but Rename, as upstream. Health messages carry no links.
- Settings, labels, help and the validator are upstream's (bot token and
  chat id required, topic id above 1 or empty, the link preview one of the
  selected links). A failed test names the field the Bot API's error
  points at (chat id, topic id, else the bot token).
- Errors never carry the request URL, which holds the bot token.
- The Sonarr import takes Telegram connections, and the Deluge, rTorrent
  and blackhole clients (D80–D82), which it had been skipping.

## D84. Emby / Jellyfin (2026-12-15)
Upstream's `Notifications/MediaBrowser` ("Emby / Jellyfin"), with its
settings, labels and validator.
- "Send Notifications" posts an admin notification (Emby only) titled
  `sonarr-rs - <title>` with upstream's message line (D83's shared port).
  Upstream's Sonarr logo isn't sent.
- "Update Library" (on by default) asks the server for its series of the
  series' year, takes the paths of those matching by id (TVDB, IMDb,
  TVMaze, TMDB), else by name, adds the series folder (mapped from "Map
  Paths From" to "Map Paths To", in the target's separators), and posts
  each to `/Library/Media/Updated` as Created (imports, series added),
  Modified (renames) or Deleted (file or series deletes).
- No update queue: each notice updates at once rather than upstream's
  batch per host, as notices are delivered one by one from the outbox.
  A failed notice is retried whole (notification and update).
- Every event but Manual Interaction, as upstream. The test reads
  `/System/Configuration` (401 names the API key) and, with notifications
  on, sends one (404 points Jellyfin users at turning them off).
- Upstream's `IsValidHost` and URL base rule now live in sonarr-provider,
  shared with the download clients.

## D85. Renamed to Denkeeper (2026-12-15)
The project is now **Denkeeper** (the owner's choice; sister project of
Foxden, whose brand guide it follows). Earlier entries in this file and in
HISTORY.md keep the old name and paths as they were written.
- Renamed: the crates (`sonarr-*` → `denkeeper-*`), the binary
  (`denkeeper`), the stylesheet and script, user agents, the database
  connection's application name, the session cookie (users sign in once
  more), the default sign-in name for new installs, log file names
  (`denkeeper.YYYY-MM-DD.txt`), the backup's dump (`denkeeper.dump`), the
  example service and config, and all wording.
- Environment variables are `DENKEEPER_*`; each still answers to its old
  `SONARR_RS_*` name when the new one is unset, `--config`'s too.
- Still read: log files named `sonarr-rs.*.txt`, log archive days written
  as `sonarr-rs-log-day`, and backups holding `sonarr-rs.dump`.
- Kept, because something outside relies on them: the API (`appName`
  "Sonarr", routes, fields), backup file names (`sonarr_backup_*.zip`,
  upstream's), rTorrent's `sonarr_rs_seed` field and `sonarr_imported` view
  (held by existing torrents), the blackhole's `sonarr` category and Kodi's
  `uniqueid type="sonarr"` (upstream's), the `--import-sonarr` option and
  `sonarr_import` module (they are about Sonarr), and migrations (their
  checksums are recorded).
- The GitHub repository is still `lordkitsuna/sonarr-rs`; renaming it is the
  owner's (GitHub redirects the old address).

## D86. The Ember theme (2026-12-15)
The web UI follows the Foxden brand guide (its "Ember" design system), so
the two projects look like one family.
- Colours, radii, shadows, type and motion are the guide's tokens, named as
  it names them (`--bg`, `--accent`, `--on-accent`, ...). The stylesheet's
  own role names now point at them; Sonarr's palette is gone.
- Dark only, as Ember is: the light/dark switch and its script are
  removed. The v5 UI settings' `theme` value is still stored for clients.
- The guide's rules: one gradient button per view (`.button.primary`),
  dark text on orange, warm greys only, `accent-wash` for the current nav
  section and `accent` for the current page, a 2px amber focus ring, Inter
  at 15px, 0.15s colour changes, and none with reduced motion.
- The mark is a placeholder built as the guide asks for Denkeeper: Foxden's
  construction (a flat shape in the gradient on a `bg-raised` rounded
  square, cream accent, dark `on-accent` detail) with its own silhouette, a
  den with fox ears and a keyhole in the entrance. It is also the favicon.
  The final mark, wordmark and favicon set are still to be designed.

- Amended by D125: no longer dark only: the theme setting picks Auto,
  Light or Dark.

## D87. Extra files already on disk (2026-12-15)
From the owner's list (2026-12-15), first. Upstream's
`ExistingExtraFileService` with its metadata, subtitle and other
importers, run after each `RescanSeries` of a series whose folder exists.
- The candidates are the folder's files that aren't videos, with the disk
  scan's folder and file exclusions, and no row yet. Rows whose file is no
  longer there are forgotten first (upstream's `Clean`).
- In upstream's order: Kodi's files by name (`poster|banner|fanart`
  images, `seasonNN-` and `season-specials-` images, `-thumb` images,
  `tvshow.nfo`, and an episode-like `.nfo` holding Kodi's tags, read up to
  10 MB), whether or not the Kodi consumer is on, as upstream; then
  subtitles (upstream's 15 extensions; language and tags from the name);
  then any other file with an extension.
- Episode extras need their name to parse and match episodes that all
  share one episode file; otherwise they're skipped (upstream stores a 0
  file id, which our foreign key can't hold).
- Unlike imports, this ignores "Import Extra Files" and its extension
  list, as upstream does.

## D88. Extras of episode files gone from disk (2026-12-15)
From the owner's list (2026-12-15), second. Upstream's `ExtraFileService`
on `EpisodeFileDeletedEvent` with reason `MissingFromDisk`: when
`RescanSeries` finds an episode file gone, the extras still on disk with
it (subtitles, other files, Kodi's episode NFO and thumb) go to the
recycle bin, or are deleted when there is none; their rows go with the
file's row, as before. Upstream's `NoLinkedEpisodes` cleanup, which keeps
the files, has no counterpart here: rows are never removed that way.

## D89. Deleting source folders after an import (2026-12-15)
From the owner's list (2026-12-15), third; what D63 and D68 left out.
Upstream's `ShouldDeleteFolder` and the deletes after `ManualImport` and
`DownloadedEpisodesScan`.
- The rule: every video left in the folder (all subfolders, none
  skipped) has a name that parses and is a sample (D28's name rule), and
  no `.rar` over 10 MB is left. An unreadable folder stays.
- `ManualImport`: for each download a file came from, once its files are
  imported, the download's output folder goes when its client lets files
  move (`canMoveFiles`), as upstream. Files no download holds leave their
  folder, as upstream.
- `DownloadedEpisodesScan`: a folder that imported something goes when the
  mode moves (`move`, or `auto` with no download or one whose client lets
  files move). A `copy` leaves it.
- Deleted for good, not to the recycle bin, as upstream. Never a root or
  series folder, or one holding or inside one (a guard of our own; upstream
  refuses to import from series folders instead).
- Amended by D212: the scanned folder goes only when its own name gave the item, or it is the named download's output; never a client's own folder.

## D90. Season and episode images in the v5 API (2026-12-15)
From the owner's list (2026-12-15), fourth; D73 stored them. As upstream's
v5 controllers:
- `GET /series` and `/series/{id}` with `includeSubresources=seasonImages`:
  each season's `images` (TMDB's poster, from the display ordering's
  seasons); absent otherwise.
- `GET /episode`, `/calendar` and `/wanted/{missing,cutoff}` with
  `includeSubresources=images`: each episode's `images` (TMDB's still as a
  `screenshot`); `GET /episode/{id}` and the calendar and wanted items by id
  always have them.
- Only remote URLs: upstream caches series covers locally but not season
  or episode images either.
- Subresource names are read case-insensitively and unknown ones are still
  ignored (upstream answers 400); `series` and `episodeFile` on `/episode`
  stay unimplemented.

## D91. Roksbox, WDTV and Plex metadata (2026-12-16)
From the owner's list (2026-12-15), last. Upstream's `RoksboxMetadata`,
`WdtvMetadata` and `PlexMetadata`, beside Kodi (D70, D71).
- Migration 49 adds their definitions, off, with upstream's defaults (as
  Kodi's in migration 45); `/api/v5/metadata/schema` lists all four.
- Written when Kodi's are (after a refresh or rescan, after an import,
  moved after a rename), tracked in `extra_files` the same way: XML and
  `.plexmatch` rewritten only when their hash changes, images only when not
  there yet.
- Roksbox: `<episode>.xml` (a `<video>` per episode: title, air date,
  genres, three actors, overview, runtime, `mpaa` from upstream's list
  else `UNRATED`), `<series folder>.jpg`, `Season N/Season N.jpg`,
  `<episode>.jpg`. WDTV: `<episode>.xml` (a `<details>` per episode),
  `folder.jpg`, `Season N/folder.jpg`, `<episode>.metathumb`. The series
  image is the poster cover (D67); season and episode images are TMDB's
  season poster and still, fetched as Kodi's are. Season images go only
  into existing `Season N` folders; as upstream, `Specials` folders get
  none.
- Both write `<episode>.xml`: with both on, the last one wins, as upstream.
- Plex: `.plexmatch` with title, year, TVDB and IMDb ids, and with
  "Episode Mappings" a line per episode file (`S01E01-E02`, `SP05` for
  specials).
- An extra of another kind (a release's own file) at one of these paths is
  left alone and nothing is written there; Kodi moves such files aside
  instead (D71).
- The extras scan (D87) recognises their files too, after Kodi's, as
  upstream's `FindMetadataFile`s do (an `.xml`'s root element tells
  Roksbox's from WDTV's).

## D92. Options pages for the settings resources (2026-12-16)
The owner's leftovers (2026-12-15), first: the UI for D53, D54 and D55.
- `/settings/indexers/options`, `/settings/downloadclients/options`,
  `/settings/mediamanagement/options` (linked as "Options" from their
  pages) and `/settings/ui`: one form each over its
  `/api/v5/settings/...` resource, with upstream's labels, help and
  choices, grouped as upstream's pages group them.
- Saving reads the resource, puts the posted values over it (an unticked
  box is off) and `PUT`s it through the API, so the API's validation
  applies; its failures show by their field, the form keeping what was
  posted.
- Settings the server doesn't act on yet show anyway (as stored for API
  clients, D54, D55).

## D93. Media management: folders, dates, permissions, rescans (2026-12-16)
The owner's leftovers, second: D54's stored-only fields that shape files
and folders, as upstream uses them.
- `createEmptySeriesFolders`: a scan of a series whose folder is missing
  makes it (unless `deleteEmptyFolders` is on, as upstream). A scan whose
  root folder is empty now changes nothing, as upstream (an unmounted
  share): before, its files were forgotten.
- `deleteEmptyFolders`: after a scan, empty subfolders go and the series
  folder too when nothing is left (`RemoveEmptySeriesFolder`); the same
  after an episode file is deleted through the API.
- `fileDate` (`localAirDate`, `utcAirDate`): an imported or renamed file,
  and every file on each scan, gets its first episode's air time as its
  modification time (UTC air date: the UTC wall time read as local, as
  upstream), keeping its fraction of a second; before 1970 sets the epoch.
- `setPermissionsLinux` with `chmodFolder` and `chownGroup`: imported and
  renamed files get the mask without execute bits, the folders an import
  or rename makes (and a created series folder) the mask itself; a
  three-digit mask keeps setuid/setgid/sticky bits already there, a
  four-digit one sets them. Saving checks the mask as upstream's
  `FolderChmodValidator` does, except that the four-digit masks pass
  (D201). The group is a gid or a name from
  `/etc/group` (std's `chown`, no libc).
- `rescanAfterRefresh`: `never` skips the scan after a refresh, and
  `afterManual` scans only after a refresh a user started; a new series is
  always scanned.
- Not covered: extra files keep their own permissions (upstream sets them
  on subtitles).

- Amended by D201: four-digit masks pass the check on saving.

## D94. Media management: decisions (2026-12-16)
The owner's leftovers, third: D54's stored-only fields that decide.
- `seasonPackUpgrade` and `seasonPackUpgradeThreshold` (upstream's
  `UpgradeDiskSpecification`): a season pack replacing files is taken when
  `all` its episodes are upgradable (missing ones count), when `any` is,
  or when the `threshold` percentage is reached; the rejection names the
  mode and the configured threshold, as upstream's does.
- `skipFreeSpaceCheckWhenGrabbing` (upstream's `FreeSpaceSpecification`):
  unless skipped, a release must fit in the series folder's free space
  (its nearest existing folder) leaving `minimumFreeSpaceWhenImporting`;
  read once per decision batch, as upstream caches it briefly.
- `episodeTitleRequired` (upstream's `EpisodeTitleSpecification`): when
  renaming names the episode title, a file whose episodes aired in the last
  48 hours (or have no air time) without a title, or titled "TBA", isn't
  imported yet (a temporary rejection, so the download is tried again).
  "Only for Bulk Season Releases" applies it only when four or more of the
  season's episodes air at the same time; upstream counts by the episode
  number there, a slip; the season is used here. Files already in the
  series folder aren't exempt here (upstream exempts them; this check
  doesn't run on rescans anyway).

## D95. Rejected file extensions and Fail Downloads (2026-12-16)
The owner's leftovers, fourth: `userRejectedExtensions` (D54) with the
indexers' `failDownloads` (0 executables, 1 potentially dangerous, 2 the
user's extensions; Torznab defaults to 0 and 1), as upstream.
- At import: a download with no video to import is checked for
  dangerous (`.arj .lnk .lzh .ps1 .scr .vbs .zipx`), executable
  (`.bat .cmd .exe .sh`) and user-rejected files, in that order. If the
  grab's indexer fails that kind, the download goes to `failedPending`
  and is failed, blocklisted and searched again; otherwise it is blocked
  with upstream's "Caution: Found ..." message. Upstream asks the client
  for the files; the output folder is read here. The indexer is found by
  the name the grab recorded; a download not grabbed gets the plain "No
  files found" warning, as upstream.
- At grab (`ValidateFileNames`): a torrent file's file list is checked
  against the kinds the indexer fails; a match is blocklisted with source
  `TorrentFileValidation` and not sent (409 for an interactive grab).
  Magnets carry no file list and aren't checked, as upstream; a file list
  that doesn't read is let through.

## D96. Script import (2026-12-16)
The owner's leftovers, fifth: `useScriptImport` and `scriptImportPath`
(D54), as upstream's `ImportScriptService`. Movies and music run it too
since D202. Each imported file (download
or manual import) runs the script with the source and destination as
arguments and upstream's `Sonarr_*` environment: the names scripts
written for Sonarr read, kept as D85 keeps such names
(`Sonarr_InstanceName` is "Denkeeper", as the connections send;
`Sonarr_ApplicationUrl` the stored general setting; air dates in UTC are
RFC 3339). Its stdout and
stderr lines are read as upstream's: `[MediaFile]`, `[ExtraFile]`,
`[PreventExtraImport]`, `[MoveStatus] MoveComplete | RenameRequested |
DeferMove`.
- `DeferMove`: imported as without a script.
- `MoveComplete`: the file the script named (else the destination) is
  recorded; it must be in the series folder. `RenameRequested` moves it
  to the naming settings' path first.
- A non-zero exit or wrong output blocks the import with upstream's
  message. The script runs with no time limit, as upstream.
- Named extra files are picked up by a look at the series folder (D87),
  not one by one; the source's extras are imported unless
  `[PreventExtraImport]`.
- Without media info (not supported; `enableMediaInfo` stays stored
  only), the `MediaInfo` variables are left out, as upstream does when it
  has none. Replaced files are recycled after the script here, so
  `Sonarr_DeletedRecycleBinPaths` is empty and `Sonarr_DeletedDateAdded`
  is not set.

- Amended by D202: movies and music run the script too.

## D97. The outbound proxy (2026-12-16)
The owner's leftovers, last: D56 kept the proxy settings without using
them. Now every outbound client (TMDB, XEM, indexers, download clients,
torrent and NZB fetches, import lists, connections) goes through the
proxy, as upstream's `HttpProxySettingsProvider`.
- New crate `denkeeper-http`: the proxy in use, process-wide, read per
  request through `reqwest::Proxy::custom`, so saving `/settings/general`
  applies it at once, to cached clients too. It is read from the database
  at start.
- Types: HTTP, SOCKS4 and SOCKS5 (host names resolved by the proxy, as
  upstream's SOCKS5). Credentials when a username is set. An empty host is
  127.0.0.1, as upstream. reqwest's `socks` feature adds no crates; SOCKS
  needs its TLS build, which every client here has.
- Bypass: "Bypass for local addresses" sends loopback addresses,
  `localhost` and names without a dot direct (.NET's `WebProxy` rule; the
  machine's own other addresses aren't looked up). The filter is
  comma-separated: host patterns where `*` matches anything, matched
  against the host only, and address ranges (`10.0.0.0/8`).
- Without a proxy, reqwest's own `*_PROXY` environment variables still
  apply, as before.
- `certificateValidation` is still stored only.

## D98. Movies beside shows (Radarr) (2026-12-16)
The owner: much of what Sonarr and Radarr do is the same, so Denkeeper
does both. Plan: PLAN.md step 17. The owner's choices:
- **API**: Radarr's API v3 at `/api/v3`, beside Sonarr's v5 (Denkeeper
  serves no Sonarr v3, D6, so the paths don't clash). The same API key.
  `/api/v3/system/status` says `appName` "Radarr" so clients (Overseerr,
  Prowlarr) see a Radarr; each client adds Denkeeper twice, once as
  Sonarr and once as Radarr, with the same URL and key.
- **Profiles**: quality definitions, quality profiles, custom formats,
  delay and release profiles are separate per library, as in the two
  apps: movies have qualities shows don't, and each API numbers its own.
- **Providers**: indexers, download clients and connections are entered
  once in the UI with a checkbox per library. Behind it, each library
  has its own copy (its own id and fields, so each API matches upstream
  exactly and Prowlarr can sync each), linked to the others; a change to
  the shared fields (name, host, credentials, priority, enabled) through
  either API or the UI updates every copy, while library fields
  (categories, the movie or TV category) stay per copy. Downloads are
  told apart by what was grabbed, so a client shared by both is polled
  once.
- **Shared as one**: tags (labels, one id in both APIs), the account and
  sign-in, general settings, backups, logs, the command queue.
- **Separate per library**: root folders, naming, media management,
  quality and profile settings, import lists, the library itself (movies
  get their own tables, not series rows).
- **Radarr import**: last, like the Sonarr import (step 17j).
- Amended by D232: Sonarr's v3 is served under `/sonarr/api/v3`, so the
  two v3 APIs don't share a path.

## D99. Movie metadata from TMDB (2026-12-16)
Step 17b1. Radarr asks its own metadata server, which reads TMDB;
Denkeeper asks TMDB directly with the user's key (D13), so upstream's
`SkyHookProxy.MapMovie` is followed over TMDB's
`/movie/{id}?append_to_response=alternative_titles,release_dates,videos,keywords`.
- Release dates come from the certification country (Radarr's
  `CertificationCountry`, default US; a setting with the movie media
  management, 17h), else the earliest anywhere: in cinemas from the
  theatrical releases (TMDB types 3 and 2), digital (4), physical (5).
  The year is TMDB's release date's; the secondary year the premiere's
  when it differs. The status follows `MapMovie` exactly (announced, in
  cinemas, released 90 days after cinemas without a home release, or
  once digital or physical has passed).
- The certification is the country's first non-empty one; the studio
  the first production company; the trailer the first official YouTube
  trailer, else the first one. Ratings carry TMDB's only: IMDb, Rotten
  Tomatoes, Metacritic and Trakt come from Radarr's server and aren't
  in TMDB.
- Not kept: translations and recommendations (no consumer yet).
- Clean titles use the shows' approximation until the movie parser
  (17e) ports `CleanMovieTitle`; sort titles follow
  `MovieTitleNormalizer`. Title slugs are the title's slug and the TMDB
  id (`the-matrix-603`), as Radarr.
- Lookup terms: `tmdb:`/`tmdbid:`, `imdb:`/`imdbid:`, a bare IMDb id,
  IMDb and TMDB links, or a title with an optional trailing year; the
  parser (17e) takes over reading titles.
- A refresh of a movie TMDB no longer has marks it `deleted` and keeps
  it, as upstream.
- Movies are their own tables (`movies`, `movie_tags`,
  `movie_alternative_titles`), not series rows; `root_folders` gains a
  `library` column (`series` or `movies`).

- Amended by D127: translations are kept, and clean titles are Radarr's
  `CleanMovieTitle`.

## D100. Movie qualities (2026-12-16)
Step 17b2. Radarr's qualities are not the shows' with extras: the ids
differ (Radarr's Bluray-480p is 20, Sonarr's 13; Remux-1080p is 30, not
Sonarr's 20), there are sources and modifiers Sonarr lacks (CAM,
Telesync, Telecine, Workprint; Regional, Screener, BR-DISK, Remux), and
the weights and default sizes differ. So movies get their own quality
table (`denkeeper_parser::movie_quality`, ported exactly), their own
definitions and profiles (`denkeeper_profiles::movie_profiles`,
`movie_quality_definitions`, `movie_quality_profiles`; migration 51),
seeded with Radarr's defaults and kept equal to the Rust defaults by a
test, as the shows' are.
- Radarr's profile items carry no sizes (they live on the definitions),
  and its profiles have a `language` (default -2, Original); both are
  kept as Radarr has them.
- Definitions keep Radarr's weight as a column (the API shows it); only
  titles and sizes are the user's.
- `movies.quality_profile_id` now references the movie profiles.
- The judging logic (`QualityProfile`, the upgrade rules) is still the
  shows'; it is made to work over either quality table when movies are
  searched (17d, 17g).

## D101. The first Radarr API v3 routes (2026-12-16)
Step 17b3. `/api/v3` beside `/api/v5`, behind the same key, tested
against Radarr's vendored spec (`openapi/radarr-v3.json`, `tests/api_v3.rs`).
- `system/status` is the shows' with `appName` "Radarr", Radarr's
  version at the reference commit (7.1.2.0, for clients that check it)
  and `isContainerized`.
- `movie`: list (and `tmdbId`), get, lookup (`term`, `lookup/tmdb`,
  `lookup/imdb`; a movie already in the library comes as the library has
  it, as upstream), add, edit, delete. Adding follows
  `AddMovieValidator`'s rules (path or root folder, profile, TMDB id,
  "This movie has already been added"), across both libraries' root
  folders, and writes TMDB's details at once (no separate refresh).
  New folders use Radarr's default format, `{Movie Title} ({Release
  Year})` (the movie naming settings come in 17h); without a year the
  brackets are left out. Edits change the settings and path but don't
  move the folder (`moveFiles` comes with movie files, 17h); delete
  with `deleteFiles` recycles the folder as a series' (D54);
  `addImportExclusion` waits for movie import lists (17i).
- `rootfolder`: the movie root folders (`root_folders.library`), with
  the shows' path rules; a path can be a root folder of one library
  only. Radarr's resource has no `isEmpty` or `totalSpace`.
- `tag`: the shared tags. A tag a movie uses can't be deleted in either
  API; `tag/detail` lists `movieIds` (the movie library's own delay
  profiles, lists, indexers and the rest come with their steps).
- `command`: the shared queue, with `RefreshMovie` (`movieIds`, or
  every movie). The list shows every command, the shows' too.
- `qualitydefinition`, `qualityprofile`: read only until 17d; profiles
  carry no format items yet.
- Images use TMDB's URLs until local movie covers (17c).

## D102. The Movies pages (2026-12-16)
Step 17c. Movies sits under Series in the sidebar (the owner), with Add
New; Settings gains a Movies page. Every page goes through `/api/v3` in
process (D30), as the series pages go through `/api/v5`.
- `/movies`: the index (title, year, studio, profile, status; movies
  whose minimum availability isn't reached say so), `?q=` filters.
- `/movies/{titleSlug}`: details (facts, path, profile, minimum
  availability, collection, TMDB and IMDb links) with the monitoring
  toggle, Refresh (`RefreshMovie`), Edit (monitored, minimum
  availability, profile, path) and Delete (optionally the folder).
- `/movies/add`: TMDB lookup and an add form per result (root folder,
  minimum availability, profile, starting on HD-1080p as Radarr's form
  does, monitored); a result already in the library links to it.
- `/settings/movies`: the movie root folders (added and removed through
  `/api/v3/rootfolder`) and the movie quality profiles' names. It grows
  with each movie step (naming, profiles, formats).
- Posters come from TMDB as the lookup's do; movie files, searches and
  the rest of the details page come with their steps.

## D103. Editing movie qualities and profiles (2026-12-16)
Step 17d1. `/api/v3/qualitydefinition` (`PUT /{id}`, `PUT /update`,
`GET /limits`) and `/api/v3/qualityprofile` (`POST`, `PUT`, `DELETE`,
`GET /schema`), as Radarr's controllers.
- Definitions: the title and sizes are the user's (MB per minute, 0 to
  2000, min <= preferred <= max as `QualityDefinitionResourceValidator`);
  the quality and weight stay. An empty title keeps the old one.
- Profiles are checked as Radarr's `QualityItemsValidator` and
  `ValidCutoffValidator` (every quality once, groups named with two or
  more qualities and unique ids, an allowed cutoff), in their order and
  with their messages. Until movie custom formats (17d2) a profile's
  `formatItems` must be empty, which is upstream's "all formats and no
  extra" rule with none; its minimum score rule is skipped without
  formats (upstream throws there).
- A profile a movie uses can't be deleted ("QualityProfile [n] is in
  use.", 400), by its foreign key.
- The schema is `GetDefaultProfile("")`: every quality, none allowed,
  Unknown as the cutoff.
- The settings pages are the shows' (`profile_pages.rs`) with a
  `Library` choosing the API and paths: Settings > Movies > Profiles
  (no size columns: Radarr keeps sizes on the definitions) and Quality
  Sizes (titles and sizes, saved with one `PUT /update`). The movie
  profiles page lists no delay or release profiles until 17d3.

## D104. Movie custom formats (2026-12-16)
Step 17d2. Custom formats are per library, as the profiles are (owner):
`/api/v5/customformat` keeps the shows' and `/api/v3/customformat`
serves the movies', both from the one `custom_formats` table.
- Migration 52 adds `custom_formats.library` (`series` or `movies`);
  names are unique within a library, so both may have an "x265".
  Movie profile scores live in `movie_quality_profile_format_items`,
  deleted with the profile or the format.
- The conditions are Radarr's, in its `schema` order: the shows' kinds
  less Release Type, plus Edition (a pattern on the parsed edition),
  Quality Modifier (Radarr's modifiers) and Year (min and max, ints;
  min <= max). Source and Indexer Flag take Radarr's values. A
  condition of the other library's kind is refused, as upstream refuses
  an unknown implementation. They are stored and validated now;
  matching releases against the movie-only kinds comes with the movie
  parser and search (17e, 17g).
- A movie profile's `formatItems` must hold every movie format and no
  other, as upstream; its "Minimum Custom Format Score can never be
  satisfied" rule now applies. Scores of 0 aren't stored.
- Radarr answers `DELETE /customformat/{id}` and `DELETE /bulk` with
  200 (Sonarr: 204); the v3 routes follow Radarr's spec.
- Settings > Movies > Custom Formats is the shows' page with a
  `Library` choosing the API and path. The schema marks Year's fields as
  ints (`isFloat` false, as Radarr's int properties) so the form posts
  whole numbers.

- Amended by D207: a Language condition is checked against Radarr's
  languages.

## D105. Movie delay and release profiles (2026-12-16)
Step 17d3. Radarr's `/api/v3/delayprofile` and `/api/v3/releaseprofile`
on tables of their own (migration 53), apart from the shows' (owner:
profiles per library).
- Own tables rather than a library column: each library keeps its
  default delay profile as id 1 (upstream's frontend and API treat id 1
  as the default), and a tag may pick one delay profile in each library
  (the one-profile-per-tag rule holds within a library).
- Delay profiles are the shows' code, validation and ordering
  (`renumber`, `reorder` shared); Radarr's controller differs only in
  answering `DELETE` with 200.
- Release profiles are Radarr's: name, enabled, required, ignored, one
  `indexerId` (0 for any) and tags; no air date or season pack rules and
  no excluded tags. `required` and `ignored` may come as one
  comma-separated string (upstream's `ParseArray`); any other type is a
  400 with upstream's message. The validators are Radarr's, in its order.
  The indexer check uses the one indexer list until 17f gives each
  library its view.
- Tags stay shared: their details and in-use check count the movies'
  profiles; `/api/v3/tag/detail` reports them.
- `denkeeper_profiles::Library` replaces `FormatLibrary` for the
  formats, delay and release profiles alike.
- Settings > Movies > Profiles now lists the movies' delay and release
  profiles; the forms are the shows', the release form with one indexer
  and without the shows-only fields. Matching releases against them
  comes with search (17g).

## D106. Radarr's quality parser (2026-12-16)
Step 17e1. `movie_quality_parser.rs` in denkeeper-parser ports Radarr's
`QualityParser`, `QualityFinder.FindBySourceAndResolution` and
`MediaFileExtensions` beside the shows' parser, returning a
`MovieQualityModel` (Radarr's `QualityModel`, with its modifier
detection source).
- A port of its own, not a mode of the shows' parser: Radarr's source
  pattern, remux and BR-DISK rules, version pattern, codec and
  resolution patterns and extension table all differ in places, and the
  two upstreams move separately.
- Upstream's BR-DISK pattern has `(?<!HD[._ -]|HD)`, a lookbehind of two
  lengths that `fancy-regex` refuses; it is written as two lookbehinds,
  which test the same thing.
- Upstream sets a telesync's parsed resolution on the shared TELESYNC
  quality; here the returned copy carries it, nothing shared changes.
- Radarr's fixtures are converted with the same `convert.py` into
  `corpus/radarr/` (GPLv3, Copyright Team Radarr); all 312 cases run.

## D107. Radarr's title parser (2026-12-16)
Step 17e2. `movie_title_parser.rs` in denkeeper-parser ports Radarr's
`Parser.ParseMovieTitle`, `ParseMoviePath`, `ParseEdition`,
`ParseHardcodeSubs`, `ParseImdbId`, `ParseTmdbId`, `CleanMovieTitle`,
`ToUrlSlug` and `SceneChecker`; `movie_release_group_parser.rs` its
`ReleaseGroupParser`; `parsed_movie_info.rs` its `ParsedMovieInfo`.
- Ports of their own beside the shows' (D106's reasons): Radarr's title,
  normalize, simple title, hash and release group patterns all differ
  from Sonarr's. The patterns Radarr's `ParserCommon` shares (website
  prefixes, torrent suffixes, request info, quality brackets, file
  extensions) are reused from the generated `patterns.rs`; its
  pre-substitution list is empty, so none run.
- Reversed titles (`p0801`): upstream formats the reversed `char[]`
  (`System.Char[]`) instead of the string, so it never parses one; the
  port reverses them, which is what upstream's code sets out to do.
- `RemoveAccent` (canonical decomposition, combining marks dropped) is
  kept apart from the shows' `RemoveDiacritics`, which also folds `ø`,
  `æ` and the like; `CleanMovieTitle` spells German umlauts out first.
- Where upstream's title replacement throws (a title position past the
  release title's end) and its catch-all returns null, the port returns
  `None`.
- `ParsedMovieInfo.languages` comes with Radarr's language parser
  (17e3); the seven cases checking it run then (corpus/DIFFERENCES.md).
- Stored movies' clean titles still use the approximation from D99;
  matching (17e4) switches them to `clean_movie_title`.
- Radarr's fixtures (`ParserFixture`, `EditionParserFixture`,
  `ReleaseGroupParserFixture`, `CrapParserFixture`,
  `HashedReleaseFixture`, `NormalizeTitleFixture`, `UrlFixture`,
  `SlugParserFixture`, `SceneCheckerFixture`) are converted into
  `corpus/radarr/`; all 508 cases and the hand-ported `[Test]`s run.

## D108. Sonarr's UI tools before the movie work goes on (2026-12-16)
The owner, using the live instance: the series pages lack much of
upstream's frontend (card views, filters, the mass editor, episode file
details, interactive search, calendar views). PLAN.md step 18 adds them
before 17e3, one PR per area; the plain table stays the default view.
- 18a: TMDB gives air dates without times (D13), so `airDateUtc` is
  null for every episode; the Wanted pages show `airDate` then, and ask
  for upstream's default order (`episodes.airDateUtc` descending, newest
  first).
- Release groups such as `E01-Pilot` on files imported from Sonarr come
  from the owner's Sonarr database as stored (D35 copies them); the
  parser reads none from those names.

## D109. The series index's views, filters and sorting (2026-12-16)
Step 18b1. `/series` takes `view` (`table`, the default by the owner's
choice; `posters`; `overview`), `filter` (upstream's predefined keys:
`all`, `monitored`, `unmonitored`, `continuing`, `ended`, `missing`),
`sort` (upstream's sort keys the resource has) and `dir` (`asc`,
`desc`), filtered and sorted on the server as upstream's
`clientSideFilterAndSort` does: the key, then sort title ascending;
series without a next or previous airing last either way.
- Upstream keeps these choices in the browser's local storage; here a
  request with options sets the `denkeeper-series-index` cookie (a year,
  HttpOnly, the URL base's path) and one without them uses it.
- The footer counts the series shown, as upstream's (anything not ended
  counts as continuing). Update All queues `RefreshSeries` for every
  series and RSS Sync `RssSync`, through `POST /series/command`.
- The header search filters any view as you type (`data-series-list`).

## D110. Custom filters (2026-12-16)
Step 18b2. `/api/v5/customfilter` serves upstream's `CustomFilterController`
from the `custom_filters` table (migration 54): `type`, `label` and
`filters`, the frontend's `{key, value, type}` objects kept as sent
(`jsonb`, an array by a check), so any client's filters round-trip.
- The series index applies a `series` filter on the server
  (`ui/series_custom_filter.rs`): upstream's `clientSideFilterAndSort`
  filter step with `useSeries.ts`' predicates over the series resource
  as JSON, with JavaScript's comparisons (`===`, numbers and strings).
  `filter=<id>` picks one; a deleted one falls back to all.
- One difference: upstream's date "is before" (`lessThan`) tests
  `isSame`, keeping only series on exactly that instant; here it is
  before, as its label says.
- The builder (`/series/filters`) is a server-rendered form: rows of
  field, type and value typed as text (lists comma-separated, sizes as
  upstream's `10G`, dates as `2024-05-01` or `7 days`, profiles and tags
  by name), a blank row to add one, saved through the API. It offers
  upstream's `FILTER_BUILDER` fields except `releaseTypes`,
  `episodeFileQualities` and `originalLanguage`, which the series
  resource leaves empty here.

## D111. The series table's columns (2026-12-16)
Step 18b3. The table's Options menu turns upstream's columns on and off
(`Column` in `ui/series_index_options.rs`, upstream's order); the title
and status always show. The choice rides with the other options as
`cols=` (comma-separated keys, left out when it is the default) in the
query and the `denkeeper-series-index` cookie; the menu's form posts to
`POST /series/columns`, which redirects back with it.
- The default stays the table the owner kept (network, quality profile,
  next airing, seasons, episodes, size on disk); upstream hides size.
- Columns with one of the index's sort keys sort from their header;
  the rest (type, country, season folder, latest season, genres,
  certification, release groups, tags, scene numbering, monitor new
  seasons) have plain headers. No reordering (upstream drags them).
- Upstream's `originalLanguage`, `releaseTypes` and
  `episodeFileQualities` are left out: the series resource leaves them
  empty here.

## D112. Series details: files, seasons and links (2026-12-16)
Step 18c1. The details page reads `/api/v5/episodefile?seriesId=` and
shows each episode's file as upstream's `EpisodeStatus` does: a quality
badge (amber when `qualityCutoffNotMet`), with the languages, release
group, formats and relative path in its title. A Size column shows too
(upstream hides it by default; the owner's audit asked for it).
- Seasons fold (`<details>`), open at first as upstream's
  `SeriesDetailsSeason`: a season other than specials with an episode
  airing after 30 days ago, or with no dated episode. TMDB gives dates
  only, so the air date counts where upstream reads `airDateUtc`.
  Each season shows its files' size.
- The header adds certification, TMDB's rating (when it has votes),
  tags, alternate titles (folded) and upstream's `SeriesDetailsLinks`
  for the ids the series has (TheTVDB, TV Maze, IMDb, Trakt, MDBList,
  TMDB).

## D113. Episode details and series history (2026-12-16)
Step 18c2. Upstream's modals are pages here:
- `/series/{slug}/episode/{id}` (`EpisodeDetailsModal`): the summary,
  the file (path, size, quality, languages, release group, formats with
  their score, scene name, added) and the episode's history
  (`/api/v5/history/episode`). An episode of another series is a 404.
  Delete File, behind a fold to confirm, deletes it through
  `DELETE /api/v5/episodefile/{id}`, so the API's rules hold (an empty
  root folder is refused; the recycle bin is used).
- `/series/{slug}/history` (`SeriesHistoryModal`): the series' records
  (`/api/v5/history/series`), newest first.
- Each season has Preview Rename: the Organize page with `?season=`
  (`/api/v5/rename?seasonNumber=`).
- History tables share `activity_pages::history_row` and
  `history_rows.html`.

## D114. Interactive search (2026-12-16)
Step 18c3. Upstream's `InteractiveSearch` modal is a page:
`/series/{slug}/search?episode=<id>` or `?season=<n>`, linked from each
episode row (beside the automatic search) and each season header. It
runs `GET /api/v5/release` while the page loads (no spinner: the browser
waits) and lists the results in the API's order, upstream's default
(release weight): protocol, age (upstream's `formatAge`), title (linked
to the indexer's page when it gives one), indexer, size, peers,
languages, quality, format score, and the decision with every
rejection written out. Grab posts `POST /api/v5/release` with the
search info and returns to the series with a notice; rejected releases
can be grabbed too, as upstream's. Not here: upstream's result filters
and column sorting, and grabbing with an override (series, episodes,
quality, client).

## D115. Season Pass (2026-12-16)
Step 18d1. `POST /api/v5/seasonpass` serves upstream's
`SeasonPassController.UpdateAll`: for each series the sent `monitored`
and seasons' flags (episodes untouched), then with `monitoringOptions`
upstream's `SetEpisodeMonitoredStatus` through the same rules as adding
(`plan_monitoring`, D18) over the current season flags: `none` also
unmonitors the series, `skip` changes no episode, a missing `monitor`
is `unknown` (the older rules). All series change in one transaction;
an unknown id is a 404 and changes nothing (upstream throws on it).

## D116. Series select mode (2026-12-16)
Step 18d2. `/series?select=1` adds a checkbox per series (every view;
`&all=1` checks them all) and upstream's select footer. Without
JavaScript the boxes post with the pressed button to `POST
/series/select`, which shows that action's options for the checked
series; `POST /series/select/apply` carries them out through the API:
Edit and Set Tags as `PUT /series/editor` (only fields not left at "No
Change"; tags by label, created when adding or replacing, removing
names only existing ones), Update Monitoring as `/seasonpass` (D115),
Rename Files as the `RenameSeries` command, Delete (with files, list
exclusion) as `DELETE /series/editor`. Upstream's separate Delete Files
button is Delete with files checked. Select mode is not remembered in
the index cookie; after an action the index stays in it with a notice.

## D117. Calendar views (2026-12-17)
Step 18e. `ui/calendar_page.rs` serves upstream's five views over
`GET /api/v5/calendar`: Day, Week and Month (a grid of weeks starting on
the UI settings' `firstDayOfWeek`), Forecast (seven days from
yesterday) and Agenda (yesterday to a month on, days with episodes
only), stepping as upstream's `useCalendar`. Statuses follow
`getStatusStyle` (downloaded, downloading from the queue's episode ids,
unmonitored, on air, missing, unaired); TMDB gives most episodes only a
date (D25), so a date-only episode is missing once its local day is over
and never on air. Premieres (episode 1), finales (`finaleType`) and
specials are marked, with a legend. Search for Missing pushes one
`EpisodeSearch` for the range's episodes aired without a file and not
downloading. The view and the unmonitored filter are kept in the
`denkeeper-calendar` cookie; the old `?week=` link still opens that week.
Colours: upstream's gray for unmonitored, a new `--statusDownloading`
purple for downloading.

## D118. Queue tools (2026-12-17)
Step 18f1. Activity > Queue sorts by upstream's sortable columns (the
API's `sortKey`, time left by default), shows custom formats, hides
items of no known series on request (`includeUnknownSeriesItems`,
shown by default as upstream), and has Refresh (the
`RefreshMonitoredDownloads` command) and a select mode whose footer
grabs or removes the checked items through `/api/v5/queue/grab/bulk`
and `DELETE /api/v5/queue/bulk` with the remove dialog's choices. The
options live in the query only (upstream keeps them in its options
store); forms carry them in `back`, which must be a queue list path.
Status messages and manual import of a stuck item were already there
(D64).

## D119. History and blocklist tools (2026-12-17)
Step 18f2. Activity > History gains upstream's filters (All, Grabbed,
Imported, Failed, Deleted, Renamed, Ignored as the API's `eventType`
numbers) and, on every history table (the series' and episode's too),
a details popover with upstream's `HistoryDetails` fields per event.
Grabs get Mark as Failed (`POST /api/v5/history/failed/{id}`), which
returns to the page it was pressed on: the `Referer` when it is ours
(same host, under the URL base), else the history list; the history
tables are included from several pages, so a hidden field could not
say which. The blocklist sorts by upstream's columns, shows
`BlocklistDetails` and has a select mode removing the checked items
through `DELETE /api/v5/blocklist/bulk`. The queue and blocklist share
the sortable header builder.

## D120. Wanted tools (2026-12-17)
Step 18f3. Missing and Cutoff Unmet sort by upstream's sortable columns
(series, air date, last searched, and quality on cutoff unmet, which
also shows each file's quality from one `episodefile?episodeFileIds=`
read per page). A select mode's footer has Search Selected (one
`EpisodeSearch`) and Unmonitor Selected, or Monitor Selected when
showing unmonitored episodes (`PUT /api/v5/episode/monitor`). Search All
asks first with upstream's count and warning, in a popover. Missing
links to Manual Import. Options stay in the query; forms carry them in
`back`, accepted only as a Wanted list path. Cutoff Unmet's Search All
was already there.

## D121. Settings > Tags (2026-12-18)
Step 18g1. Upstream's Tags settings: a card per tag, by label, with its
`TagInUse` counts ("2 series", "1 indexer"), and the details upstream
shows in a modal (series, delay profiles by protocol and delays,
connections, import lists, release profiles, indexers, download
clients) as a `<details>` card, each item linked to its page. Tags are
shared (D98), so the movies and the movies' delay and release profiles
count and show too; the page reads `library::tag_usage`, which has
them, where `/api/v5/tag/detail` doesn't. Delete is offered only for an
unused tag, as upstream; the API's 409 still guards it. Upstream's Auto
Tagging section on the same page is its own part (18g2): it needs its
rules, API and applying them.

## D122. Auto tagging (2026-12-18)
Step 18g2a. Upstream's auto tagging: rules (`auto_tags`, migration 55)
with tags (`auto_tag_tags`, so a rule's tag can't be deleted) and
conditions kept as jsonb in the custom formats' shape. `/api/v5/autotagging`
serves them with upstream's schema, field types and validators. The
eleven conditions and `GetTagChanges` are ported in
`auto_tagging/rules.rs`: within a kind of condition one must match and
no required one may fail; every kind must match. A matching rule adds
its tags; one that doesn't takes them off only with "remove tags
automatically". Applied where upstream applies them: after each series
refresh (failed or not), and after a series is edited alone or in
bulk, there after the edit's transaction (the rules read the stored
series). Our differences: TMDB gives alpha-2 country codes where TVDB
gave upstream alpha-3, so the stored code is mapped (the iso-codes
table) and the condition keeps upstream's 3-letter rule; an unknown tag
id is a validation failure instead of a stored dangling id. The UI
(the Tags page's section and the rule form) is 18g2b.

## D123. Auto tagging on the Tags page (2026-12-18)
Step 18g2b. The Tags page's Auto Tagging section, as upstream's: a card
per rule with its condition count, tags and condition labels (red when
negated, green when required), each opening the rule's form. The form
works as the custom formats' (conditions added and removed by
submitting it, no script). The API leaves the quality profile, root
folder and series tag inputs for the frontend to fill, as upstream's
does; the page turns them into selects of the profiles, root folders
and tags. Tags are typed as labels, new ones created, as on the other
settings forms. A tag's card counts and links the rules that give it.

## D124. The database log and System > Events (2026-12-18)
Step 18g3, D3's database log at last: upstream's `DatabaseTarget` as a
`tracing` layer. Info and above (the global filter still applies first)
go through a bounded channel to a task that writes them in batches,
pausing half a second between batches as upstream's async wrapper does,
into `logs.events` (migration 56, its own schema as D3 planned). Events
from before the database opens wait in the channel; when it is full
they are dropped, and the log files keep them. sqlx's own events are
left out, so writing never logs again. A failed write goes to stderr.
Seven days are kept (upstream's `TrimLogDatabase`), trimmed at start
and daily. The logger is the event's target without `denkeeper_`, and
its fields follow the message as `name=value`; there are no exceptions
in `tracing`, so those columns stay empty. `/api/v5/log` pages them
newest first by default, with upstream's level filter (that level and
the ones above it); `ClearLog` empties the table. System > Events shows
them 50 a page with upstream's All / Info / Warn / Error filter,
Refresh and Clear. Backups dump every schema, so a restore (D61) now
drops `logs` along with `public` before replaying the dump.

## D125. The UI settings' style in use (2026-12-19)
Step 18h. The pages now follow three of the v5 UI settings (D55), as
upstream's `ApplyTheme` does: `data-theme`, `data-header-color` and
`data-color-impaired` on `<html>`, read with the sign-in state on every
page (one small query) and on the sign-in page. This ends D86's "dark
only".
- Theme: Auto (upstream's default), Light or Dark. Each Ember token is
  `light-dark(light, dark)` and the theme sets `color-scheme`, so Auto
  follows the browser with no script and no flash (the CSP allows no
  inline script). The brand guide has only dark values; the light ones
  are Denkeeper's own in the same warm family (cream paper, the same
  orange fills, darker orange for text and the focus ring so they read
  on cream), until the guide gains a light set.
- Header colour: full colour (upstream's default) is the theme's own
  header; gradient is upstream's look, the accent fading into the bar
  from the left (at Ember's tint, so the brand text stays readable).
- Colour-impaired mode: upstream's stripes. Missing and unmonitored
  progress bars get their patterns, and the calendar's events and legend
  get straight stripes for on air, missing and unaired, diagonal ones
  for unmonitored. The patterns are defined only in that mode, so the
  rules using them fall back to no image elsewhere.

## D126. Radarr's languages and language parser (2026-12-19)
Step 17e3. `movie_language.rs` in denkeeper-parser holds Radarr's
`Language` table and ISO 639 table; `movie_language_parser.rs` ports its
`LanguageParser`. `ParsedMovieInfo.languages` is filled as Radarr's
`ParseMovieTitle` fills it: the simple release title with the release
group replaced by `RlsGrp`.
- A table of its own, as the movie qualities are (D100): Radarr's ids
  differ from Sonarr's from 26 on (Hindi is 26, not 27; Portuguese
  (Brazil) 30, not 33), it has languages Sonarr lacks (Bengali, Telugu,
  Kannada, Albanian, Afrikaans, Marathi, Tagalog, Mongolian) and lacks
  some of Sonarr's (Azerbaijani, Uzbek, Malay), and it keeps `Any` (-1).
  Its `All` order isn't its id order (Romanian before Hindi); both are
  copied, generated from upstream's source.
- Radarr's ISO table carries English names (`FindByName` reads those,
  trimmed), adds Norwegian Nynorsk, drops Flemish's duplicate `nl`
  and gives Portuguese (Brazil) no three-letter code. Its alternate codes
  (`cn`, `mo`) are checked before anything else, and its 639-2/B map
  adds `khk`, `mvf` and `mol`.
- The parser differs from the shows' in keywords, patterns and order:
  no series-title cut, English checked first by keyword, case-sensitive
  `EN` and `ES` (every match, not only the first), Telugu, Vietnamese,
  Korean and Mongolian in the pattern. Upstream also checks a `dutch`
  group its pattern lacks; that check can never succeed, so it is left
  out. The subtitle patterns are the same as the shows', so
  `language_parser`'s subtitle helpers are shared (its
  `SubtitleTitleInfo` takes the language type as a parameter, the shows'
  by default).
- A subtitle named after a language ends-with check tries upstream's
  whole list, `Any` included, as upstream does.
- Radarr's `LanguageParserFixture` (199 cases) and `IsoLanguagesFixture`
  (51) are converted into `corpus/radarr/` and all run; `ParserFixture`'s
  `should_not_parse_wrong_language_in_title` now checks its languages.

## D127. Movie translations and Radarr's clean titles (2026-12-19)
Step 17e4a, ahead of matching releases to movies (17e4b), which needs
both. Ends D99's "not kept: translations" and its clean-title
approximation.
- Clean titles of movies, their original titles, alternative titles and
  translations are Radarr's `CleanMovieTitle` (D107), not the shows'
  form. Only the program computes it, so migration 57 queues one
  `RefreshMovie` of every movie (with the flags it is registered with)
  when there are movies; the refresh stores the new forms and the
  translations. Until it has run, stored forms are the old ones.
- Translations come from TMDB (`append_to_response=translations`) into
  `movie_translations` (migration 57), replaced on each refresh as the
  TMDB alternative titles are. Radarr's metadata server gives a language
  code that its `MapTranslation` looks up in its ISO table; TMDB gives a
  language and a country, so the lookup tries `pt-br` first (Portuguese
  (Brazil), Spanish (Latino)) and then the language alone (`de-at` is
  German); a code Radarr's table lacks is stored as Unknown (0), where
  Radarr stores none. TMDB lists translations of the overview only with
  an empty title; those are left out, as they can't match a release.

## D128. Matching a release to a movie (2026-12-19)
Step 17e4b. `find_movie.rs` in denkeeper-matching ports Radarr's
`ParsingService.Map` and `GetMovie` with `MovieService.FindByTitle` and
`FindByTitleCandidates`; `movies::movie_identities` loads every movie's
identity (ids, years, clean titles, alternative and translated titles)
in one query, as the shows' matching loads series (D21).
- Upstream asks the database for title candidates; here they are picked
  from the loaded identities by the same rules, in the same order (movie
  titles, then alternative titles, then translations), so the result is
  the same without a query per release.
- Order as upstream: the indexer's IMDb id, then its TMDB id (each only
  when the release has no year, one before 1800, or the movie's year or
  secondary year), then the searched movie when there is one (its titles,
  numbers 1 to 20 also as lower-case numerals, with the year; or the
  release's ids), else the library by title, with the year when the
  release has one after 1800.
- Several movies fitting is `Ambiguous` where upstream throws
  `MultipleMoviesFoundException`.
- Upstream's numeral forms are kept as they behave: each number from 1
  to 20 is replaced in turn (`12` becomes `I2`, then `III`), and the
  "arabic" form looks for upper-case numerals in a lower-case title, so
  it is the clean title itself; a stored `Rocky 2` doesn't match a
  release named `Rocky II`, while a stored `Rocky II` matches `Rocky 2`.
- Radarr's `MapFixture`, `FindByTitleFixture` and `GetMovieFixture` mock
  the movie service; they are ported in `tests/movie_matching.rs` as the
  same situations checked by their outcome.
- Nothing calls it yet: the movie decisions, RSS sync, the queue's
  tracked downloads and Radarr's parse route come with 17g and 17i.

## D129. Indexers per library, linked (2026-12-19)
Step 17f1, the first part of D98's providers. Each indexer row has a
`library` (`series` or `movies`) and a `link_id` (migration 58); the
existing ones are the shows'. `/api/v5/indexer` lists the shows' copies,
Radarr's `/api/v3/indexer` the movies', each exactly upstream's resource
(Radarr's has no `seasonSearchMaximumSingleEpisodeAge`).
- Names are unique per library, ignoring case; one copy per library in a
  link.
- Shared, kept in step when either copy is saved (same transaction):
  name, the three enable flags, priority, and the settings that say how
  to reach the indexer and what it is (`SHARED_SETTINGS`: URL, API path
  and key, additional parameters, multi languages, fail downloads,
  minimum seeders, seed ratio and time, rejecting blocklisted hashes).
  Per copy: categories and each app's own settings (anime categories,
  season pack seeding, remove year, required flags), tags and the
  download client.
- A copy added through either API links to the other library's copy
  with the same implementation, name, URL, API path and key that has no
  copy here yet: that is how Prowlarr adds one indexer to both apps.
  Anything else starts a link of its own; a copy changed to another
  implementation leaves its link.
- Deleting through an API deletes that library's copy only; the UI (17f4)
  will delete both.
- The movies' fields, defaults (Radarr's movie categories), validator
  (categories required; Radarr's API key hosts), presets and info link
  are Radarr's. Its `SelectOption` has `dividerAfter`, written on every
  option under `/api/v3` only (`true` after Original in the language
  list).
- Radarr's provider controller differs from v5's in its options:
  `forceSave` lets warnings through (and skips the test on `PUT`),
  `forceTest` lets the settings' warnings through; `DELETE` answers 200
  with `{}`; `PUT` falls back to the body's id. `ProviderKind::API`
  picks the behaviour, so the download clients and connections reuse it.
- v5's `skipValidation=all` no longer fails on a test's failures (it
  did): upstream's `VerifyValidationResult` throws nothing then, so the
  test isn't run. With `warnings`, only the errors are returned, as
  upstream's `result.Errors`.
- Everything that searches, grabs or reports reads the shows' indexers;
  the movie release profiles' indexer check reads the movies'. The
  movies' indexer back-off and searching come with 17g.
- Until 17f2, a movie indexer's `downloadClientId` names one of the
  shows' clients, the only ones there are.
- Amended by D214: a bulk PUT saves all its edits, with their linked copies, or none.

## D130. Download clients per library, linked (2026-12-19)
Step 17f2, as D129 for the indexers: migration 59 gives each client a
`library` and a `link_id` (existing ones are the shows'), names are
unique per library, `/api/v5/downloadclient` lists the shows' copies and
Radarr's `/api/v3/downloadclient` the movies'.
- Radarr's clients are Sonarr's with `movieCategory`,
  `movieImportedCategory`, `movieDirectory`, `recentMoviePriority` and
  `olderMoviePriority` where Sonarr has `tv*`, the movie help texts
  ("aired within the last 21 days"), Radarr's default categories
  (`radarr`; SABnzbd `movies`, NZBGet `Movies`), and qBittorrent without
  `addSeriesTags` and `seedTimeType`; everything else matches at the
  reference commits. A movie copy stores Radarr's names; the clients and
  validators, written for Sonarr's, read it through `series_settings`,
  and their failures are named back (`MovieCategory`). No client code is
  duplicated.
- Per copy: those five settings (and qBittorrent's two series ones),
  remove completed and failed downloads, and tags. Everything else is
  shared and kept in step: name, enable, priority and every other
  setting (host, credentials, paths, ...).
- A copy added through either API joins the other library's unlinked
  copy with the same implementation, name, host, port, URL base and
  blackhole folders.
- An indexer's client must be its own library's: a composite foreign key
  `(download_client_id, library)` with `ON DELETE SET NULL
  (download_client_id)`. A movie indexer naming one of the shows'
  clients (possible since D129) moves to that client's movie copy, or to
  any client.
- `download_clients` takes the library; everything that polls, grabs,
  cleans up or checks health reads the shows'. `download_client(id)`
  stays library-blind, as tracked downloads name a client by id. Polling
  a client shared by both libraries once comes with the movie downloads
  (17h).

- Amended by D131: the movie clients' URL base messages give the `/radarr`
  example.
- Amended by D215: a download client's save replaces only the shared settings the saved copy has.

## D131. Connections per library, linked (2026-12-19)
Step 17f3, as D129 and D130: migration 60 gives each connection a
`library` and a `link_id` (existing ones are the shows'), names are
unique per library, `/api/v5/connection` lists the shows' copies and
Radarr's `/api/v3/notification` the movies'.
- `Event` has Radarr's hooks too (`MovieAdded`, `MovieDelete`,
  `MovieFileDelete`, `MovieFileDeleteForUpgrade`); `Event::of(library)`
  is each app's list in its resource's order (Radarr's has no
  `ImportComplete`). The events check now holds each library to its own
  list. Supported hooks per kind are Radarr's: Discord and Webhook all,
  Telegram all but Rename, Emby / Jellyfin all but Movie Added and
  Manual Interaction.
- Radarr's fields differ per kind: Discord's three field lists have
  `Tags` (new defaults; advanced, as the author), Telegram links to TMDb,
  IMDb and Trakt (upstream's labelled options) and has no link preview,
  Emby / Jellyfin maps movie paths (advanced, as the URL base) and checks
  the URL base before the mapping with Radarr's `/radarr` example. The
  same `/radarr` example now shows in the movie download clients' URL
  base messages (D130 missed it).
- Per copy: those settings (`LIBRARY_SETTINGS`), the events, health
  warnings and tags. Shared and kept in step: the name and every other
  setting. A copy added through either API joins the other library's
  unlinked copy with the same implementation, name and shared settings.
- Only the shows' copies are notified for now: the outbox queues to
  `library = 'series'`. Movie notices, and sending a health issue once to
  a linked pair, come with the movie downloads (17h).
- Sonarr's Telegram metadata-link options are plain here (no `(0)`
  hints, ordered by value) where upstream's `FieldOption` labels give
  hints and source-line order; Radarr's follow upstream. Left as it was.

## D132. One settings entry per linked provider (2026-12-19)
Step 17f4. Settings > Indexers, Download Clients and Connect list each
provider once with a Libraries column (Shows, Movies), its linked
copies read from the rows' link ids. The form edits one copy (through
`/api/v5` or Radarr's `/api/v3`, by the copy's stored library) and has a
checkbox for the other library:
- Ticked with no copy there: the UI adds one through that library's API
  from its schema entry, with this copy's name, tags, the switches both
  have, priority, and the shared settings read from the stored row (the
  API's responses mask secrets). The API links it (D129–D131). The add
  is tested as any add is; if it fails, the save stands and the form
  says what stopped the copy.
- Unticked with a copy there: that copy is removed.
- Each copy keeps its own switches and library settings; the form links
  to the other copy's form. A movie connection's triggers are Radarr's.
- Removing an entry from the list removes every copy. "for Movies" next
  to each implementation adds a movie copy first.
Import lists and metadata stay the shows' only.
- Amended by D212: unticking removes only a copy the form showed as linked.

## D133. Judging a movie release (2026-12-19)
Step 17g1: the pure half of Radarr's `DownloadDecisionMaker`, in
`movie_search/` (server) beside the shows' `search/`.
- Radarr's `UpgradableSpecification` is Sonarr's line for line, so movie
  profiles run through the shared `QualityProfile` rules:
  `movie_profiles::as_quality_profile` maps each Radarr quality to a
  `Quality` with its id and name (the nearest Sonarr source, unused by
  the rules) and puts each definition's sizes on its item, as Radarr's
  specifications read them per quality.
- Custom formats match movie releases: `FormatInput.movie` carries
  Radarr's source and modifier numbers, the edition, the year (parsed,
  else the movie's) and Radarr language ids, which its Source, Language,
  Edition, Quality Modifier and Year conditions read. A show's release
  never matches a movie-only condition.
- `movie_languages.rs` is Radarr's `AggregateLanguages` (with the
  indexer's multi languages, which the shows' port lacks), on Radarr's
  `NormalizeMovieTitle` and `HasMultipleLanguages`, added to the parser.
- `movie_specs.rs` has the specifications that need no download state,
  in the order of Radarr's files; FreeSpace (its one disk-priority
  check) runs only when nothing else rejected, minimum age and a
  blocked indexer are temporary. RawDisk tests titles only (no indexer
  here gives a container). Queue, history, blocklist, pending, delay,
  already imported and the deleted-file check come with movie downloads
  and files (17g3, 17h).
- `movie_decision.rs` decides one parsed, matched release (no decision
  for an unparsable one in RSS, as Radarr) and orders them with
  Radarr's comparer: no season or episode terms, indexer flags when
  preferred, revisions ignored when propers aren't preferred.
- Radarr's extra indexer settings (availability delay, hardcoded subs,
  preferring indexer flags) are inputs with Radarr's defaults until
  `/api/v3/config/indexer` stores them (17g2). The indexers' own
  languages reach the aggregation once movie searches read them (17g2).

- Amended by D141: the release title condition reads the simple release
  title for every movie input.

## D134. Searching for a movie (2026-12-20)
Step 17g2: Radarr's movie searches over the movie copies of the indexers.
- denkeeper-indexers reads Radarr's `movie-search` caps
  (`movie_search_parameters`, its own aggregate-id flag and text search
  engine, Radarr's defaults) and builds Radarr's requests:
  `movie_search_requests` (TMDB and IMDb ids together when the indexer
  lists its movie parameters, else TMDB first; then a tier of
  `t=search&q=title year` per scene title, the year left out with
  `removeYear`) and `movie_recent_requests` (`t=movie`, else plain search,
  for 17g4). `Indexer::new_for(Library::Movies, ..)` reads a movie copy's
  settings with the movies' defaults; the cache builds movie copies with
  it, and testing a movie copy uses it too.
- Feeds give each item's `tmdbid`, and its languages a second time as
  Radarr reads them (its ISO table and ids). Indexer flags stay in
  Sonarr's numbering on `ReleaseInfo`; `IndexerFlags::radarr_bits` gives
  Radarr's (internal 32, scene 128, the freeleech grades 256 and 512,
  nuked 2048; Sonarr's subtitles flag has no Radarr bit), which movie
  custom formats, required flags and flag ranking read. 17g1 read
  Sonarr's bits there; fixed.
- `multiLanguages` is no longer shared between linked indexer copies
  (D129): Sonarr's and Radarr's language ids differ from 26 on (26 is
  Arabic in one, Hindi in the other), so a synced list meant other
  languages in the other library. Each copy keeps its own.
- `/api/v3/config/indexer` is Radarr's resource over the same
  `indexer_config` row: the shared options (minimum age, retention,
  maximum size, RSS interval, saved for the shows too) and Radarr's own
  (availability delay, preferring indexer flags, hardcoded subtitles and
  allowed subtitle tags), migration 61 with Radarr's defaults. The
  Indexers > Options page edits it, the movies' options as their own
  group. The propers setting and the free space check read the shared
  media management settings until the movies have their own.
- `GET /api/v3/release?movieId=` is Radarr's `MovieSearch`: the movie's
  judge loaded (profile with its definitions' sizes, movie formats,
  delay and release profiles, free space at the movie's folder; no
  movie file until movie imports), its scene titles (title, original
  title, translations in the profile's wanted languages, Radarr's
  `GetAcceptableLanguages`), the movie indexers with interactive search
  and a tag in common (or none), backing-off ones left out. A release
  whose ids point to another library movie is judged as that movie (and
  rejected as the wrong one), as Radarr's `Map`; several fitting is
  Radarr's "Unexpected error processing release". Decisions are
  deduplicated by guid (fewest rejections, then indexer priority) and
  ordered by Radarr's comparer; the movie's last search time is set when
  an indexer was asked. Without `movieId` Radarr lists the RSS feeds:
  that comes with the movies' RSS sync (17g4) and is a 400 until then.
- The resource is Radarr's flat `ReleaseResource`; `history` is left out
  until movie history exists (17g3). Results stay in the release cache
  beside the shows' for 30 minutes, for grabbing in 17g3. The movie page
  has Interactive Search, the shows' page without the grab column.

## D135. Grabbing a movie (2026-12-20)
Step 17g3a, the first half of 17g3 (PLAN splits it: 17g3b is pushed and
pending releases, the delay, and the queue, history and blocklist routes
with the specifications reading them).
- Migration 62: a tracked download is a show's or a movie's
  (`tracked_downloads.movie_id`, a CHECK that not both are set, a deleted
  movie leaving it unmatched as a deleted series does); the movies'
  history and blocklist are their own tables, `movie_history` (Radarr's
  `MovieHistoryEventType` as an enum) and `movie_blocklist`, holding
  Radarr's quality ids (keyed to the movie definitions) and language ids.
  Separate tables, not a library column on the shows' ones: their rows
  are per episode, Sonarr's qualities and languages, and every shows'
  read would need a filter.
- The shows' queue and their download-id lookup read the shows' clients
  only (`download_clients.library`), so a movie client's downloads never
  show there. A movie grab goes to a movie client copy (D130), whose
  settings the client code reads under Sonarr's names.
- `search/grab.rs` is split so both libraries share it: `choose_clients`
  (Radarr's `GetDownloadClient` is Sonarr's; turns are kept per library),
  `release_source` (NZB or torrent, the first client's torrent-file
  preference) and `send_release`. Radarr checks a torrent's files
  against Fail Downloads only at import, so a movie grab doesn't.
- `movie_grab.rs`: Radarr's `IsRecentMovie` picks the recent priority
  (released physically or digitally in 21 days, in cinemas in 120), the
  movie indexer's seed ratio and time (no season packs), then the
  tracked download and a `grabbed` row with Radarr's history data in one
  transaction; a blackhole records the history row only. Radarr's
  connections aren't told of grabs until movie notifications exist
  (17i).
- `MovieDecision.match_type` carries how the movie was found (Title or
  Id), for the history's `movieMatchType`.
- `POST /api/v3/release` is Radarr's `DownloadRelease`: the cached
  release; `shouldOverride` takes the user's movie, quality and
  languages; a release of no movie needs `movieId` (else 404); a failed
  fetch is 409 "Getting release from indexer failed"; the request is
  echoed. The movie page's Interactive Search grabs through it.

## D136. Movie history and blocklist (2026-12-20)
Step 17g3b; PLAN splits 17g3 once more: 17g3c is the queue, pending
releases, the delay and push.
- Radarr's `/api/v3/history` (paged with its filters: event types by
  number, download id, movies, languages and qualities matching any;
  its sort keys, `movieMetadata.sortTitle` included), `/history/since`
  and `/history/movie` (event type by name or number), and
  `/api/v3/blocklist` (paged, by movie and protocol; per movie; delete one
  or many, 200 as Radarr, not Sonarr's 204). `POST /history/failed/{id}`
  comes with failed movie downloads (17g4).
- Each row's custom formats are Radarr's `ParseCustomFormat` for a
  recorded release: its title parsed for the group and edition, the
  recorded quality, languages, size and flags (history data's
  `indexerFlags` read back from Radarr's names), the movie's year;
  scored in the movie's profile. `qualityCutoffNotMet` is the profile's
  quality cutoff.
- The movie judge loads the movie's blocklist and history. Radarr's
  `BlocklistSpecification` and `HistorySpecification` (RSS only; a grab
  in the last 12 hours, completed download handling being always on)
  join the decisions in Radarr's order.
- A search's release resources carry `history` (Radarr's `AddHistory`:
  the movie's grab of the release by guid or info URL, else by the
  release comparer; that download's failure).
- `search/release_comparer.rs` ports upstream's `ReleaseComparer` and
  `Blocklisted` once for both libraries. Fixes the shows' check, which
  compared an NZB by title, the same indexer and the exact publish date:
  upstream takes the exact publish date from any indexer, or a repost on
  another indexer within two minutes and 2 MB.

## D137. Pending and pushed movie releases (2026-12-20)
Step 17g3c. The movie queue and its specification move to 17g4: without
polling, movie downloads would show there unchanged, so they come with
it.
- Migration 63: `movie_pending_releases`, their own table as the movies'
  history and blocklist (D135): movie, indexer (none for a pushed
  release of no known indexer), title, publish date, reason, the
  release as JSON. The stored release JSON is shared with the shows'
  and now carries `tmdbId` and `movieLanguages`.
- `movie_process.rs` is Radarr's `ProcessDecisions` and the parts of
  `PendingReleaseService` it uses: grab the approved, best first, one
  per movie; hold the delayed (`delay`, then `fallback` for a movie
  already grabbed or held in the run) and, once a protocol's client
  failed, the rest of it (`downloadClientUnavailable`); after a grab,
  the movie's held releases at its quality or lower go; after RSS sync,
  held releases now rejected go.
- The movie judge loads its delay profile, pending releases and history.
  Radarr's `DelaySpecification` (temporary; not for searches the user
  started; bypasses for a better revision of the file, the profile's best
  quality or a score above the minimum on the preferred protocol, and an
  oldest pending release that waited longer), `PendingSpecification`
  (temporary; a pushed release or an automatic search's waits while the
  movie has one pending) and `AlreadyImportedSpecification` (with a file,
  the last grab imported at another quality isn't grabbed again, by hash
  or name) join the decisions in Radarr's order.
- `decide_movie_releases` (matching and judging a list of releases) is
  shared by the interactive search, push, and RSS sync next.
- `POST /api/v3/release/push` is Radarr's `ReleasePushController`: the
  shows' validator rules (the same), Radarr's `ToModel` (indexer flags
  for torrents only; `imdbId` a number), its `ResolveIndexer` (an
  unknown id is no indexer, not a 400 as in v5) and
  `ResolveDownloadClientId`, judged as RSS (`pushed`), processed, and a
  one-item list back; an unparsed title is a 400.
- `ReleaseInfo` keeps Sonarr's flag bits; a pushed release's Radarr bits
  are mapped back (`IndexerFlags::from_radarr_bits`), and Radarr's
  tracker-only flags (PTP golden and approved, AHD internal and user
  release) are dropped. Only those trackers set them and Denkeeper reads
  Newznab and Torznab.

## D138. Tracked movie downloads and the movie queue (2026-12-20)
Step 17g4a. 17g4 is split: 17g4a polls the movie clients and serves the
queue's reads with Radarr's queue specification; 17g4b removes and grabs
from the queue and handles failed movie downloads (with
`POST /api/v3/history/failed/{id}`); 17g4c is RSS sync and the movie
search commands.
- `RefreshMonitoredDownloads` polls the movies' client copies after the
  shows' (`downloads/movie_poll.rs`), one transaction per client as
  theirs, into the same `tracked_downloads` rows with `movie_id`
  (migration 62). A movie's match is Radarr's `GetMovie` on the title,
  else the grab's movie; a grabbed download keeps its grab's movie.
- The state checks are Radarr's (`tracked_state::evaluate_movie`):
  its messages, a grab matched by id outside an interactive search
  blocked for a manual import. "Radarr" in its messages reads
  "Denkeeper", as the shows' read it for "Sonarr". Rows reaching
  `failedPending` and `importPending` wait for 17g4b and 17h.
- `/api/v3/queue`, `/queue/details` and `/queue/status` are Radarr's
  controllers over `movie_queue_downloads` and the movies' pending
  releases (the best per movie, Radarr's `GetPendingQueue`). Radarr's
  queue differs from v5's: `includeUnknownMovieItems` is off by
  default, pending releases give `ok` and `downloading` for the tracked
  status and state (its enum defaults), the `quality` sort follows its
  default profile's weights, and a page past the end falls back by
  whole-number division as Radarr's does. A download keeps its row id as
  its queue id, as the shows'; a pending release's is Radarr's hash of
  `pending-{id}-movie{movieId}`.
- The queued downloads' quality, languages (Radarr's aggregation) and
  custom formats (with the grab's indexer flags) are read from their
  titles as Radarr's `TrackDownload` reads them; the movie judge loads
  them for Radarr's `QueueSpecification` (failed-pending ones skipped).

## D139. Failed movie downloads, queue removal and MoviesSearch (2026-12-20)
Step 17g4b. `MoviesSearch` comes here, not with 17g4c, because a failed
download's redownload pushes it.
- `downloads/movie_failed.rs` is Radarr's `FailedDownloadService` with
  the `DownloadFailedEvent` handlers: in one transaction the blocklist
  row, the `downloadFailed` history row (camelCase data keys, as Radarr's
  API writes them), the tracked row `failed` and, when the download
  client settings allow (from interactive grabs too only when asked), a
  `MoviesSearch` for the movie; then the client removes the download
  when it removes failed ones. The poll fails each `failedPending`
  download with a grab, as the shows'.
- Radarr keeps tracked downloads in memory and reads a failure or an
  ignore back from its download history at the next poll; Denkeeper
  writes the row's state at once (`failed`, `ignored`), with the same
  effect on the queue.
- `POST /api/v3/history/failed/{id}` is Radarr's `MarkAsFailed(historyId)`:
  any history row, Radarr's `skipRedownload` not offered, the client
  left alone; a download of it still queued leaves the queue as failed.
  200 with `{}`.
- `DELETE /api/v3/queue/{id}` and `/bulk` take Radarr's
  `removeFromClient` (default on), `blocklist`, `skipRedownload` and
  `changeCategory`; with none of them the download is ignored (a known
  movie's only). A pending release blocklisted is "Pending release
  manually blocklisted", and the movie's held releases of the same title
  go. Bulk finds every id first: an unknown one is a 404 before anything
  is removed, as Radarr's. `POST /api/v3/queue/grab/{id}` and `/bulk`
  send held releases to a client (Radarr's `DownloadReport`), then the
  movie's held releases at that quality or lower go.
- `MoviesSearch` (Radarr's `MoviesSearchService`): the movies asked for,
  monitored and available ones unless a user started it, least recently
  searched first, each searched by its automatic indexers and processed.

## D140. RSS sync for movies and the missing movie search (2026-12-20)
Step 17g4c.
- One `RssSync` command and scheduled task serve both libraries, as a
  client of either API expects: the shows' feeds, then the movies'
  (`movie_search/movie_rss_sync.rs`, Radarr's `RssSyncService`: the
  RSS-enabled movie indexers not backing off, their recent movie
  releases and the movies' held releases, judged as RSS and processed).
  The message is upstream's, with both libraries' counts added together.
- `GET /api/v3/release` without `movieId` is Radarr's `GetRss`: the
  feeds judged as RSS, best first, kept for a grab, nothing grabbed or
  held, no history.
- `MissingMoviesSearch` (Radarr's): monitored movies of a known year
  without a file and not in the queue, searched as `MoviesSearch`
  searches. Until movie files exist (17h) every movie has none.
  `CutoffUnmetMoviesSearch` reads the files' qualities, so it comes with
  17h.
- The bulk searches load each movie's judge as they reach it, not all
  first: a large library would hold every history in memory otherwise.

## D141. Movie files and Radarr's naming (2026-12-20)
Step 17h1. PLAN splits 17h in five (files and naming; importing
downloads; rename, scan and moves; extras and metadata; manual import
and the pages).
- Radarr's naming settings are their own row (`movie_naming_config`,
  seeded with its defaults: renaming off, Smart colons), beside the
  shows'. The colon replacement keeps Radarr's numbers 0 to 4; the API
  shows its name (`smart`) and reads a name (any case) or a number.
  Radarr accepts any number there; anything outside 0 to 4, or a name it
  lacks (`custom`), is a 400 here, as the table can't hold it.
- `movie_file_name_builder.rs` ports Radarr's builder beside the shows':
  the title forms, cleaning and token table are shared; Radarr's title
  pattern (with its `{imdb-...}` and `{edition-...}` tags), its tokens
  (collection, certification, translated titles by ISO code, edition
  tags), and its rules (unknown tokens empty; original names empty
  beside other tokens) are its own. Media info isn't read (D28): those
  tokens are empty.
- The validation is Radarr's: every rule of each format runs and fails
  on its own, in its order; only once all pass is the sample name parsed
  back ("Produces invalid file names"). The examples use Radarr's sample
  movie; with renaming off its scene name is the example, as in Radarr.
- `remove_diacritics` now recomposes (NFC) after dropping the marks:
  Diacritical.Net maps letters and leaves a Hangul syllable whole, while
  the decomposition split it into jamo (`좀` became `ᄌ`). Both builders'
  `TitleFirstCharacter` read it.
- A movie has at most one file (`movie_files.movie_id` unique; Radarr's
  `Movie.MovieFileId`): storing one replaces the record of the last.
  Qualities and languages are Radarr's ids, as in the movie history.
- A file's custom formats follow Radarr's `ParseCustomFormat(MovieFile)`:
  its scene name, else its original file's name, else its own name, as
  the simple release title, its own name as the file name. Radarr's
  release title condition reads the simple release title (the movie's
  title replaced by `A Movie`) for every movie input, so `from_movie`
  now gives it that rather than the release title (D133 gave the
  latter).
- The judge reads the movie's file (quality, formats, group, date): the
  upgrade specifications now compare releases with it.
- Movie resources show the file (`hasFile`, `movieFileId`, `movieFile`,
  `sizeOnDisk`, statistics with its group).
- A movie added without a path gets its folder from the folder format
  (Radarr's `GetMovieFolder`), lookup results too; a movie without a
  year keeps the format's brackets, `Untitled ()`, as Radarr.
- Deleting a file (`/api/v3/moviefile`) is Radarr's `DeleteMovieFile`:
  the folder holding the movie's folder must exist and hold folders
  (409 otherwise, Radarr's words), the file goes to the recycle bin
  (D54), the record goes either way with a `movieFileDeleted` row
  (reason `Manual`), and empty folders go when the settings say so,
  the movie's own folder included, as Radarr's handler does. Its extras
  come with 17h4; movie connection events with 17i.
- `MissingMoviesSearch` leaves out movies with a file.
  `CutoffUnmetMoviesSearch` is Radarr's: monitored movies whose file's
  quality (revision aside) is below the profile's cutoff, the first
  allowed quality when upgrades are off (Radarr's default profiles have
  them off), not in the queue.

## D142. Importing finished movie downloads (2026-12-20)
Step 17h2. Radarr's `CompletedDownloadService.Import`,
`DownloadedMovieImportService`, `ImportDecisionMaker`, its aggregators
and specifications, `ImportApprovedMovie` and `UpgradeMediaFileService`.
- A file's quality is Radarr's `AggregateQuality` over the file's name,
  the folder's, the download's and the grabbed release's title, each part
  (source, resolution, modifier, revision) taken where it is surer.
  Media info isn't read (D28), so its augmenter is missing; so is the
  runtime check for samples: a movie file is a sample by its name, never
  `.flv`, `.strm`, `.iso`, `.img` or `.m2ts`, as Radarr.
- Languages: the movie's original language, replaced by each of the
  file's, folder's and download's readings that names one (Radarr's
  order). Release group and edition: the download's, else the folder's,
  else the file's.
- All the specifications run and each rejection is kept, as Radarr.
  As for the shows (D8), "Sample", the three "not an upgrade" reasons and
  "already imported" are skips; the rest need the user. The multi-part
  message names Denkeeper.
- The download is imported once a file of it became the movie's file
  (Radarr's `VerifyImport`), or, as the shows (D8), once nothing in it
  needs the user (a worse copy only skipped leaves the queue; Radarr
  leaves it blocked). Only the biggest approved file is imported, then
  "Movie has already been imported" for the rest, as Radarr.
- Placing: the file goes in under its temporary name (D28), then one
  transaction drops the old file's record (a `movieFileDeleted` row,
  reason `Upgrade`), adds the new one with Radarr's
  `downloadFolderImported` row and records the download's file
  (`download_files.movie_file_id`, migration 65); then the old file goes
  to the recycle bin before the new one takes its name, so a file of the
  same name is kept in the bin. The file is named by the naming settings
  (D141); renaming off keeps its name. `originalFilePath` is relative to
  the folder holding the download, as Radarr.
- Not yet: extras (17h4) for movies (the import script runs since D202), movie
  file dates (Radarr's cinema and release dates; the shows' setting reads
  air dates), the "Import path is mapped to a movie folder" check beyond
  the download's own movie, deleting the download folder afterwards
  (the shows' automatic import doesn't either; the client's removal does
  it), connection events (17i). The movie poll now also removes imported
  downloads when the client is set to (the shows' `remove_imported`).

- Amended by D202: the import script runs for movies.

## D143. Renaming movie files (2026-12-20)
Step 17h3a. Radarr's `RenameMovieFileService` and `RenameMovieController`.
- Radarr's `RenameFilesCommand` has Sonarr's name with a `movieId`
  where Sonarr has a `seriesId`: the one `RenameFiles` handler renames a
  movie's files when the body names a movie and no series.
  `RenameMovie` (`movieIds`) is Radarr's own.
- A stored file is named as at import (D142): its formats are Radarr's
  `ParseCustomFormat(MovieFile)` (D141), its quality title the
  definition's, its extension kept. Files the format can't name are
  left with a warning.
- The move is the shows' (D44): never over another file (a change of
  case only is allowed), folders made as needed, the record and its
  `movieFileRenamed` row (Radarr's data keys) in one transaction, the
  file put back when that fails, then empty subfolders of the movie's
  folder removed. Previews and renames skip movies that don't exist;
  ids are taken in ascending order.
- Not yet: the extras following the file (17h4) and the
  `MovieRenamed` connection event (17i).

## D144. The movie disk scan (2026-12-20)
Step 17h3b. Radarr's `DiskScanService.Scan` and `RescanMovieCommand`,
with `MediaFileTableCleanupService` and `RefreshMovieService.RescanMovie`.
- A movie whose folder is missing isn't scanned when the folder above it
  is missing or empty (an unmounted share), in Radarr's words; otherwise
  the folder is made when the settings say (the shows' "create empty
  folders" setting, unless empty folders are deleted; D93) and the
  file's record goes.
- A record whose file is gone goes with a `movieFileDeleted` row, reason
  `MissingFromDisk`, and the movie is unmonitored when the settings'
  "unmonitor deleted" is on (the shows' setting serves both, as Radarr's
  `AutoUnmonitorPreviouslyDownloadedMovies`). A file whose size changed
  gets its new size.
- Video files without a record are judged as the import judges files
  (D142) with nothing from a download: as files already in the movie's
  folder, the sample, free space, grab and unpacking checks don't apply;
  multi-part and the upgrade check over the movie's file do. The biggest
  approved one becomes the movie's file in place, with no history, as
  Radarr's `ImportApprovedMovie` with `newDownload` off; its original
  path is Radarr's, relative to the folder above its folder.
- `RescanMovie` takes `movieId`, or scans every movie. `RefreshMovie`
  scans each movie after refreshing it when the "rescan after refresh"
  setting allows (shared with the shows), and always for `isNewMovie`.
  Adding a movie doesn't refresh or scan it yet (17i). Extras found by
  the scan come with 17h4.

## D145. Moving movie folders (2026-12-20)
Step 17h3c. Radarr's `MoveMovieService` (`MoveMovieCommand`) and the
movie PUT's `moveFiles`.
- Radarr sets the new path at once and puts the old one back when the
  move fails (`RevertPath`). As for the shows (D49), the path changes
  only when the folder has moved: the PUT records the destination as
  `pending_path` (migration 66) and queues `MoveMovie` in the same
  transaction; a PUT changing the path while a move is pending leaves it.
  Without `moveFiles` the path changes at once, as before.
- `MoveMovie` (`movieId`, `sourcePath`, `destinationPath`) is the
  shows' move (`series_folder.rs`, shared): a missing or invalid source
  only sets the path; a failed move keeps the old one and fails the
  command with the reason.
- `BulkMoveMovie` and the movie editor's `moveFiles` come with the movie
  editor (17i).

## D146. Movie extras (2026-12-20)
Step 17h4a. Radarr's `ExtraService`, `SubtitleService`,
`OtherExtraService`, the existing subtitle and other importers, and
`ExtraFileController`.
- Their own table, `movie_extra_files` (migration 67), as the shows'
  `extra_files` (D69) with `movie_id` and `movie_file_id`; a movie
  file's extras must be the movie's (a foreign key on both), and their
  rows go with the file's row (`ON DELETE CASCADE`), so the files are
  recycled before the row goes.
- Imports, renames and deletions follow Radarr. One change: Radarr names
  every other extra `{movie file}{extension}`, so a second `.nfo` or
  `.jpg` overwrites the first; here a second one of an extension gets a
  copy number (`.1.jpg`), as the shows' others do.
- The scan's existing extras: Radarr's importers take every subtitle and
  every other file whose path parses as a movie. Here other files must
  also carry an extension the settings name, so a scan doesn't claim
  every stray file in the folder; Radarr's metadata importer comes with
  17h4b.
- `/api/v3/extrafile` lists subtitles, then metadata, then others, each
  by path; without `movieId` it lists nothing (Radarr binds 0).

## D147. Movie covers and credits (2026-12-20)
Step 17h4b1. Radarr's `MediaCoverService` for movies, `Credits` with
`CreditService.UpdateCredits` and `CreditController`, and
`MediaCoverController`; the Kodi NFO (17h4b3) needs both.
- Covers: Radarr keeps them in `MediaCover/{movieId}/`, where series'
  covers already are (D67), so movies' go in `MediaCover/Movies/{movieId}/`.
  Movie resources point at `{urlBase}/MediaCover/Movies/{id}/poster.jpg
  ?lastWrite=...`; Radarr's `/api/v3/mediacover/{movieId}/{filename}`
  serves the same files. They are fetched after each movie refresh, as
  the shows' are (same sizes, no resizing), and removed with the movie.
- Credits come from TMDB's `credits` on the details request (no extra
  call), into `movie_credits` (migration 68). Radarr's metadata server
  numbers crew; TMDB doesn't, so crew are numbered as TMDB lists them.
  Roles without a `credit_id` or a name are dropped; the first of each
  `credit_id` is kept, and a stored role keeps its id (Radarr's
  `UpdateCredits`).
- `/api/v3/credit` reads `movieMetadataId` before `movieId` (one id
  here) and lists every movie's credits without either, as Radarr. A
  headshot's `url` is TMDB's address: Radarr routes it through its cover
  proxy, which Denkeeper doesn't have.
- Tests: the v3, UI and Sonarr import suites' TMDB clients took images
  from TMDB itself; they now use the fake, as the v5 suite does.

## D148. Metadata consumers per library (2026-12-20)
Step 17h4b2. Radarr's `Extras/Metadata` consumers' settings and
`MetadataController`.
- Each consumer row has a `library` (migration 69; existing rows are
  the shows'); names are unique per library. Unlike indexers, download
  clients and connections (D129 to D131) the libraries' consumers aren't
  linked: Radarr's write other files and have other settings, so nothing
  would be shared. Radarr's four (Emby (Legacy), Kodi (XBMC) / Emby,
  Roksbox, WDTV) are seeded off with their defaults, as Radarr's
  `MetadataFactory` adds them.
- Radarr's fields carry `section` (`metadata` or `image`); Sonarr's
  don't, so it is left out there. Kodi's language select uses Radarr's
  `RealLanguageFieldConverter` (the indexers' options, now shared).
  Emby (Legacy) has Radarr's deprecation `message`.
- Radarr's schema lists consumers by implementation name, and so does
  `/api/v3/metadata/schema`. Sonarr sorts the same way, but every
  `/api/v5/.../schema` here lists templates in each kind's own order.
  Changing that touches every provider kind, so it is a separate change.
- Settings > Metadata lists both libraries' consumers and edits each on
  its own; there is still nothing to add or remove.
- Radarr's `/api/v3/config/metadata` (the certification country) comes
  with 17i. Writing the movies' files comes in 17h4b3.
- Amended by D229: Settings > Metadata lists each kind once, with a box
  per library.

## D149. Kodi's movie files (2026-12-20)
Step 17h4b3. Radarr's `MetadataService` and `XbmcMetadata` for movies.
- The movies' Kodi (XBMC) / Emby consumer writes Radarr's NFO (the
  file's name with `.nfo`, or `movie.nfo` with Use Movie NFO) and copies
  the kept covers (D147) as `poster.jpg` and `fanart.jpg`. Both are rows
  of `movie_extra_files` with `kind = 'metadata'`, consumer
  `XbmcMetadata` and type `MovieMetadata` or `MovieImage`; an NFO keeps
  its SHA-256 and isn't rewritten while it says the same.
- When, as Radarr: a scan (`RescanMovie`, and so a refresh's) writes
  the images and each file's NFO after forgetting rows whose file is
  gone; an import writes the file's NFO, and the images when it made the
  folder; a refresh that fetched covers writes missing images; a rename
  moves the NFO with its file. Images are written only when missing.
- The NFO's title and plot come from the translation in the setting's
  language (Original: the movie's own), else the movie's. `sorttitle`
  is Sonarr's `normalize_title`: Radarr's `NormalizeTitle` differs only
  by a pass removing characters the punctuation pass already removed.
  A watched mark in the existing NFO is kept.
- Radarr writes `<fileinfo>` and the actors only for a file with media
  info. Denkeeper reads no media info yet, so there is no `<fileinfo>`
  and the actors (cast with a character, with headshots) are always
  written.
- Radarr records an image it couldn't fetch too; here an image gets a
  row only once it is in the folder, so the next scan tries again.
- A release's own extra standing where a metadata file goes is moved
  aside as `…-orig`, as Radarr's `OtherExtraFileRenamer`.
- Emby (Legacy), Roksbox and WDTV, and metadata files already in a
  folder (Radarr's `ExistingMetadataImporter`), come in 17h4b4.

## D150. The other movie consumers and existing metadata (2026-12-20)
Step 17h4b4. Radarr's `MediaBrowserMetadata`, `RoksboxMetadata`,
`WdtvMetadata` and `ExistingMetadataImporter`.
- The writer (D149) now runs every enabled movie consumer: Emby
  (Legacy)'s `movie.xml` in the folder, Roksbox's `<video>` and WDTV's
  `<details>` as the file's name with `.xml`, Roksbox's `{folder}.jpg`
  and WDTV's `folder.jpg` from the poster's kept cover (else the first
  image's). They write the movie's own title and overview, not a
  translation. Roksbox and WDTV both want `<file>.xml`; with both on the
  last written holds the path, as one row per path allows.
- Renames move each consumer's metadata, enabled or not, to its name
  for the new file. Emby's `movie.xml` stays: Radarr's base
  `GetFilenameAfterMove` would rename it after the file and its next
  scan would move it back. Images are named for the folder and stay.
- A scan records consumers' files already in the folder before
  subtitles and other files, as Radarr's importer (Order 0) does, for
  every consumer whether on or not: Kodi's images by name, its `.nfo`
  holding Kodi's tags (`movie.nfo`, or a name that reads as a movie),
  Emby's `movie.xml`, WDTV's `folder.jpg` and `.metathumb`, Roksbox's
  `{folder}.jpg`. Radarr claims an `.xml` with a movie's name for both
  Roksbox and WDTV; here its root element decides (`<video>` Roksbox,
  `<details>` WDTV, else neither), as for the shows (D91). The path must
  read as a movie, as Radarr's `ParseMinimalPathMovieInfo` asks.
- A found image belongs to the movie rather than its file (Radarr gives
  it the movie's file id), like the images the writer makes, so deleting
  or replacing the file leaves it.

## D151. Manual import for movies (2026-12-20)
Step 17h5a. Radarr's `ManualImportService`, `ManualImportController` and
`DownloadedMovieCommandService`.
- `GET /api/v3/manualimport` lists a movie's folder (`movieId`: its file
  with `movieFileId` and formats, the other videos bare; 404 for an
  unknown movie), a download's output (`downloadId`) or a folder
  (`folder`). A folder's movie comes from `movieId`, its name or the
  download; without one its own videos are each matched alone (first
  folder, path, download, then the parsed title and year) and each
  subfolder in turn, Radarr's recursion walked as a work list; past 100
  videos they are listed unjudged. Every rejection is `permanent`: none
  of Radarr's import specifications is temporary.
- `POST` judges each item again for the chosen movie (404 for one that
  doesn't exist) with the user's quality, languages and group; unknown
  ones are read from the name, unknown languages falling back to the
  movie's own, as Radarr's `ReprocessItem`. A name nothing parses isn't
  rejected there: the movie was chosen. The answer is Radarr's
  reprocess resource with the movie, formats, score and rejections.
- `ManualImport` is shared: a body whose files name a `movieId` (and no
  `seriesId`) is Radarr's. Each file is imported without the
  specifications, at the user's quality (an unknown one is read from
  the name), group and valid languages. A file outside the movie folder
  is placed as a download's is (history `downloadFolderImported` without
  a download id; the original path from the folder named in the request,
  else the grandparent folder, as Radarr's `GetOriginalFilePath`); one
  already in the movie folder is recorded where it is, without history,
  as Radarr's `newDownload = false`. A movie keeps one file (D141), so
  that record replaces the movie's file row whatever its path, with
  `movieFileDeleted` (`ManualOverride`); the replaced file stays on
  disk. One file per movie per command, as `ImportApprovedMovie`.
- `auto` imports a download's file its client's way and anything else
  by moving; `copy` hardlinks when the settings say so. A download with
  a file imported is `imported`, its folder deleted once only samples
  are left when its client lets files move (D89).
- `DownloadedMoviesScan` lists the path as manual import does, imports
  the approved files biggest first, and deletes a folder imported by
  moving once only samples are left. A path that isn't there or nothing
  imported fails the command, as for the shows (D68).
- Deleting a download folder now also refuses movie folders and the
  movies' root folders.
- The pages come in 17h5b (D152).

## D152. The movie pages for files, manual import and naming (2026-12-20)
Step 17h5b. The Movies pages get what 17h1 to 17h5a built, through
Radarr's `/api/v3` in process (D30):
- A movie's details page lists its file (quality, languages, group,
  formats, size; a movie keeps one file, D141) with Delete, and its
  extras. Delete only takes a file of the movie in the URL. Beside
  Refresh: Rescan (`RescanMovie`), Search (`MoviesSearch`), Rename
  (`RenameMovie`) and Manual Import of the movie's folder.
- Movies > Manual Import (`/movies/import`) is Wanted > Manual Import's
  form for movies: a folder, a download (`downloadId`) or a movie
  (`movieId`) listed, each row's movie, quality, language and group
  editable, Recheck (`POST /api/v3/manualimport`) and Import (a
  `ManualImport` command with `movieId`s). It sits under Movies in the
  sidebar, not under Wanted: Radarr has no Wanted > Manual Import, and
  the shows' page stays the shows'. A row with a movie file already is
  shown unpicked. The languages are Radarr's, without Any; the
  qualities its definitions'.
- Settings > Movies > Naming (`/settings/movies/naming`) is Radarr's
  movie naming: Rename Movies, Replace Illegal Characters, colon
  replacement by Radarr's names (no custom one: Radarr has none) and the
  file and folder formats, each with the examples route's sample for
  what is typed. Validation messages show beside the form as for the
  shows' naming (D42).

## D153. The movie editor and searches after an add (2026-12-20)
Step 17i1. Ported from Radarr's `MovieEditorController`,
`MovieEditorValidator`, `MovieAddedHandler` and `MovieScannedHandler`,
and Sonarr's `SeriesScannedHandler`:
- `PUT /api/v3/movie/editor` checks everything first (a valid path of a
  movie root folder, the profile, the tags), then changes the movies in
  one transaction: monitored, profile, minimum availability, tags (add,
  remove, replace). A new root folder changes the path with the folder
  name kept, or with `moveFiles` queues a `MoveMovie` per movie to the
  folder the naming gives (Radarr's one `BulkMoveMovie`; D145, as the
  shows' D52); the path changes once the folder has moved. Unknown ids
  are skipped. `DELETE` deletes each as `DELETE /api/v3/movie/{id}` and
  answers `{}`; `addImportExclusion` waits for movie import lists.
- Adding a movie queues `RefreshMovie` with `isNewMovie` in the add's
  transaction, as Radarr's `MovieAddedHandler`: covers, the scan
  (always for a new movie, D144) and then the add options. With
  `searchForMovie`, `MoviesSearch` for the movie is queued in the
  transaction that clears the options, so it happens once. A scan that
  fails leaves the options for the next refresh. `movieAndCollection`
  monitoring waits for collections.
- The shows' searches after an add never ran: the refresh logged that
  they waited for the search step, long after D10. Now, after the new
  series' refresh and scan, `searchForMissingEpisodes` and
  `searchForCutoffUnmetEpisodes` queue upstream's commands (both: one
  `SeriesSearch`). They are pushed after the refresh's transaction, as
  the add notice is: a crash between the two loses them.
- Commands queued this way have the unspecified trigger, as upstream's
  event handlers push them: a search after an add isn't user-invoked.
- The Add Movie page gets "Start search for missing movie".
- Amended by D213: the shows' searches and add notice are written with the add choices in one transaction, after the scan.

## D154. The movie calendar, its feed and Wanted (2026-12-20)
Step 17i2. Ported from Radarr's `CalendarController`,
`CalendarFeedController`, `MissingController`, `CutoffController`,
`MovieRepository.MoviesBetweenDates` and `MovieCutoffService`:
- `GET /api/v3/calendar` lists the movies with a cinema, digital or
  physical release from `start` to `end` (both included; today to two
  days on by default), monitored ones unless `unmonitored`, with any of
  `tags` (by id or label, as the shows' feed reads them). Ordered by
  the three dates, no date first as .NET orders nullable dates.
- `/feed/v3/calendar/radarr.ics` (and `Radarr.ics`) is the iCalendar:
  a week back and four weeks on, Radarr's product id and name, the
  movies in the order they were added, an all-day event per release
  date of the `releaseTypes` asked for (by name or number; all when
  none), its end the same day, `TENTATIVE` while announced. Radarr's
  UID names the movie's metadata id; here a movie has one metadata, so
  its id. Behind the API key as the shows' feed (D75).
- `/api/v3/wanted/missing` and `/api/v3/wanted/cutoff` share the movie
  searches' selections (D140, D141): no file and a known year; a file
  below the profile's cutoff. Monitored ones unless `monitored=false`,
  Radarr's six sort keys (case ignored; anything else the sort title),
  ascending unless asked, paged. Filtered and sorted in memory as the
  searches are: movie libraries are thousands of rows, not the shows'
  hundreds of thousands of episodes.

## D155. Alternative titles and the certification country (2026-12-20)
Step 17i3. Ported from Radarr's `AlternativeTitleController`,
`MetadataConfigController` and `ConfigService.CertificationCountry`:
- `GET /api/v3/alttitle` lists a movie's alternative titles by
  `movieMetadataId` or `movieId` (404 for a movie that doesn't exist,
  as Radarr's `GetMovie`), or every one; `/api/v3/alttitle/{id}` one.
  A movie here has one metadata, so its id is the metadata id (as the
  movie resource's titles already say).
- `/api/v3/config/metadata` keeps Radarr's certification country in a
  one-row table (migration 70), `us` by default: one of Radarr's
  thirteen `TMDbCountryCode` names, written lower case, read by name in
  any case or by number; anything else is a 400. `PUT` answers 202, as
  Radarr's config controllers. Movie refreshes, adds and lookups read
  it in place of the fixed US; a movie shows the new country's
  certification and release dates after its next refresh, as in Radarr.
- Settings > Movies gets a Movie Metadata section with the country.

## D156. Scheduled library refreshes (2026-12-20)
Found while reading Radarr's task list for 17i4: neither `RefreshSeries`
nor `RefreshMovie` was a scheduled task, so a library was only fetched
again when someone asked, and new episodes never showed up on their own.
Ported from Sonarr's `TaskManager`, `RefreshSeriesService` and
`ShouldRefreshSeries`, and Radarr's `TaskManager`,
`RefreshMovieService` and `ShouldRefreshMovie`:
- `RefreshSeries` runs every 12 hours and `RefreshMovie` daily, as
  upstream. Like every new task, each is due on the first tick after
  the upgrade.
- A refresh of everything started by a user fetches every series or
  movie, as upstream. A scheduled one fetches those the rules pick and
  only tags and scans the rest (by "Rescan Series Folder after
  Refresh", D93):
  - a series: fetched over 30 days ago, or an aired regular episode
    still without a title (Sonarr's `TBA`; TMDB leaves it empty);
    else not within 6 hours of its last fetch; else anything not
    ended, or ended with an episode aired in the last 30 days;
  - a movie: fetched over 180 days ago; else not within 12 hours;
    else announced or in cinemas, or released with its physical
    release (in cinemas plus 90 days without one) in the last 30 days
    or still to come.
  Never fetched counts as long ago.
- Radarr also asks its metadata server which movies changed since the
  last run; TMDB's changes list is not used here, so the rules alone
  decide.

## D157. Movie collections (2026-12-20)
17i4a, ported from Radarr's `MovieCollection`, `AddMovieCollectionService`,
`MovieCollectionService`, `RefreshCollectionService` and
`CollectionController`:
- Kept in `movie_collections` with tags (`movie_collection_tags`) and
  TMDB's movies (`movie_collection_parts`). Radarr keeps the movies as
  metadata rows shared with the library; here a collection keeps its own
  part rows, and the API fills a library movie's IMDb id, runtime,
  genres and status from the library (TMDB's collection list carries
  none of them).
- A movie refresh keeps the collection the movie belongs to, unless kept
  already, as Radarr's `RefreshMovieInfo`: the movie's profile, minimum
  availability, best root folder and tags; monitored when added with
  `movieAndCollection`, searching on add with `searchForMovie`. Existing
  libraries get theirs on the next refresh. Radarr stores the collection
  and then queues `RefreshCollections` to fetch its movies; here one
  fetch of TMDB's `/collection/{id}` stores both.
- `RefreshCollections` (daily, as Radarr): the ids given, or each
  collection a user asks for or last fetched over 15 days ago. One TMDB
  no longer has is removed. A collection goes, by trigger, when the last
  library movie in it is deleted (Radarr's `MoviesDeletedEvent`
  handler).
- `/api/v3/collection`: the list (`tmdbId` for one), one by id, an edit
  (202) and the bulk edit (`monitorMovies` sets the library movies'
  monitoring; `RefreshCollections` queued; the collections come back
  without their movies, as Radarr's). An edit leaves out fields it
  doesn't give instead of resetting them, and the profile, tags and
  minimum availability are checked first, since the schema refers to the
  profile and tags (Radarr has no validator here).
- Translations aren't applied to collection movies (Radarr's movie info
  language isn't kept yet), and nothing is excluded until movie import
  list exclusions exist (17i5).
- Monitored collections adding their missing movies is 17i4b.

## D158. Monitored collections add their movies (2026-12-21)
17i4b, ported from Radarr's `RefreshCollectionService.SyncCollectionMovies`,
`MovieCollectionAddedHandler` and `AddMovieService`, and the frontend's
Collections page:
- `RefreshCollections` syncs every collection it looks at, fetched again
  or not, as Radarr: a monitored one adds its movies in cinemas or
  released that the library lacks, with its profile, root folder,
  minimum availability and tags, monitored, `addMethod: collection`
  and `searchForMovie` from its search on add. A movie that can't be
  added (unknown to TMDB, a path taken) is logged and skipped, as
  Radarr's `AddMovies` with `ignoreErrors`. Nothing is excluded until
  movie import list exclusions exist (17i5).
- A collection kept monitored queues `RefreshCollections` for itself,
  as Radarr's added handler; an unmonitored one doesn't, its movies
  being stored already (D157).
- `movie_adding.rs` holds what `POST /api/v3/movie` did after its
  checks (TMDB's details, the folder under the root, the path rules,
  the insert, the new movie's `RefreshMovie`), so both paths add a
  movie the same way. The tag check now comes before the TMDB fetch.
- Movies > Collections lists each collection with its settings and
  movies (linked when in the library), edits one's settings (monitored,
  search on add, profile, minimum availability, root folder) through
  `PUT /api/v3/collection/{id}`, and queues `RefreshCollections`. A
  collection monitored there adds its movies at the next refresh (daily,
  or by the button). Radarr's poster grid, filters and bulk editor are
  left out.

## D159. Movie import list exclusions (2026-12-21)
17i5a, ported from Radarr's `ImportListExclusion`,
`ImportListExclusionService`, `ImportListExclusionController` and
`ImportListExclusionExistsValidator`:
- Their own table, `movie_import_list_exclusions` (TMDB id, title,
  year): TMDB's movie ids are a different number space from its TV ids,
  so the shows' table (D46) can't hold them.
- `/api/v3/exclusions`: the full list, the paged one (Radarr's sort
  keys, newest first by default), one by id, add (201; a TMDB id, a
  title, a year not below 0, not excluded yet), edit (202), delete
  (200, unknown ids too), and bulk add and delete. A bulk add stores the
  TMDB ids not excluded yet and returns the stored exclusion of every
  id given; Radarr returns its input as it was, new ids unset. Entries
  without a TMDB id or title are skipped there rather than failing the
  call.
- Deleting a movie with `addImportExclusion` (`DELETE
  /api/v3/movie/{id}`, the movie editor's delete, and the delete page's
  new "Add List Exclusion") excludes it in the delete's transaction, as
  Radarr's `MoviesDeletedEvent` handler.
- Collections mark excluded movies (`isExcluded`), leave them out of
  `missingMovies`, and the sync skips them.
- A page listing and removing movie exclusions comes with the movie
  import lists (17i5b).

## D160. Movie import lists (2026-12-21)
17i5b1, ported from Radarr's `ImportListDefinition`,
`ImportListResource`, `ImportListBulkResource`, `ImportListController`,
`ImportListConfigController`, and its `Radarr`, `RadarrList`,
`StevenLu`, `RSSImport` and `Rss/Plex` lists:
- Their own tables (`movie_import_lists` with tags, and
  `movie_import_list_config` for `listSyncLevel`), as the movies'
  connections and metadata consumers have: Radarr's definition shares
  no option with Sonarr's but the name and settings.
- `/api/v3/importlist` is a provider kind on the generic routes
  (schema sorted by name as Radarr's, CRUD, test, test all, actions,
  bulk). Templates are enabled when their default settings are valid,
  with automatic add on, as Radarr's `DefaultDefinitions`; RSS List has
  its two IMDb presets, with the template's options (Radarr gives them
  quality profile 1). `listOrder` is Radarr's `ImportListType` number,
  which orders the types differently from Sonarr's.
- The lists here need neither OAuth nor Radarr's metadata server:
  another Radarr (`/api/v3/movie`, filtered by profile, tag and root
  folder), Custom Lists (a JSON array of TMDB ids), StevenLu Custom,
  RSS List (titles read by Radarr's title parser, else the IMDb id in
  the link) and Plex Watchlist RSS. Left out: TMDb's six lists (they
  go through Radarr's metadata server or need a TMDb session), IMDb
  Lists and StevenLu List (Radarr's metadata server), Trakt, Simkl and
  Plex Watchlist (OAuth), and CouchPotato.
- `PUT /api/v3/config/importlist/{id}` stores one of the five levels
  Radarr's UI offers; Radarr stores any text, and another is a 400 here.
- Saving a list doesn't queue a sync yet: the movie list sync comes in
  17i5b2, which decides how Radarr's `ImportListSync` command shares its
  name with Sonarr's.

## D161. The movie list sync (2026-12-21)
17i5b2, ported from Radarr's `ImportListSyncService`,
`FetchAndParseImportListService`, `ImportListMovieService`,
`ImportListUpdatedHandler` and SkyHook's `MapMovieToTmdbMovie`:
- One `ImportListSync` command and scheduled task (every 5 minutes, as
  D47) serve both libraries, as `RssSync` (D140): Sonarr and Radarr give
  the command the same name. With no list named it syncs the shows'
  lists, then the movies'. A body's `definitionId` names a show list,
  `movieDefinitionId` a movie list: Radarr's UI never names a list, and
  a saved movie list queues its sync with `movieDefinitionId`. The
  message adds `Movies added` when movie lists synced.
- Radarr's `SyncAll`: enabled lists whose minimum refresh interval has
  passed and that aren't backing off (a list failing backs off as the
  shows' lists, D47); the library is cleaned only when a list synced and
  none failed or was backing off. `SyncList` (a list named): now, if it
  is enabled with valid settings, never cleaning.
- Matching: a list's TMDB id; else its IMDb id through TMDB's find; else
  its title and year through TMDB's search, first result. Matches and
  misses are stored with the list's movies (`movie_import_list_items`)
  and reused, a miss for a day, as the shows' lists do; Radarr asks
  again each sync, from its own metadata table.
- A movie on several lists takes the first list's options. Lists with
  automatic add add the movies not in the library and not excluded:
  the list's root folder, profile, minimum availability and tags,
  monitored unless `none`, searched when `searchOnAdd` and monitored,
  `addMethod: list`.
- Clean library by `listSyncLevel`, a library movie on no stored list
  (TMDB or IMDb id): `logOnly` logs, `keepAndUnmonitor` unmonitors,
  `removeAndKeep` removes it, `removeAndDelete` removes it with its
  folder, as Radarr does (an empty list removes every movie; that is the
  level's meaning).
- Amended by D214: a failed TMDB lookup on a list's item fails that list's sync, so nothing is cleaned.

## D162. Discover (2026-12-21)
17i5b3a, ported from Radarr's `ImportListMoviesController` and
`ImportListMoviesResource`:
- The sync keeps TMDB's details for each listed movie
  (`movie_list_metadata`), as Radarr's `MapMovieReports` keeps
  `MovieMetadata` rows: fetched when missing or 30 days old, dropped when
  no list names the movie. A TMDB failure leaves the movie out of
  discover until a later sync fetches it.
- `GET /api/v3/importlist/movie`: TMDB's trending (`includeTrending`)
  and popular (`includePopular`) movies, straight from TMDB's
  `/trending/movie/week` and `/movie/popular` (Radarr asks its own
  metadata server, which mirrors them), then the enabled lists' movies;
  grouped by TMDB id as Radarr's, with every list naming the movie and
  `isExisting` and `isExcluded`. `includeRecommendations` adds nothing:
  Radarr's recommendations come from its metadata server. Titles and
  overviews are TMDB's English ones: Denkeeper has no movie info
  language setting.
- `POST /api/v3/importlist/movie`: Radarr's `AddMovies` ignoring errors:
  each movie added as `POST /api/v3/movie` adds it, one that can't be
  skipped and logged; 200 with the movies added.

## D163. The movie list pages (2026-12-21)
17i5b3b, after Radarr's `frontend/src/Settings/ImportLists`:
- Settings > Movies > Import Lists is its own page, not a second
  library on Settings > Import Lists: the movie lists are not linked
  copies of the shows' (D160), and their options differ. It reuses the
  provider pages as `ProviderKind::MovieImportLists`, with Radarr's add
  form's switches (Enable, Enable Automatic Add, Search on Add), selects
  (Monitor, Minimum Availability, Quality Profile, Root Folder) and
  starting values (enabled, automatic add, Movie Only, Released).
- Its Options: Radarr's five clean library levels and Sync Lists, which
  queues the shared `ImportListSync` (both libraries' lists, D161).
- The movie exclusions are listed there with a small add form (TMDB id,
  title, year); an exclusion that exists already is refused with a
  notice, as the API refuses it (D159).

## D164. Movies > Discover (2026-12-21)
17i5b4, after Radarr's `frontend/src/DiscoverMovie`:
- A table, not Radarr's posters or overviews: the movie, year, status,
  studio, genres, TMDb rating and the lists naming it, with Trending,
  Popular, Excluded and In library badges. Filters are Radarr's four
  (All, Popular, Trending, New Non-Excluded, the default); sorting is by
  popularity (Radarr's default, descending), title, year or TMDb rating.
  Trending and popular are on unless the options form turns them off.
- If TMDB can't be read, the page shows the lists' movies and says so.
- The footer is Radarr's: Monitor, Quality Profile, Minimum
  Availability, Root Folder, Search on Add, Add Movies
  (`POST /api/v3/importlist/movie`) and Add Exclusion
  (`POST /api/v3/exclusions/bulk`, titles and years from discover).
  Movies already in the library have no checkbox.

## D165. The TMDb lists (2026-12-21)
17i5b5, ported from Radarr's `ImportLists/TMDb`:
- TMDb Popular, TMDb List, TMDb Company, TMDb Keyword and TMDb Person,
  with Radarr's fields (names as its schema builds them:
  `tMDbListType`, `filterCriteria.*`), validators, minimum refresh
  interval (12 hours) and parsing. TMDb User stays out: it needs
  TMDB's OAuth.
- Radarr sends these to TMDB with its own key; Denkeeper sends them
  through its TMDB client with the owner's key (`[metadata]
  tmdb_api_key`), so they share its pacing and retries. Without a key
  the test says so and the sync doesn't run (it needs TMDB anyway).
- denkeeper-importlists stays free of TMDB: a list describes its
  requests (`TmdbPlan`: path, query, paging) and reads the answers;
  the server fetches the pages.
- TMDb List asks TMDB's `/3/list/{id}` (its `items`), not Radarr's
  `/4/list/{id}`: v4 takes only a read access token, and the owner
  may have set a v3 key. Both answers are read.
- Paging: Popular reads three pages; List, Company and Keyword read
  every page the first answer names (Radarr asks once without `page`
  first; page 1 is the same answer), up to TMDB's 500; Person is one
  request. A failing page fails the fetch, as Radarr's.
- A TMDb list's test reads its first page, with Radarr's
  `TestConnection` messages. `ProviderKind::test` now gets the
  `ApiState` for this; the other kinds ignore it.

## D166. Radarr's notification messages (2026-12-21)
17i5b6a, ported from Radarr's `Notifications` (Webhook, Discord,
Telegram, MediaBrowser, `NotificationService.GetMessage`,
`NotificationBase` titles):
- A notice has a series or a movie (`NoticeMovie`), never both. Each
  connection kind renders a notice with a movie as Radarr does, whatever
  library the connection belongs to; health and update notices, which
  have neither, render as before (Sonarr's Discord icon included).
- Webhook: Radarr's payloads (`movie`, `remoteMovie`, `movieFile`,
  `renamedMovieFiles`, `deletedFiles`, `movieFolderSize`, `addMethod`).
  Images carry TMDB's URL only, as the shows' do. A movie file's
  `indexerFlags` print as Radarr's `[Flags]` enum (`0` for none); a
  release's are names. Media info is left out: Denkeeper doesn't read it.
- Discord: Radarr's embeds and field numbers (grab, import and manual
  interaction lists), Radarr's icon, `GetTitle` and `GetLinksString`
  (TMDb, Trakt, IMDb, YouTube, website). Codecs, languages and
  subtitles stay empty without media info.
- Telegram: Radarr's titles and `GetMessage` lines, the TMDb, IMDb and
  Trakt links, no link preview options (Radarr's proxy sends none), and
  no rename message.
- Emby / Jellyfin: Radarr's events (notifications on grab, download,
  movie delete with files, movie file delete; library updates on
  download, rename and those deletes), the server's movies matched by
  TMDb or IMDb id, else title.
- A movie copy's Test: the Webhook posts Radarr's test payload; the
  other kinds' tests are the same for both libraries.

## D167. Movie notices queued (2026-12-21)
17i5b6b, after Radarr's `NotificationService` (its handlers,
`ShouldHandleMovie`):
- `enqueue_notification` takes the library whose connections hear it
  and a movie id. A movie's notice goes to the movies' copies, tags
  matched against the movie's; the shows' notices to the shows'
  copies, as before.
- Health notices go to both libraries' connections, once per linked
  pair (`DISTINCT ON (link_id)`, the shows' copy first when both want
  it): one Denkeeper, one message, as upstream sends one per instance.
- Notices are queued in the transaction that records the event, as the
  shows' (D37): grab, import (an upgrade needs Download and Upgrade),
  each file delete through `deleted_history` with Radarr's reason
  (`Upgrade` → MovieFileDeleteForUpgrade, which needs both delete
  events), rename (one notice per movie, its renamed files), movie
  added (`addMethod` from the add options, `manual` by default) and
  movie deleted (queued before the row goes, so its tags still match;
  `movieFolderSize` is the movie file's size, as Radarr's).
- A movie client's blocked download is announced once as the shows'
  are, to the movies' connections even when its movie is unknown
  (`queue_for_movies`); the release comes from the grab's history,
  else from the title.
- Radarr's `MovieFileImportedEvent` only fires for a new download: a
  manual import of a file already in the movie folder records it in
  place without a notice.

## D168. Health for movies (2026-12-21)
17i5b7, after Radarr's `HealthCheck/Checks` at the reference commit:
- One set of checks, run per library. The movies' report reads the
  movies' root folders (each movie's best root, as `GetBestRootFolderPath`),
  the movies' clients and indexers; the system checks (API key, backups)
  are in both. Radarr's `RootFolderCheck` has no empty folder warning,
  so the movies' report leaves it out. Its texts are Sonarr's.
- Radarr's own checks with stored data: `RemovedMovieCheck` (movies
  whose status is `deleted`) and `MovieCollectionRootFolderCheck` (a
  collection's root folder empty, invalid, not a movies' root folder or
  not on disk). The others (mounts, proxies, updates, list and
  notification status, remote path mappings, ...) wait as Sonarr's do.
- `GET /api/v3/health`: Radarr's `HealthResource` (`id`, `source`,
  `type`, `message`, `wikiUrl`), wiki links to Radarr's pages.
- Announcements (D37) are kept per source, one Denkeeper: `CheckHealth`
  merges both reports by source, a source failing in both being one
  issue with its messages joined by ` | ` when they differ, an error if
  either is. Health notices go once per linked pair (D167).

## D169. Radarr's system routes (2026-12-21)
17i5b8a. One Denkeeper has one database log, one set of log files, one
backup folder, one scheduler and one process, so Radarr's system routes
serve the same state as Sonarr's, through the same handlers:
- `/api/v3/log` and the log files as v5 (Radarr's `LogResource` adds a
  `method` Denkeeper doesn't record; left out, as Radarr leaves out
  nulls). The file list's `contentsUrl` points at `/api/v3/log/file`.
- Backups, their delete and restore (D60, D61), restart and shutdown
  (D59): the same as v5's.
- Tasks: the one scheduler's list, RefreshSeries included. Radarr's
  `TaskResource` times aren't nullable: a task that hasn't run shows
  `0001-01-01T00:00:00Z` (`DateTime.MinValue`, Radarr's own value for
  a task's start time before it runs).
- `/api/v3/update` and `/api/v3/system/routes` wait, as v5's do (no
  updater, no route listing).

- Amended by D170: Radarr's backup delete answers 200, not v5's 204.

## D170. Radarr's shared settings routes (2026-12-21)
17i5b8b1, after Radarr's `Radarr.Api.V3` controllers and contract:
- Languages are Radarr's own (`MovieLanguage`), ordered as v5's;
  `/api/v3/indexerflag` lists Radarr's `IndexerFlags` but the two
  marked obsolete.
- Filesystem and disk space: v5's handlers.
- Download client settings are shared with the shows. Radarr's
  `checkForFinishedDownloadInterval` is the one download poll's
  interval (`RefreshMonitoredDownloads`, both libraries'): saving it
  changes the scheduled task, at least a minute (Radarr clamps when
  scheduling; this stores the clamped value), and a set interval
  survives restarts (`register_scheduled_task` doesn't overwrite it).
  Sonarr's v5 doesn't have the setting, so its route leaves it alone.
- Remote path mappings are both libraries' (the clients of either use
  them, D41); created ones are located under v3.
- Radarr's deletes answer 200 where Sonarr's v5 answers 204: the
  mappings' and, correcting D169, the backups'.

## D171. Radarr's host, UI and media management settings (2026-12-21)
17i5b8b2, after Radarr's `Radarr.Api.V3/Config` resources and
`ConfigService`:
- One set of settings for both libraries, as v5 shows it; Radarr's
  resources leave out Sonarr's own fields (episode titles, season
  packs, header colour, time zone, ...) and add Radarr's, stored as
  extra keys of the same JSON rows. The saves merge (`settings || $1`)
  so neither API's save drops the other's keys.
- A v3 save lays the shared fields sent over the current ones and goes
  through the v5 route (its rules and side effects), then stores
  Radarr's own fields, checked by type and name.
- `fileDate` is Radarr's own (`none`, `cinemas`, `release`, stored as
  `movieFileDate`); the shows' `fileDate` keeps Sonarr's values. Movie
  file dates aren't set yet (D142), so it's stored only.
- In use: `autoUnmonitorPreviouslyDownloadedMovies` (Radarr's
  `MovieService` on `MovieFileDeletedEvent`: any delete but an upgrade
  unmonitors the movie; the movies no longer read the shows' option),
  `createEmptyMovieFolders` (the movie disk scan; was the shows'
  option), `trustCgnatIpAddresses` (100.64.0.0/10 counts as local for
  "disabled for local addresses"). Stored only: `autoRenameFolders`,
  `pathsDefaultStatic`, `movieInfoLanguage`, `movieRuntimeFormat`
  (Radarr's UI reads them). Radarr's RSS `DeletedMovieFileSpecification`
  waits.

## D172. Radarr's parse, movie import, folder and custom filters (2026-12-21)
17i5b8c, after Radarr's `ParseController`, `MovieImportController`,
`MovieFolderController` and `CustomFilterController`:
- Parse maps the title as Radarr's `Map(info, "", 0)`: no ids, no
  search criteria, the movie by title alone; an ambiguous title has no
  movie. Formats are scored at size 0; without a movie they're matched
  against all movie formats and score 0. A blank or unparsable title
  answers `{id: 0, title}`, as the v5 route does (Radarr returns null).
- Movie import validates the whole list first (Radarr validates, then
  inserts), so a bad entry adds nothing; the same TMDB id or path twice
  in one list is refused. Each movie is then added and refreshed as a
  single add; a TMDB failure midway leaves the earlier ones added.
- Custom filters are one table for both libraries: Radarr's pages use
  their own `type` values (`movieIndex`, ...), so the lists don't mix in
  practice. v3 creates answer with a v3 Location, deletes with 200.
- Auto tagging for movies (Radarr's own conditions) moves to 17i5b8d.

## D173. Auto tagging for movies (2026-12-21)
17i5b8d, after Radarr's `AutoTagging` (service, specifications,
`AutoTaggingController`) and `MovieService.UpdateTags`:
- Rules belong to one library (`auto_tags.library`, as custom formats,
  D104): a Radarr rule tests movies with Radarr's conditions, a Sonarr
  rule series with Sonarr's. Names are unique per library. Each API
  sees only its library's rules; reading, editing or deleting the other
  library's id is a 404 (a delete is quietly nothing, as for an unknown
  id).
- Radarr's conditions: Genre, Keyword, Monitored, Original Language
  (Radarr's languages), Quality Profile, Root Folder, Runtime (minutes),
  Status (`MovieStatusType`, checked), Studio, Tag (`movieTag`), Year;
  schema in Radarr's order (`Order` 1, then Genre and Keyword).
  Sonarr's own (Network, Original Country, Series Type) are refused for
  movies and Radarr's own for series.
- Applied when Radarr does: after an add (any add: API, import list,
  collection; a failure there is logged, the movie stays added), after
  an edit (alone or in bulk), and after a refresh, failed or not,
  except a new movie's first (its add did), plus the movies a
  scheduled refresh skips.
- Settings > Tags shows the shows' rules only until 17i5b8e.

## D174. The movies' auto tagging rules on Settings > Tags (2026-12-21)
17i5b8e. One Tags page for both libraries, as the tags are shared: the
shows' rules in Auto Tagging, the movies' in Movie Auto Tagging below,
each with its own forms (`/settings/tags/autotagging`,
`/settings/tags/movieautotagging`) over its API, so each form offers
only its library's conditions, quality profiles and root folders. A
tag's card lists the rules of both libraries using it, each linked to
its own form.

## D175. Movies on the Calendar and Wanted pages (2026-12-21)
17i5b9, after Radarr's `frontend/src/Calendar` and `frontend/src/Wanted`:
- One calendar for both libraries: a movie shows on each day one of
  its releases falls (in cinemas, digital, physical; Radarr shows all
  three by default), once a day with the releases of that day. The day
  is the release's date as TMDB gives it, not shifted to local time:
  the dates are days, stored at midnight UTC.
- Radarr's `getStatusStyle` in the calendar's classes and legend:
  queued is downloading, a monitored movie with a file downloaded, an
  unmonitored one unmonitored, a monitored available one missing, the
  rest unaired.
- Search for Missing counts and searches both: an `EpisodeSearch` for
  the episodes, a `MoviesSearch` for monitored, available movies
  without a file that aren't downloading.
- Wanted keeps the episodes' lists where they were; the movies' are
  their own pages (`/wanted/movies/...`) with Radarr's columns and
  searches, reached from Episodes / Movies buttons on each list. The
  sidebar is unchanged.

## D176. Importing a Radarr database (2026-12-21)
17j, the owner's item: Radarr's library into the movies', as the Sonarr
import (D35) brings Sonarr's. The owner's database (Radarr migration
236) is the model; the reference Radarr is at 243, so columns are read
by name and missing ones take Radarr's defaults.
- **Same reader, same shape:** `sqlite3 -readonly -json`, named
  columns, a plan (dry run) before anything is written, one item at a
  time with failures reported, a re-run picking up where one stopped.
  The Sonarr import's reader, plan items and log are shared; Radarr's
  model, plan and apply are their own (`src/radarr_import/`). Two ways
  in, as Sonarr's: `--import-radarr <radarr.db> [--dry-run]` and the
  `ImportRadarr` command (`path`, `dryRun`), which a page will queue
  (17j4).
- **Into the movies' library:** root folders, quality definitions,
  custom formats, quality profiles, delay and release profiles and
  naming are the movies' own (D100, D104, D105, D141). Tags are shared
  by both libraries and reused by label. A Radarr root folder that is a
  shows' root folder here is skipped (a folder holds one library).
- **Radarr's values win:** definitions take Radarr's titles and sizes
  (Radarr keeps sizes on the definitions); formats and profiles of the
  same name (Denkeeper's defaults are Radarr's names) are replaced;
  Radarr's default delay profile updates the movies' default. A
  profile listing fewer qualities than Radarr has now gets the others,
  not allowed (as Sonarr's).
- **Naming as Radarr stored it:** Radarr's rules for the movie format
  apply only when its settings are saved, so a library can run with a
  format they refuse now (the owner's `{Movie CleanTitle}`). The import
  brings it as it is, so files keep their names, and the report names
  the rule; saving the settings here asks for a fix, as in Radarr.
  (The Sonarr import skips an invalid naming row; Sonarr's rules were
  never relaxed the same way.)
- **Providers (17j3a)**: indexers, download clients and connections
  become the movies' copies, their settings read with the movies'
  field lists and validators (Radarr's names, D130), connections
  without a test message and with Radarr's events. A copy joins the
  shows' copy of the same provider by the rules an add through Radarr's
  API follows (D129–D131), so importing Sonarr and Radarr gives one
  linked entry per shared client or indexer. Implementations
  Denkeeper lacks (PassThePopcorn, torrent RSS) are skipped and named.
  Remote path mappings are shared by both libraries; one here already
  is left alone.
- **A release profile naming an indexer** gets the movies' copy of it;
  when that indexer didn't come it is added disabled, as the Sonarr
  import does, rather than applying to every indexer.
- **Lists, metadata, auto tagging (17j3b)**: import lists come with
  the movies' fields and validators and the API's own rules (a root
  folder here, a profile that came). Each of Radarr's metadata
  consumers replaces the movies' consumer of its kind, as Radarr has
  one of each, so its on/off and settings win. Auto tagging rules get
  Radarr's tag and quality profile ids mapped to the movies' and pass
  the movies' validators; one naming an id that didn't come fails
  rather than testing the wrong tag or profile. Rules apply as soon as
  they are saved, so a rule that removes its tags automatically takes
  them off imported movies that don't match, as in Radarr.
- **The page (17j4)**: Settings > Import from Radarr is
  `/settings/movies/import`, beside the movies' other settings, and
  the same page as the Sonarr import's with Radarr's wording; it queues
  `ImportRadarr` through the API as that page queues `ImportSonarr`.
- **Movies (17j2)** are added as the API adds them, from TMDB's
  details, with Radarr's folder (as it is, not built from the naming),
  monitoring, minimum availability, profile and tags, and their
  refresh queued (D153); a command-line import leaves it for the next
  start. No "movie added" notice: the movie was added long ago.
  Radarr's added dates and its file record (quality, languages, group,
  edition, flags, date) come too, so Wanted, sorting and upgrades see
  what Radarr saw before any rescan. Radarr's TMDB id is trusted; when
  TMDB no longer has it the movie is found again by IMDb id. A movie
  whose TMDB id or folder is here already is skipped, so a re-run is
  clean.
- **Collections** come from TMDB (title, overview, movies, as the
  refresh keeps them, D157) with Radarr's settings, monitored or not;
  one already kept takes Radarr's settings. A monitored one then adds
  its missing movies on its next sync (D158), as in Radarr.
  Exclusions come by TMDB id.
- **Steps:** 17j1 the settings; 17j2 movies (added from TMDB with
  Radarr's settings) and their files; 17j3 the providers, lists,
  metadata consumers, path mappings and auto tagging; 17j4 the page.
  History and blocklist aren't imported, as with Sonarr's (D35).

- Amended by D206: a new movie's refresh is queued only once its files and
  dates are stored.

## D177. Music beside shows and movies (Lidarr) (2026-12-21)
The owner: Denkeeper covers the third media type too. Plan: PLAN.md
step 19. D98's split holds, with music as the third library. The
owner's choices:
- **API**: Lidarr's API v1 at `/api/v1`, beside v5 and v3, the same API
  key; `system/status` says `appName` "Lidarr" so clients (Prowlarr and
  the rest) see a Lidarr.
- **Metadata from MusicBrainz directly** (owner), not Lidarr's own
  metadata server (`api.lidarr.audio`), which the Lidarr project runs
  for Lidarr. MusicBrainz's public API asks for at most one request a
  second and a User-Agent naming the application and a contact: it is
  `Denkeeper/<version> ( <project URL> )`, never the owner's details.
  Lidarr's `SkyHookProxy` mapping is followed over MusicBrainz's own
  data (artists, release groups as albums, releases, recordings as
  tracks). Album art from the Cover Art Archive; artist images from
  fanart.tv or TheAudioDB only with a key the user gives, else none.
  First adds of large artists are slower than Lidarr's; refreshes fetch
  only what changed where MusicBrainz allows.
- **Identification** by tags, names and durations first (Lidarr's
  distance and track mapping, ported with its test cases).
  Fingerprinting comes later and optional (owner): pure-Rust
  Chromaprint and AcoustID with the user's own key (19k).
- **Tag writing** (owner): Lidarr's retag, off by default as in Lidarr,
  with `lofty` (pure Rust, no TagLib).
- **Lists not ported**: Spotify (signs in through Lidarr's OAuth
  service) and Lidarr Lists (Lidarr's hosted service).
- **Lidarr import**: last, from Lidarr's schema with made-up rows; the
  owner has no Lidarr install (19l).
- **Providers**: the link groups (D129-D131) already allow one copy
  per library (`UNIQUE (link_id, library)`), so music joins as a third
  copy; the UI gets a third checkbox.
- No test calls MusicBrainz, the Cover Art Archive, fanart.tv,
  TheAudioDB, AcoustID or Last.fm: each gets a fake under
  `tests/support`.
- **The sub-steps** below (19b1 to 19l3) are the rules each part of
  step 19 settled, where Lidarr is followed and where not. HISTORY.md's
  entries 19a to 19l4 log what each part built and tested; the pages
  of 19h5e4 (Settings > Music > Naming), 19i11b (the music's Wanted
  lists) and 19l4 (Import from Lidarr) are described there only.
- **The third library (19b1)**: `Library::Music`, stored as `music` in
  every per-library table (migration 77). Until a part builds music's
  side, its arm gives nothing (no events, no delay profiles, no auto
  tagging conditions) or, where no route can reach it yet, the shows'
  behaviour (provider fields and validators, until 19f); the provider
  pages still pair shows and movies until music's checkbox (19f).
  Lidarr's custom formats have four of Sonarr's kinds (release title,
  indexer flag, size, release group) and its Newznab API key hosts are
  Radarr's.
- **Qualities and profiles (19b2)**: Lidarr's 38 qualities with its own
  ids, its definitions (sizes in kilobits a second, as its size check
  multiplies them by an album's length) and its default quality
  profiles, grouped by group weight as Lidarr does (Radarr groups by
  weight). Lidarr's profile item is Radarr's, so the type is shared.
  Metadata profiles store `{id, allowed}` lists in Lidarr's order (by
  name descending in .NET's culture order, so letters before case),
  with Lidarr's Standard and None; names are unique. Editing them comes
  with the API (19b4, 19d1).
- **Fetching an artist (19b3a)**: Lidarr asks its server for an artist
  with album summaries, then each album. From MusicBrainz: the artist
  (aliases, genres, rating, URL links), its release groups by browse
  (100 a page), the metadata profile's type rules applied, then only
  the wanted groups' releases by browse with media, recordings, track
  artists and labels (a page ends at 500 tracks); a group is kept when
  one of its releases has an allowed status, with all its releases, as
  Lidarr keeps them. Unwanted albums cost no release requests, so a
  large discography with a narrow profile stays quick. MusicBrainz
  has no overview text; artists have none. A release without a status
  counts as Official, a group without a primary type as Other. The
  User-Agent is `Denkeeper/<version> ( <Cargo.toml repository> )`.
- **The music tables and refresh (19b3b)**: as Lidarr, an artist's
  metadata (`artist_metadata`) is its own row, so the artists tracks
  credit have one without being in the library; `artists` holds the
  user's choices, `albums` and `tracks` point at metadata,
  `album_releases` hold their media as API v1's JSON. An album belongs
  to one artist: a release group is listed only under its first
  credited artist (MusicBrainz's browse lists every credited one), so
  `foreign_album_id` stays unique. A partial unique index keeps one
  monitored release per album. A refresh fetches everything, then
  writes in one transaction: the metadata (a merged MBID moves the row
  to the new id, taking over a track artist's row holding it), track
  artists added when unknown, albums no longer listed removed (Lidarr
  keeps those with files or added by hand; neither exists yet), new
  albums monitored by the artist's `monitorNewItems`
  (`MonitorNewAlbumService`, against the albums already there), stored
  albums and releases keeping their flags, one release monitored per
  album as `MonitorSingleRelease` picks (files counted once there are
  any). Clean names are Lidarr's `CleanArtistName`.
- **`/api/v1` (19b4a)**: Lidarr's API beside v3 and v5, same key, its
  spec vendored as `openapi/lidarr-v1.json` and every response tested
  against it (`tests/api_v1.rs`). Status is the shows' with Lidarr's
  name, version 4.0.0.0 (the reference's major) and only Lidarr's
  fields. Commands and tags are shared; tag details list artists.
  Music root folders are `root_folders` rows of the music library with
  `music_root_folders` beside them (name, default metadata and quality
  profiles, monitor options, default tags), validated as Lidarr's
  controller does and editable but for the path. Lidarr's spec lists
  only 200 for POSTs and PUTs whose controllers answer 201 and 202;
  Denkeeper answers as the code does and the tests check those bodies
  against the 200 schema.
- **Artists in the API (19b4b)**: `/api/v1/artist` lists, reads, looks
  up (MusicBrainz's search, or `lidarr:`/`mbid:` ids; artists already
  added come as the library's), adds, edits and deletes. Adding follows
  `ArtistController`'s rules and `AddArtistService`: the folder is
  Lidarr's default `{Artist Name}` under the root folder, then with the
  disambiguation, then numbered, while another artist has it; the clean
  name is `CleanArtistName`, the sort name Lidarr's `NormalizeTitle`;
  `addOptions.monitor = none` adds the artist unmonitored; the
  `RefreshArtist` for it is queued in the add's transaction. After an
  artist's first refresh its add options set its albums' monitoring
  (`AlbumMonitoredService`; with no track files yet every released
  album counts as missing) and are cleared; the search they may ask for
  comes with the music searches. A PUT with a new path stores it; moving
  the files comes with music files (Lidarr queues `MoveArtist`).
  Deleting removes the artist and its albums (its metadata stays for
  tracks crediting it), the folder too with `deleteFiles`.
  `RefreshArtist` takes `artistIds` (or the older `artistId`), else
  refreshes every artist for a user and those `ShouldRefreshArtist`
  picks on its daily schedule. The MusicBrainz client is in the
  server's state; tests give it a fake or none (503). `nextAlbum` and
  `lastAlbum` come with the album resources (19b4c).
- **Albums and search in the API (19b4c)**: `/api/v1/album` lists
  (all, an artist's, by ids, by MusicBrainz id with
  `includeAllArtistAlbums`), reads (with the artist), edits
  (monitoring, `anyReleaseOk`, which release is monitored), sets
  monitoring in bulk (`/album/monitor`; the spec gives it no body,
  Lidarr's controller answers the albums, as Denkeeper does) and
  deletes (a refresh brings the album back while MusicBrainz lists it,
  until the music lists' exclusions). Statistics are Lidarr's album
  ones over the monitored release. The artist resource gains
  `nextAlbum` and `lastAlbum` (monitored albums after today, and by
  today). `album/lookup` and `/search` read MusicBrainz's release
  group search, without releases (one request per album otherwise);
  `/search` asks for artists and release groups and merges them by
  MusicBrainz's score, an artist first on a tie, where Lidarr's own
  metadata server answers one mixed search. Found albums and artists
  already in the library come as the library's. `POST /album` (adding
  an album with its artist) and `albumstudio` come with the Music
  pages' needs.
- **Images (19b4d)**: Lidarr gets images through its own metadata
  server; Denkeeper asks the sources. Album covers come from the Cover
  Art Archive: a refresh notes a cover when one of the album's releases
  has a front image there (MusicBrainz says so on each release), and the
  release group's `front-500` is kept as `cover.jpg` (originals can be
  tens of megabytes). Artist images come from fanart.tv with the user's
  own key (`[metadata] fanart_api_key`, `DENKEEPER_FANART_API_KEY`;
  without one artists have none): the best liked thumb, background,
  banner and HD logo as Lidarr's poster, fanart, banner and clearlogo
  (a PNG, as Lidarr's `GetExtension`). TheAudioDB was the other choice;
  its free key is shared and rate limited, so fanart.tv only. Images
  are stored on the artist's metadata and the album (migration 81) and
  fetched after each refresh, the changed or missing ones only (a
  `sources.json` per folder, as the shows'). Lidarr keeps artists'
  under `MediaCover/{artistId}/`, which series have (D67), so they go in
  `MediaCover/Artists/{id}/`; albums' in `MediaCover/Albums/{id}/` as
  Lidarr. Nothing is resized: a sized name (`poster-250.jpg`) is served
  the full size, as Lidarr's controller falls back. A refresh removes
  the folders of artists and albums that are gone. Search results show
  no images (Lidarr proxies remote ones; Denkeeper has no proxy).
- **Music pages (19c1)**: Music sits under Movies in the sidebar, with
  Add New; Settings > Music holds the music root folders with Lidarr's
  name and add defaults (the add form starts on the first one's). An
  artist's page is `/music/{MusicBrainz id}`, as Lidarr's frontend
  addresses artists by `foreignArtistId`; it groups albums by Lidarr's
  primary types (Album, EP, Single, Broadcast, Other; newest first),
  with monitoring toggles and Refresh. The add form's Monitor is
  Lidarr's `MonitorTypes` (`none` adds the artist unmonitored), its
  search option is passed on for the music searches. Edit changes
  monitoring, new album monitoring, the profiles and the path (not
  moving files); delete can take the folder. Every change goes through
  `/api/v1` in process (D30). Only local images are shown: remote ones'
  hosts don't expect the pages to load them.
- **Albums' pages and tracks (19c2)**: `/api/v1/track` follows Lidarr's
  `GetTracks`: an artist's (without `albumId`), a release's, an album's
  monitored release's, or by ids, 400 without any; a track's `artistId`
  is its album's artist, not a guest it credits. An album's page is
  `/music/album/{MusicBrainz id}`: its facts, its releases to choose the
  monitored one from (with Any release, Lidarr's `anyReleaseOk`) and
  the monitored release's tracks by disc.
- **Editing music profiles (19d1)**: `/api/v1/qualitydefinition`
  (`PUT /{id}`, `PUT /update`), `/api/v1/qualityprofile` and
  `/api/v1/metadataprofile` (`POST`, `PUT`, `DELETE`, `GET /schema`) as
  Lidarr's controllers. Definitions take any sizes (Lidarr checks none;
  kilobits a second); an empty title keeps the old one. Quality
  profiles run Radarr's item and cutoff validators over Lidarr's
  qualities (Lidarr's are the same code) and have no minimum upgrade
  score. Metadata profiles need a name other than "None" and an allowed
  primary type, secondary type and release status. Deleting a profile
  an artist or a root folder uses answers Lidarr's 400 ("Profile [n] is
  in use.", "Metadata profile [n] is in use."), by the foreign keys.
  Where Lidarr throws an `InvalidOperationException` (a 500) for
  altering the None profile, Denkeeper answers 400 with its message, and
  checks the stored name, so renaming None isn't a way round it; None
  isn't deleted either. A metadata profile name in use is a 400 on
  `Name` ("'Name' must be unique."), where Lidarr's database throws.
  `PUT /qualitydefinition/update` answers 202 with every definition, as
  Lidarr's `UpdateMany`, though the spec documents no body. The pages
  are the shows' and movies' profile and quality pages with a third
  library (Settings > Music > Profiles and Quality Sizes; sizes on the
  definitions, no delay or release profiles until 19d3), and Metadata
  Profiles at `/settings/music/profiles/metadata`, None listed but not
  edited.
- **Music custom formats (19d2)**: `/api/v1/customformat` serves the
  `custom_formats` rows of the music library, as the shows' and movies'
  (D104). Lidarr's four kinds (Release Title, Indexer Flag, Size,
  Release Group) are the shows', but its indexer flags are its own seven
  (Sonarr's less Nuked and Subtitles), and its schema's only built-in
  preset is "Preferred Words". As Lidarr, `DELETE /{id}` answers 200,
  `DELETE /bulk` 200 with `{}` and `PUT /bulk` 202; the spec documents
  no body for the schema (Lidarr's `GetTemplates` returns `object`).
  Music profiles score every music format (scores live in
  `music_quality_profile_format_items`, deleted with the format).
  Matching music releases against them comes with the music search.
- **Music delay and release profiles (19d3)**: own tables (migration
  82), as the movies' (D105): the music library's default delay profile
  is id 1, and a tag picks one delay profile in each library.
  `/api/v1/delayprofile` is the shared delay code, answering `DELETE`
  with 200; Lidarr's reorder query is `afterId` (`after`, as the others,
  is taken too). Lidarr's develop code at the reference commit has moved
  delay profiles to a `name` and a list of protocol `items`, but its
  `openapi.json` (vendored) still documents the flat shape the shows'
  and movies' use; Denkeeper follows the spec. `/api/v1/releaseprofile`
  is Lidarr's: no name, terms as lists (a comma-separated string is
  taken too), one indexer (0 for any, checked against the music
  library's when enabled), and only Lidarr's two checks ("Either 'Must
  contain' or 'Must not contain' is required", "Indexer does not
  exist"). Tags count both (`delayProfileIds`, `restrictionIds` in
  Lidarr's tag details) and stay while used. Settings > Music > Profiles
  lists them through the shared pages; the release form has no name
  and offers any indexer until music has its own (19f).
- **Music quality parser (19e1)**: `denkeeper-parser::music_quality_parser`
  is Lidarr's `QualityParser` and `MediaFileExtensions`: a file's audio
  description with its bitrate and sample size wins when it names a
  quality (detection `MediaInfo`, upstream's `TagLib`), then the name's
  codec, bitrate (or Vorbis q level) and 24-bit marks, then the
  extension. Lidarr's detection source has no unknown, so a model starts
  at `Name`, as upstream's. Its fixture runs from `corpus/lidarr/`;
  the one method upstream ignores is skipped by name.
- **Music title parser (19e2)**: `music_title_parser` is Lidarr's
  `Parser`: `ParseAlbumTitle` (its album patterns in order, discography
  years, the year's confidence against the current UTC year),
  `ParseAlbumTitleWithSearchCriteria` (a pattern built from the searched
  artist and albums with .NET's `Regex.Escape`, which leaves `]` and `}`;
  the port escapes them too, the same literals), `ParseMusicTitle` and
  `ParseMusicPath` (a track file's artist, with upstream's acronym loop
  and its reused counter kept), `ParseReleaseGroup` and the title
  cleaning matching uses. No album pattern has a `subgroup` or `hash`
  group, so upstream's sub group and release hash steps never fire and
  are left out. `ParsedTrackInfo` holds only what the name parser
  fills; the tag fields come with the import.
- **Music release matching (19e3)**: `denkeeper-matching::find_music`
  is Lidarr's `ParsingService` over identities the caller loads, as
  movies' (D128): the searched artist when the names clean alike, then
  the one artist with the clean name (several is an error, upstream's
  `MultipleArtistsFoundException`), then its fuzzy scoring functions;
  albums by a discography's years, the searched album named exactly
  (its year deciding between namesakes), the one album with the clean
  title whose year fits, then fuzzy title scores with the year's bonus
  or penalty. Upstream's own quirks are kept where they decide results
  (the year-scored list's gap compares against the unfiltered entry
  before it). `fuzzy` holds `LevenshteinDistance`, `FuzzyMatch` and
  Bitap's `FuzzyContains` over UTF-16 code units, as .NET's strings;
  Bitap's `BigInteger`s are bit sets of the pattern's width, since
  every step only shifts left or combines bits in place. Upstream mocks
  the services in its parsing service fixtures; the port runs them on
  small libraries holding what the mocks returned.
- **Music indexers (19f1)**: a music copy of an indexer, linked as
  D129's; a new copy links to the shows' copy first, then the movies'.
  Lidarr's fields: music categories (3000, 3010, 3030, 3040), an early
  download limit in days, a discography seed time; no multi languages,
  fail downloads or season pack goals, and Lidarr's presets. A save now
  pushes only the shared settings the saved copy has, so the music's
  copy, without fail downloads, leaves the others' as they are. The
  provider kinds take their library as a `u8` const parameter (an enum
  can't be one). Lidarr's provider controller is Radarr's but for the
  bulk `PUT`'s 202 (`ProviderApi::V1`). `/api/v1/config/indexer` is the
  shows' shared row, as Lidarr's resource has the same four settings;
  `/api/v1/indexerflag` lists Lidarr's seven flags.
- **Music download clients (19f2)**: a music copy of a client, linked
  as D130's, its settings under Lidarr's names (`musicCategory`,
  `musicImportedCategory`, `musicDirectory`, `recentMusicPriority`,
  `olderMusicPriority`; Radarr's shape otherwise) and read by the
  clients under Sonarr's, as the movies' are. Lidarr's categories
  (`lidarr`, SABnzbd `music`, NZBGet `Music`) and its 14 days for a
  recent album. `/api/v1/config/downloadclient` is the shows' shared
  row (Lidarr's resource has no poll interval), and
  `/api/v1/remotepathmapping` the shared mappings, its `PUT` answering
  202 as Lidarr's. Found then: a stored music client was read back as
  the shows'; fixed.
- **Music connections (19f3)**: a music copy of a connection, linked as
  D131's, with Lidarr's events (`ReleaseImport` for its import, artist
  and album hooks, download and import failures, track retags; no
  manual interaction), checked by the schema (migration 83), and each
  implementation's Lidarr hooks (`OnUpgrade` follows `OnReleaseImport`).
  Lidarr's fields: Discord's own field lists, its author as "Host", no
  manual interaction fields; Telegram without instance name or
  metadata links; Emby / Jellyfin without path mapping; its Webhook
  test payload. A linked save pushes only the shared settings the saved
  copy has, and linking ignores a shared setting one copy lacks. Music
  notices (their messages) come with the steps that raise them.
- **Music on the provider pages (19f4)**: Settings > Indexers, Download
  Clients and Connect list each linked provider once with every
  library it has a copy in, offer adding one for any library, and give
  each form a checkbox per other library (`copy.<library>`) that adds
  or removes that library's copy, as D132 did for two. Lidarr's
  triggers on a music connection's form. Metadata consumers stay the
  shows' and movies' until the music's metadata files (19h).
- **Music search requests (19g1)**: Lidarr's `NewznabRequestGenerator`
  for albums and artists: an audio search (`t=music`) when the caps list
  `q`, `artist` and `album`, then a tier of plain `t=search`; a
  self-titled album adds the year. Lidarr puts its audio parameters
  after an empty `q=` (`&q=&artist=...`); kept as sent, since indexers
  are used to it. Caps read `audio-search`, defaulting to Lidarr's
  `q,artist,album`. Queries are Lidarr's `GetQueryTitle` ("Various
  Artists" as `VA`, apostrophes kept), not the shows' clean titles.
- **Music specifications (19g2a)**: Lidarr's decision specifications as
  pure functions (`music_search/music_specs.rs`), in its order, the disk
  ones (`FreeSpace`, `DeletedTrackFile`) only when nothing else rejects.
  An album has many track files, so Lidarr's own
  `UpgradableSpecification` is ported beside Sonarr v5's
  (`music_upgradable.rs`): every file's quality counts, a proper under
  "do not prefer" is equal, and upgrades off block propers too. Music
  qualities run through the shared `QualityProfile` with their ids and
  names (no source or resolution) and sizes in kilobits a second.
  `RawDiskSpecification` (a container only Gazelle and Redacted give)
  and `SameTracksGrabSpecification` (not implemented upstream) are left
  out. Lidarr's messages are kept, its oddities too
  (`DeletedTrackFileSpecification` says "Artist is not monitored").
- **Music decisions (19g2b)**: `music_decision.rs` is Lidarr's
  `DownloadDecisionMaker` for one release and what mapping found (no
  artist, an artist without albums, or albums), and its
  `DownloadDecisionComparer`: quality, score, the year's match, protocol,
  indexer priority, peers, a discography then fewer albums, age, size.
  Lidarr's `Round` floors (Sonarr's and Radarr's truncate), so the size
  steps floor here. Music custom formats read the release title and
  group, size and Lidarr's seven indexer flags, its four conditions.
  An unmapped release keeps the searched artist and albums for a forced
  grab, as Lidarr.
- **Music searches (19g2c)**: `music_release_search.rs` loads an
  artist's judge (its profile with the definitions' sizes, music custom
  formats, the albums with their releases' shortest and longest
  lengths, release and delay profiles) and runs Lidarr's `AlbumSearch`
  and `ArtistSearch`: the artist's music indexers by tag and kind, each
  release parsed (by the search's names when the title alone doesn't
  read or maps to nothing), mapped by `find_music::map_release`, decided
  and deduplicated by guid. Track files, history, the blocklist,
  pending and queued releases join the judge with the steps that keep
  them. `/api/v1/release` answers as Lidarr's controller, with two
  differences kept from the movies': a missing album or artist is a 400
  with Lidarr's message (Lidarr answers 500 with it), and `protocol` is
  the spec's `usenet`/`torrent` (Lidarr writes its class names), as the
  music indexers already do. `qualityWeight` is the place in Lidarr's
  default profile, whatever the artist's, as Lidarr's. Several artists
  with one name fail the release as Lidarr's catch does ("Unexpected
  error processing release").
- **Music grabs (19g3a)**: migration 84 gives tracked downloads an
  artist (at most one of series, movie and artist) and their albums in
  `tracked_download_albums`, in the release's order, and adds
  `music_history` (Lidarr's `EntityHistory`: an artist, an album or
  none, a track or none) and `music_blocklist` (its album ids an array,
  as Lidarr's list). A grab writes one `grabbed` row per album, with
  Lidarr's data in camelCase; `protocol` there is Lidarr's class name
  (`UsenetDownloadProtocol`) and `indexerFlags` its `[Flags]` text, as
  Lidarr stores them, so later readers parse them as Lidarr does.
  `POST /api/v1/release` resolves the artist and albums as Lidarr's
  controller; a missing album or artist is a 404 there, as the movies'.
  An unknown artist's release found by a search carries the searched
  artist and albums, so it can be forced, as Lidarr's. The grab's
  notification comes with the music's notices; the judge now reads the
  artist's blocklist and each album's last event and imported grab.
- **Music history and blocklist routes (19g3b)**: `/api/v1/history`,
  `/since` and `/artist`, and `/api/v1/blocklist` with its removals, as
  Lidarr's controllers; each row's custom formats come from its title,
  size and flags (Lidarr's `ParseCustomFormat` for a recorded release),
  scored in its artist's profile. Sorting follows Lidarr's sortable
  columns (history: date, artist, album; blocklist: date, artist, source
  title, indexer); other keys sort by date. `POST
  /api/v1/history/failed/{id}` comes with failed music downloads (19g4).
- **Polling music clients (19g4a)**: `RefreshMonitoredDownloads` polls
  the music's clients after the shows' and the movies'. A download's
  title is read and mapped as Lidarr's `TrackDownload` (the artist it
  names, several with the name being none, and its albums); without an
  artist or albums, the grab's artist and every album grabbed under the
  download id stand in (Lidarr's history fallback). A grabbed download
  keeps the grab's, as the movies'. The checks are Lidarr's
  `FailedDownloadService.Check` and `CompletedDownloadService.Check`,
  with "Denkeeper" for "Lidarr" in the messages, as the others'. Failing
  and importing come later (19g4c, 19h): until then music downloads wait
  as `failedPending` or `importPending`.
- **Lidarr's queue reads (19g4b)**: `GET /api/v1/queue`, `/status` and
  `/details` list the music clients' downloads, one item per album as
  Lidarr's `QueueService.MapQueue` (ids its `GetHashInt31` of
  `trackedDownload-{client}-{downloadId}-album{albumId}`), one without
  an album when none is known. The music has no pending releases yet, so
  there are none in the queue. As Lidarr's `PagingResource`, a request
  without `sortDirection` sorts descending, and an unknown sort key is
  the time left; its `album` key (an object .NET can't order) keeps the
  order. The `protocol` filter takes Lidarr's class names
  (`UsenetDownloadProtocol`, what its filter compares) or the spec's
  `usenet` / `torrent`. States are Lidarr's names
  (`downloadFailedPending`, `downloadFailed`). The quality is the
  title's, else the grab's; `trackHasFileCount` is 0 until tracks are
  imported (19h).
- **Album and artist searches (19g4c)**: `AlbumSearch` (`albumIds`, each
  in turn; a missing album fails the command, as Lidarr's `GetAlbum`)
  and `ArtistSearch` (`artistId`, the monitored albums at once) search,
  decide and grab as Lidarr's `AlbumSearchService` and
  `ArtistSearchService`, with its messages. Their criteria never ask for
  monitored albums only (Lidarr never sets `MonitoredEpisodesOnly`).
  Lidarr's `ProcessDecisions` grabs best first and skips a release whose
  albums were grabbed in the run. The music has no pending releases yet
  (19g5): what a delay holds back, or no client took, is counted and
  logged, not kept. A search that reached an indexer sets its albums'
  `last_search_time` (migration 85), as Lidarr's
  `UpdateLastSearchTime`. The judge's queue is now the music clients'
  downloads of the artist (Lidarr's `QueueSpecification`), their quality
  the title's, else the grab's.
- **Failed music downloads and queue removal (19g4d)**: a music client's
  `failedPending` download Denkeeper grabbed is failed after each poll,
  as Lidarr's `ProcessFailed`; `POST /api/v1/history/failed/{id}` and a
  queue removal with `blocklist` fail one by hand ("Manually marked as
  failed"). Failing writes, in one transaction: a blocklist row for the
  grab's protocol (Lidarr's `UsenetBlocklist` / `TorrentBlocklist`; none
  for a protocol neither knows) with every album grabbed under the
  download id; a `downloadFailed` row per album; the tracked row failed;
  and, when the settings redownload, Lidarr's choice of search: one
  album's `AlbumSearch`, `ArtistSearch` when the albums are all the
  artist's, else `AlbumSearch` for them. The client then removes it when
  its settings say so. `DELETE /api/v1/queue/{id}` and `/bulk` follow
  Lidarr's `Remove` (unknown ids in bulk skipped, as its); without
  removal, blocklist or category change the download is ignored, a
  `downloadIgnored` row per album, unless its artist or albums are
  unknown. The queue's grab routes answer 404: no music release is held
  yet (19g5). History data keys are camelCase, as the grabs'.
- **Music pending releases (19g5a)**: `music_pending_releases`
  (migration 86) holds what Lidarr's `PendingReleaseService` holds: a
  release a delay keeps back (`delay`, later ones of the same albums
  `fallback`) or no client took (`downloadClientUnavailable`), with its
  release source. Unlike Lidarr, the albums a release maps to are kept
  with it rather than mapped again on each read. A held release of the
  same title, publish date and indexer for any of its albums takes the
  new reason (not over `downloadClientUnavailable`) and is not added
  twice. After a grab, the artist's held releases of those albums at
  its quality or lower go (`RemoveGrabbed`). The judge's pending
  releases are the artist's held ones (Lidarr's
  `OldestPendingRelease` for the delay). The queue lists them as
  Lidarr's `GetPendingQueue`: not fallbacks, an item per album, the best
  per album (quality in the artist's profile, then the delay profile's
  preferred protocol), due at publish date plus the delay (at least the
  minimum age), at the next RSS sync at the earliest; they count as
  known in `/status`. Removing one blocklists it when asked ("Pending
  release manually blocklisted") and drops the artist's held releases
  of the same album title; `POST /api/v1/queue/grab/{id}` and `/bulk`
  send one now with its stored release source.
- **RSS sync for music (19g5b)**: `RssSync` syncs the shows', the
  movies', then the music's, one message counting all three. The
  music's is Lidarr's `RssSyncService.Sync`: every RSS-enabled music
  indexer not backing off and the held releases (those of indexers gone
  or backing off left out, as `FilterBlockedIndexers`), judged as RSS
  and processed; held releases now rejected for good, or no longer
  available from their indexer, go (`RemoveRejected`, matching title,
  publish date and indexer).
- **Missing album search (19g6)**: `MissingAlbumSearch` (optional
  `artistId`) is Lidarr's: the monitored albums of monitored artists,
  released by today, whose monitored release has a track without a
  file (`AlbumsWithoutFiles`), less those in the queue (its tracked
  downloads, not held releases, as Lidarr's `QueueService`), least
  recently searched first; an album whose search fails is logged and
  skipped. Message: "Completed search for N albums. M reports
  downloaded." Until track files exist (19h) every track counts as
  without one. An add with `searchForMissingAlbums` pushes one for the
  artist after its first refresh (`ArtistScannedHandler`).
  `CutoffUnmetAlbumSearch` waits for 19h: it reads the track files'
  qualities, and with none it would never search anything.
- **Identification distances (19h1)**: `denkeeper-matching` has
  Lidarr's `Munkres` (Robert A. Pilgrim's, MIT, the notice kept),
  `Distance` with beets' weights, `DistanceCalculator` and
  `MapReleaseTracks`, pure over what the tags read and a candidate
  release. Penalty names are an enum rather than strings; `Reasons`
  keeps upstream's order (first added). `Clean` keeps what .NET's
  `char.IsLetterOrDigit` keeps (BMP letters and decimal digits, by
  general category through `unicode-general-category`, already in the
  lock through a dependency) after the parser's `remove_accent`. The
  year penalty takes the current year as an argument instead of reading
  the clock. Lidarr's `IdentificationServiceFixture` cases read releases
  from its metadata server and are not ported; the five pure fixtures
  are, with NBuilder's generated values written out.
- **Reading audio tags (19h2)**: `lofty` 0.26 (MIT or Apache-2.0, pure
  Rust, default features off: no compressed ID3v2 frames) reads what
  Lidarr's `AudioTag.Read` reads with TagLib. Each field comes from the
  first of the file's tags that has it (TagLib's combined tag), the
  primary one first. `lofty`'s common tag drops frames it doesn't map,
  so the MusicBrainz album comment and release status are read from the
  ID3v2 user text frames and Vorbis comments, as upstream does. Lidarr's
  quality parser reads TagLib's codec descriptions; they are rebuilt
  per file kind (`MPEG Version 1 Audio, Layer 3`, `Flac Audio`,
  `MPEG-4 Audio (alac)`), with " VBR" when the first MPEG frame has a
  Xing or VBRI header, as TagLib (a LAME `Info` header is CBR). `lofty`
  reads ID3v2.3 dates correctly, so upstream's `yyyy-dd-MM` workaround
  for TagLib isn't needed. WMA (ASF) isn't read: such a file's quality
  comes from its name, as for any file upstream can't read.
  `IsoCountries` is ported; release countries stay stored as
  MusicBrainz's codes, and `/api/v1/album` shows them by name, as
  Lidarr's metadata does.
- **Track files (19h3)**: `track_files` holds Lidarr's `TrackFile`
  (the full path, as Lidarr; quality as id and revision, as the music
  history; `MediaInfoModel` as JSON) and `tracks.track_file_id` points
  at it (`ON DELETE SET NULL`, Lidarr's `DetachTrackFile`). A file's
  album is `NULL` when unmapped (Lidarr's `AlbumId` 0); a deleted
  album's files become unmapped (`ON DELETE SET NULL`, its
  `UnlinkFilesByAlbum`) unless `deleteFiles` asks for them to go, as
  Lidarr's `AlbumDeletedEvent` handlers. Statistics count files as
  Lidarr's `ArtistStatisticsRepository`, in the read views' SQL.
  `PUT /api/v1/trackfile` never takes a scene name: Lidarr's
  `SceneChecker` wants a release group that its track title parser
  never sets. Deleting a file follows `MediaFileDeletionService`
  (the root folder guard, the recycle bin subfolder, `Unmapped_Files`
  for unmapped ones, "Delete Empty Folders" deleting an artist folder
  left without files) with `trackFileDeleted` history per track. The
  judge reads an artist's files, which tracks lack one and whether each
  file is still on disk.
- **Grouping files (19h4a)**: Lidarr's `TrackGroupingService` is ported
  into `denkeeper-matching` without a regex: its multi-disc patterns
  (`^(?<root>.*dis[ck][\W_]*)\d`, the same with `cd`, then
  `^root\d+$`) are matched by hand, case ignored. Folders are taken in
  ordinal order where .NET sorts by culture. A missing tag stays apart
  from an empty one, as upstream's `null` and `""` (only `""` is a
  various artists title). The fixture's random various artists' names
  come from a seeded generator, 100 seeds for upstream's 100 repeats.
- **Identification (19h4b)**: Lidarr's `IdentificationService` with its
  `CandidateService` over the library only: the release the tags name,
  else the overrides' release, album or artist, else the artists and
  albums the most common tags fit (various artists first when the files
  look like it). Releases not in the library (Lidarr's `AddNewArtists`,
  a MusicBrainz search) and fingerprinting (19k) are not tried, so a
  group without candidates keeps the overrides as given, as upstream's
  does after both fail. `GetBestRelease` is pure in
  `denkeeper-matching`; candidates are loaded with their countries by
  name. Releases redirected in MusicBrainz aren't followed: their old
  ids aren't stored.
- **Names filling missing tags (19h5a)**: Lidarr's
  `AggregateFilenameInfo` is ported into `denkeeper-matching`, which
  takes `fancy-regex` (the parser's version) for its back-references.
  It runs on each group before candidates are looked for, as Lidarr's
  release augmenters do. Like upstream it fills the title, not the clean
  title the track distance reads, so a title from a name doesn't count
  in the distance.
- **Import decisions (19h5b)**: Lidarr's `ImportDecisionMaker` with its
  seven release and five track specifications, run in its (alphabetical)
  order with every rejection kept. A file's quality is always its own
  (Lidarr's tags always give one, `Unknown` at worst); its release group
  is the download's, else its folder's. Percentages are written as .NET's
  invariant culture writes `P1` and `P0` ("85.3 %", "80 %"), and the
  "already imported" date as the movies' is (UTC). Lidarr's `Single` over
  an album's monitored release throws when there is none, which it
  catches as the specification's rejection; the same text is kept. An
  album deleted between identification and the decision is rejected as
  no longer in the library (not upstream's). Lidarr's unchanged-file
  filter belongs to the rescan (19h6).
- **Naming (19h5c)**: Lidarr's `FileNameBuilder` for tracks in
  `denkeeper-organizer`'s `track_file_name_builder.rs`, sharing the
  shows' token replacement, title shortening and number tokens under
  Lidarr's own title pattern (no comma in a token's format). Its
  settings are one row (migration 88) with Lidarr's defaults, served at
  `/api/v1/config/naming` with Lidarr's rules. Lidarr's basic naming
  fields come only from a season and episode pattern, which track
  formats lack, so they are false and the separator is left out, as
  Lidarr's are. Its examples action is untyped in its spec (no body
  declared) but sends one, as here. The samples' album is released
  this year, as Lidarr's. Tracks of one file are ordered by medium and
  position (Lidarr: release and the printed track number). An unknown
  medium's tokens are empty (Lidarr throws).
- **Importing approved files (19h5d)**: Lidarr's `ImportApprovedTracks`
  with `UpgradeMediaFileService` and `TrackFileMovingService`, in
  `music_import/music_import_approved.rs`. As the shows' imports (D28),
  a file is placed under a temporary name, its record written with the
  replaced files' `trackFileDeleted` (reason `Upgrade`) and its
  `trackFileImported` history in one transaction, then named; the
  replaced files go to the recycle bin after. Each album's release
  becomes its monitored one. Files are imported by first track number,
  the larger first, over Lidarr's quality order per artist; a track
  already imported by an earlier file rejects the later one. Lidarr
  never sets `SceneSource`, so imported tracks carry no scene name; the
  history's source title is then the file name without extension, as
  Lidarr's. The file date setting reads the album's release date. The
  indexer flags come from the download's latest grab. A file already in
  the library replaces the record at its path without history
  (`ManualOverride`). The album's `downloadImported` waits for the
  download's import (19h5e1).
- **Music downloads imported (19h5e1)**: the music poll imports its
  `importPending` downloads as Lidarr's `CompletedDownloadService.Import`
  with `ProcessPath` (artist overridden, the folder's title parsed,
  replacing the albums' existing files) and removes imported ones when
  the client says so. Each file's outcome is kept in `download_files`
  as the shows' (D8), so files settled stay settled; a track another
  file brought is `skipped`, anything else not imported `rejected`.
  Lidarr's `VerifyImport` decides `imported` (with `downloadImported`
  per album): every file imported, as many tracks as the albums'
  monitored releases, or each album's latest history row of the
  download an import. No eligible files keeps the download pending
  with Lidarr's warning (tried again each poll). Files left behind
  make it `importFailed` (migration 89 adds the state; Lidarr's, shown
  by the queue as is), with `albumImportIncomplete` per album carrying
  the status messages, and it isn't tried again; otherwise it is
  blocked. Lidarr has no rejected-files check (Fail Downloads), so
  none runs. The download's folder stays (as the shows' and movies'
  automatic imports, D89). Notices for music imports wait for the
  music connections' messages.
- **`DownloadedAlbumsScan` (19h5e2)**: Lidarr's command as scripts send
  it: a known music download's path is processed for its artist and
  then verified as the poll verifies it; any other path is a folder or
  file whose name gives the artist (Lidarr's `GetArtist`), its audio
  decided and imported replacing the albums' files. `Copy` honours
  hardlinks, `Auto` moves unless the download's client can't let go.
  A folder imported by moving is deleted once no audio and no large
  `.rar` is left (Lidarr's `ShouldDeleteFolder`), never a music root
  or artist folder; one that gave nothing says why (Lidarr's
  executable and archive check). Lidarr's locked-file check is left
  out (Linux doesn't lock files). Nothing imported fails the command
  with the reasons, as `DownloadedMoviesScan` does (Lidarr reports it
  unsuccessful).
- **Wanted (19h5e3)**: Lidarr's `/api/v1/wanted/missing` and `/cutoff`
  as its `AlbumsWithoutFiles` and `AlbumsWhereCutoffUnmet` read them:
  missing is a released album whose monitored release has a track
  without a file; cutoff unmet an album whose monitored release has a
  file of a quality before its artist's profile's cutoff (the first
  allowed quality when upgrades are off), custom format scores not
  read, as Lidarr's query doesn't. The lists are filtered in SQL and
  sorted and paged in memory, as the movies' (D154), by Lidarr's page
  keys; anything else, and no key, is the release date, newest first
  unless `ascending` is asked (Lidarr's missing default; its cutoff list
  has none). `/{id}` is the album with its artist. `CutoffUnmetAlbumSearch`
  searches the monitored ones not in the queue as the missing search
  does, its `artistId` ignored as Lidarr's.
- **Renaming track files (19h6a)**: Lidarr's `RenameTrackFileService`.
  A file's place comes from the same builder as an import's
  (`track_naming.rs`), over the release its first track belongs to;
  a file of no track is skipped with Lidarr's warning. Previews are
  absolute paths, by album then first track number, both descending
  (`/api/v1/rename`, 404 for an unknown artist). `RenameFiles` with an
  `artistId` and `RenameArtist` move each file as the movies' rename
  does (D143): moved first, its path and Lidarr's `trackFileRenamed`
  history per track recorded in one transaction (moved back if that
  fails), the album's release date as its file date, the artist's
  empty folders removed after. A taken destination or a missing file
  is skipped with a warning. Notices for renames wait for the music
  connections' messages.
- **The music disk scan (19h6b1)**: Lidarr's `DiskScanService` as
  `RescanFolders` (folders, `filter`, `artistIds`), daily over every
  music root folder for changed files (Lidarr's scheduled task). Ported
  as is: a folder under no root stops the scan; a missing or empty root
  stops it with a warning and keeps the records; records of files gone
  from disk go with `trackFileDeleted` history (`MissingFromDisk`);
  `FilterUnchangedFiles` (size, and the date within a second; `matched`
  also re-reads files of no track) picks what is read; decisions with
  the album's existing files, then the import as a download's, without
  replacing; what was read but not recorded is kept as a file of no
  track; changed known files get their size, date, media info and
  quality. `addNewArtists` is not read: adding artists from files waits
  for a lookup by tags. The album's existing files are recorded again
  with the release, as Lidarr's; the command's message counts only the
  others as imported. "Create empty artist folders" is read from the
  stored media management settings (`createEmptyArtistFolders`), off
  until Lidarr's settings route serves it. What queues a scan besides
  the task (a refresh, a new root folder, an album edit) is 19h6b2.
- **What queues a music scan (19h6b2)**: Lidarr's `RescanArtists` after
  `RefreshArtist`: a new artist's folder always (`matched`); otherwise
  by "Rescan after refresh" (the shared media management setting):
  never, only after a user's refresh, or always, and an automatic
  refresh only when it changed something, every music root folder,
  `matched` when it did and `known` when not. The refresh can't tell a
  changed album from an unchanged one, so "changed" is albums added or
  removed. A new music root folder is scanned whole (`none`, as
  `RootFolderService.Add`). An album whose monitored release changes,
  or whose "any release ok" is turned on, has its files unlinked from
  every track of the album and the artist's folder queued for a
  `matched` scan, in one transaction (`AlbumEditedService`; Lidarr
  reads a file's tracks from the monitored release only, so its files
  lose them by the change itself).
- **Downloads found by their id per library (found in 19h7)**: the
  lookup by download id read the shows' clients only (since clients
  became per library, D130), so the movies' manual import, its
  `ManualImport` and `DownloadedMoviesScan`, and `DownloadedAlbumsScan`
  never found their own downloads. The lookup now takes the library.
- **Music manual import, listing (19h7a)**: Lidarr's `GetMediaFiles`
  and `UpdateItems` as `/api/v1/manualimport`. A download's files by
  its id (the music clients' own), a single file, or a folder: its
  artist the one asked for, else the one its name gives, else the
  download's; past 100 files with no artist, files are listed unread.
  `filterExistingFiles` (default on) leaves out recorded, unchanged
  files with tracks; `replaceExistingFiles` (default on) leaves the
  album's library files out of identification, otherwise they are
  counted and listed after the new ones. Reprocessing decides each
  album's files as one release with the artist, album and release
  chosen, keeping the user's quality unless it is Unknown and their
  release group unless blank. The POST answers 202 with the items, as
  Lidarr's does, though Lidarr's spec gives it no body. Rejections are
  all `permanent`: the decisions keep no type.
- **Music `ManualImport` (19h7b)**: Lidarr's `ManualImportService.Execute`.
  A body whose files name an artist or an album release (and no series
  or movie) is the music's. Each album's files are imported as the user
  matched them, approved without the import specifications (as
  Lidarr's), their tags read again, a file under the artist's folder
  kept where it is; refused only when the artist's folder is in no
  music root folder or the artist is gone (Lidarr fails the command
  there; one file's error shouldn't stop the others). "Disable release
  switching" turns the album's "any release ok" off. A download the
  files came from is imported once all its tracks came in (Lidarr's
  count, without the download import's history fallback), and its
  folder deleted when only other files are left and its client lets
  files go.
- **Music > Manual Import (19h7c)**: the movies' page (D152) over
  `/api/v1/manualimport`, for a folder or a download. Without scripts,
  Lidarr's artist, album, release and track pickers become one album
  choice per row (grouped by artist); Recheck matches the file to that
  album's tracks (the release kept while the album is), and Import
  refuses a row whose album changed since. The page lists and imports
  with the album's files kept (`replaceExistingFiles` off): a new file
  replaces only the files holding its own tracks. The album's library
  files aren't listed.
- **Music extras (19h8a)**: Lidarr's lyric and other extra files in
  one table, `music_extra_files` (paths relative to the artist's
  folder; the record goes with its track file, album or artist). With
  the shared "import extra files" setting, a track's extras come from
  its source folder as Lidarr's `ImportExtraFiles` picks them (name
  starting with the audio's, a wanted extension, one `.nfo`), named
  after the track file; lyrics are `.lrc`, `.txt`, `.utf`, `.utf8`,
  `.utf-8`. Deleted, replaced or vanished track files take their extras
  to the recycle bin (`record_deleted` returns them for after the
  commit); an album deleted with its files too. A rename moves every
  extra of the artist after its file (`.1`, `.2` for lyrics sharing an
  extension), before the empty folders go rather than after as in
  Lidarr, so the folders extras leave go too; a taken name is left,
  logged. A scan forgets the extras no longer on disk; it finds no new
  ones, as Lidarr's lyric and other importers never do (`Augment`
  leaves their tracks empty). Unlike Lidarr, a file already in the
  library recorded again (its release changed) keeps its extras: Lidarr
  recycles them with the old record (`ManualOverride`).
- **Music metadata consumers (19h8b1)**: Lidarr's three, Kodi (XBMC) /
  Emby, Roksbox and WDTV, seeded off with their defaults (migration 91)
  as the music library's own rows (as D148 for the movies), served at
  `/api/v1/metadata`; the provider kind takes the `LIB_*` library as
  the indexers' and connections' do. Settings > Metadata lists and
  edits them beside the other libraries'. Writing their files is 19h8b2.
- **Music metadata files' texts (19h8b2a)**: Lidarr's Kodi `artist.nfo`
  and `album.nfo`, Roksbox's and WDTV's track `.xml` (one document per
  track, joined by newlines) and their images' names, pure in
  `metadata_files/music_consumers.rs`, as `XDocument.ToString()` writes
  them. MusicBrainz has no overview or band members, so `biography`,
  `outline` and `artistdesc` are empty elements and WDTV's `member` an
  empty string (`<member></member>`, as Lidarr writes an empty join);
  albums have no rating. Images come from the kept covers (D177), not
  the remote address Lidarr fetches album covers from. An existing file
  is claimed by the first consumer that knows it (Kodi, then Roksbox),
  as a path is recorded once; Lidarr records it for each.
- **Writing the music metadata files (19h8b2b)**: Lidarr's
  `MetadataService` in `metadata_files/music_writer.rs`, rows in
  `music_extra_files` with `kind = 'metadata'` (migration 92: consumer,
  type, hash). An import writes the file's track `.xml` and, when it
  made the artist's or the album's folder, their NFO and images
  (`CreateAfterTrackFolder`); a scan of an artist records the files it
  finds (`ExistingMetadataImporter`: artist ones, album ones in a folder
  of one album's files; never a track's) and writes everything; covers
  kept anew by a refresh are copied (`MediaCoversUpdatedEvent`); a
  rename moves album files into their files' folder and track `.xml`s
  to the files' names, a taken name left, logged. Album paths are kept
  relative to the artist (Lidarr records them absolute), and an
  unchanged NFO that should move is written at its new place (Lidarr
  only records the new place). A rename that makes a new album folder
  doesn't write there (Lidarr's `TrackFolderCreatedEvent` would re-point
  the old NFO's row without moving it). Deleted, replaced or vanished
  track files take their `.xml` with them (19h8a).
- **Lidarr's settings routes (19i1)**: `/api/v1/config/host`, `ui`,
  `mediamanagement` and `metadataprovider` laid over the shared
  settings as Radarr's are (D171; `movie_settings_routes.rs` now serves
  both shapes through one `view` and `save`). Lidarr's own fields are
  stored beside the shared ones: `fileDate` as `musicFileDate`
  (`none`, `albumReleaseDate`), which track imports and renames now
  follow instead of the shows' setting; `createEmptyArtistFolders`
  (read by the scan since 19h6b2, settable only now);
  `autoUnmonitorPreviouslyDownloadedTracks`, `watchLibraryForChanges`
  (Denkeeper doesn't watch folders), `allowFingerprinting` (19k) and the
  `expand…ByDefault` UI flags, kept for clients. The metadata provider's
  `writeAudioTags`, `scrubAudioTags` and `embedCoverArt` wait for 19j;
  its `metadataSource` (a SkyHook server) is kept and checked as Lidarr
  checks it, but unused: Denkeeper asks MusicBrainz itself.
- **Lidarr's calendar (19i2)**: `/api/v1/calendar`, `/{id}` and
  `/feed/v1/calendar/lidarr.ics` (and `Lidarr.ics`, as for Radarr).
  Albums whose release date (midnight UTC, as Lidarr keeps it) falls
  between start and end, both included, monitored albums of monitored
  artists unless `unmonitored`, filtered in SQL (`AlbumSelection`'s
  dates and `monitored_only`); `tags` by id or label match the artist's.
  The feed's events have no `STATUS` (Lidarr's line is commented out;
  `ical::Event::confirmed` is now optional), and no description or
  categories, as Denkeeper keeps no album overview or genres.
- **Moving artist folders, the artist editor (19i3a)**: Lidarr's
  `MoveArtistService` as `MoveArtist` in `import/series_folder.rs`, with
  a pending path as the series' and movies' (D49, D145; migration 93):
  the path changes once the folder has moved, the old one is kept when
  the move fails. Lidarr sets the path at once and reverts it. Track
  file paths are whole, so they follow every path change (Lidarr's
  `ArtistMovedEvent` handler): after a move, and at once when a PUT or
  the editor changes the path without moving. `PUT /api/v1/artist/{id}`
  takes `moveFiles`; `PUT /api/v1/artist/editor` (202 with the artists,
  as Lidarr's controller; its spec documents no body) and `DELETE`, with
  Lidarr's `ArtistEditorValidator` and the tags checked. A new root
  folder keeps each folder's name, or with `moveFiles` queues a
  `MoveArtist` per artist (Lidarr's one `BulkMoveArtist`) to the
  folder the naming settings give. Deleting a deleted series', movie's
  or artist's folder now minds artists' folders and music root folders
  too (it minded only the shows' and movies').
- **Album Studio (19i3b)**: `POST /api/v1/albumstudio`, Lidarr's
  `AlbumStudioController` with its `SetAlbumMonitoredStatus`, now over
  albums with track files too (`future` unmonitors them, `missing`
  monitors released albums without files and unmonitors those with,
  `existing` the other way round). As in Lidarr, no options change the
  artist only, an unknown `monitor` with no albums named changes
  nothing, and `none` unmonitors the artist. An unknown artist id is
  skipped; Lidarr fails the request.
- **The artist folder by the naming settings (19i3c)**: Lidarr's
  `GetArtistFolder` (the naming settings' artist folder format) now
  names a new artist's folder, a found artist's `folder` in lookups and
  searches, and the folder the root folder check compares; they used
  Lidarr's default `{Artist Name}` whatever the settings said.
- **Lidarr's system routes (19i4)**: as Radarr's (D169, D170): the
  database log and log files (`contentsUrl` under `/api/v1`), backups,
  restart, shutdown, the one scheduler's tasks, disk space, the file
  system and the shared custom filters (located under `/api/v1`)
  through the same handlers. `filesystem/mediafiles` lists audio files
  as `{path, name}`, as Lidarr's (the disk scan's skipped folders and
  files left out; Lidarr lists them). Languages are Lidarr's own short
  list (`Language.All`, Sonarr v3's 34) by name; an unknown id is a 404
  (Lidarr fails). Lidarr's spec documents no body for restart,
  shutdown and the file system listing; its controllers send one, and
  so does Denkeeper. `/api/v1/update`, `/system/routes` and
  `/localization` wait, as v5's and v3's do.
- **Lidarr's parse (19i5)**: `/api/v1/parse` parses and maps a title
  as release decisions do (`music_release_search::map`, no search's
  names), the artist and albums it maps to, the custom formats at size
  0 scored by the artist's profile (0 without one; then the formats
  the title matches among all the music's). A blank title answers
  `null`, as Lidarr's `return null`; one that doesn't parse the title
  alone. Several artists of the name, where Lidarr's `Map` fails, map
  to none. `artistTitleInfo` holds the name and year 0, as Lidarr's
  `GetArtistTitleInfo`.
- **Lidarr's health (19i6)**: `/api/v1/health` is the music's report
  (`health_report` over the music root folders holding artists, the
  music's clients and indexers), with Radarr's v3 shape and Lidarr's
  wiki. No empty root folder warning (Lidarr has none). Lidarr's
  `RemovedArtistCheck` reads artists a refresh found gone from
  MusicBrainz: migration 94 allows `deleted` as Lidarr's
  `ArtistStatusType`, and a refresh whose artist lookup is answered
  404 (not a later request's) marks the artist
  so, changes nothing else and succeeds; the next refresh that finds
  it sets MusicBrainz's status again. **Not ported**: Lidarr then
  deletes an artist with no track files from the library (and its
  folder). A 404 from a remote service shouldn't remove the user's
  library entry; the health check tells them instead. `FpcalcCheck`
  waits for fingerprinting (19k), `ImportListRootFolderCheck` for the
  music's import lists; there are no Gazelle indexers here. The
  `CheckHealth` announcement merges all three libraries' reports.
- **Lidarr's import list exclusions (19i7a)**: their own table
  (migration 95), by MusicBrainz id: an artist's under its name, an
  album's (release group) as `Artist - Album`, as Lidarr's delete
  handlers name them. `/api/v1/importlistexclusion` checks a GUID
  (.NET's `Guid.TryParse` formats, written out rather than adding a
  dependency), not excluded yet, and a name. Deleting an artist (also
  through the editor) or an album with `addImportListExclusion`
  excludes it first; an artist's refresh leaves excluded albums out,
  so a stored one goes as one MusicBrainz stopped listing. Lidarr's
  exclusion updates when an artist's id changes or artists merge wait
  for those refresh cases.
- **Which music import lists (19i7b on)**: Lidarr (another instance),
  Custom, Headphones, Last.fm User and Tag, MusicBrainz Series.
  Lidarr Lists (Lidarr's chart service) and Spotify (signed in
  through Lidarr's servers) need Lidarr's own servers and aren't
  offered, as the metadata comes from MusicBrainz directly; the
  MusicBrainz Series list reads MusicBrainz's series, not Lidarr's
  server. Last.fm takes the user's own API key (Lidarr ships its
  project's key, which isn't Denkeeper's to use).
- **Music import lists stored and served (19i7b)**: their own table
  (migration 96) with Lidarr's `ImportListDefinition` (automatic add,
  `shouldMonitor`, monitoring existing, search, root folder, new item
  monitoring, both profiles) and tags (in `/api/v1/tag/detail`'s
  `importListIds`). `/api/v1/importlist` on the shared provider routes:
  Lidarr's controller rules (a music root folder, existing quality and
  metadata profiles), its `listType` and `listOrder` numbering, a new
  list's automatic add on when its default settings are valid. Each
  list fetches and tests as Lidarr's (`CleanupListItems` included);
  a MusicBrainz series is read by the server (19i7c). Lidarr's
  provider `message` (the series' warning) isn't served, as no
  provider's is.
- **The music list sync (19i7c)**: `ImportListSync` syncs the music
  lists beside the others (one command name; `musicDefinitionId` names
  one music list, as `movieDefinitionId` a movie list, and a saved list
  queues it). Lidarr's fetch (automatic add, the minimum refresh
  interval, back-off; a list named alone is always fetched), its
  `DistinctBy`, its mapping (albums by id or by title and artist,
  artists by name, through MusicBrainz), exclusions, the existing
  album's and artist's monitoring with their searches, new artists
  added with its add options (a list monitoring specific albums
  monitors only the listed ones). Listed albums are added as Lidarr's
  `AddAlbums` adds them (19i10c): by hand, whatever the artist's
  metadata profile, with `anyReleaseOk`, searched after the refresh
  when the list searches and the artist was in the library, those
  artists refreshed with `isNewArtist` (the new ones have their own
  refresh); before 19i10c a library artist's album outside its profile
  was skipped. A MusicBrainz series is read
  from MusicBrainz's `series` with its release groups, each album's
  artist then looked up (Lidarr's metadata server answers with both). A
  lookup that fails skips its item, where Lidarr's sync would stop.
  Without a TMDB key the music lists still sync; the others are left.
- **Music list pages (19i7d)**: Settings > Music > Import Lists, on the
  provider pages as the movies' (Lidarr's form: monitoring, monitor
  existing albums, search for new items, root folder, new albums, both
  profiles; a new list monitors all artist albums, as Lidarr's add
  form), with the music exclusions (a MusicBrainz id and a name) below.
  The artist's delete page offers Lidarr's Add List Exclusion. An
  enabled list is tested as it is saved, as in Lidarr.
- **Music auto tagging (19i8a)**: the music library's own rules (as the
  movies', D173) with Lidarr's seven conditions (Genre, Metadata
  Profile, Monitored, Quality Profile, Root Folder, Status, Tag) at
  `/api/v1/autotagging`. As in Lidarr they are applied by the artist
  refresh only (its `UpdateTags`): an add refreshes the artist, an edit
  waits for the next refresh. A delete answers 200, as Lidarr's.
  Settings > Tags lists them as Music Auto Tagging with their own
  forms (`/settings/tags/musicautotagging`), metadata profiles as a
  select (19i8b).
- **Music release push (19i9)**: `POST /api/v1/release/push` judges a
  release as RSS and grabs or holds it (`ReleasePush`), as the movies'
  (D137), and answers one resource, as Lidarr's. The protocol is read
  as Lidarr's class names or `usenet`/`torrent`; unlike Lidarr, whose
  `ToModel` runs before the protocol is resolved, a push saying
  `torrent` keeps its torrent fields. An unknown protocol is a 400
  (Lidarr's `Single` throws a 500).
- **Albums kept by refreshes (19i10a)**: migration 98 gives albums
  Lidarr's add options: `add_type` (`automatic`, `manual`) and
  `search_on_add`. A refresh no longer deletes an unlisted album added
  by hand or with track files (an album with files was deleted before,
  its files unmapped): each is looked up by itself (Lidarr's
  `GetAlbumInfo`, all its releases whatever the profile) and kept as
  it is when MusicBrainz doesn't have it. `RefreshAlbum` (`albumId`,
  `isNewAlbum`) refreshes one album the same way, deleting it when not
  found and neither manual nor with files; a new album's artist folder
  is scanned for matches. An album MusicBrainz credits to another
  artist stays under its own (Lidarr moves it, adding that artist), and
  a merged release group keeps its stored id. After a refresh, Lidarr's
  `AlbumRefreshedService` searches (one `AlbumSearch`) the albums
  flagged `search_on_add`, flags cleared, and for an artist past its add
  and monitored the monitored albums the refresh added that came out in
  the last 180 days or by tomorrow. Lidarr runs it after the scan that
  follows; here right after the refresh (as the add options, 19b4b),
  and for `RefreshAlbum` too.
- **Adding an album (19i10b)**: `POST /api/v1/album` validates as
  Lidarr's `AlbumController` (the album not stored, its artist's fields
  under `Artist.` whether or not the library has the artist), then as
  `AddAlbumService`: the album from MusicBrainz (an unknown id is a 400,
  "An album with this ID was not found"), exclusions of it and its
  artist removed, the artist added when new (no search of the album
  when the artist's add searches its missing albums), the album stored
  as `manual` with the user's monitoring, `anyReleaseOk` and
  `searchForNewAlbum`. Lidarr stores it without releases until its
  refresh; here they come with it. Then Lidarr's `AlbumAddedHandler`:
  `RefreshArtist` for a new artist or one due (`ShouldRefreshArtist`),
  else `RefreshAlbum` with `isNewAlbum`. 201 with the album, as
  Lidarr's `Created`.
  Lidarr's album rules leave out `ArtistPathValidator`, so the
  library's artist may send its own path. Music > Add New lists the
  albums MusicBrainz finds below the artists (19i10d), each added as
  Lidarr's add album modal adds one: monitored or not, searched or not,
  to the library's artist, or with a new artist's choices (its albums
  monitored "None" by default, so only this one is).
- **Albums on the Calendar (19i11a):** each album shows on its
  release day, as MusicBrainz gives it (a day, as the movies' dates),
  with Lidarr's `getStatusStyle`: all tracks downloaded, some partial
  (the warning colour; Lidarr gives it no style), then downloading,
  unmonitored (the album or its artist), missing once released, else
  unreleased (drawn as unaired). Search for Missing adds an
  `AlbumSearch` for the albums in range released without every track
  and not downloading, monitored or not, as Lidarr's
  `createMissingAlbumIdsSelector`. A Music iCal feed button beside the
  others.
- **Writing audio tags (19j1):** with `lofty`, where Lidarr uses
  TagLib. Each format's own tag (ID3v2 for MP3, AAC, AIFF and WAV;
  Vorbis comments for FLAC, Opus, Ogg Vorbis and Speex; MP4's ilst;
  APE for Monkey's Audio, WavPack and Musepack) is split into `lofty`'s
  common tag, TagLib's common fields set, and merged back, so fields
  Lidarr doesn't write stay; then the fields Lidarr writes per format
  (dates, media, label, album comment, release status, Picard's
  alternate Xiph names). ID3v2 is written as v2.4 (TDRC and TDOR full
  dates), `lofty`'s only version. Other kinds (DSD, WMA) are refused.
  A cover, when given, replaces the pictures (FLAC's picture blocks
  too); without one they stay. Lidarr's `Diff` as is.
- **Tags written by the setting (19j2):** Lidarr's `GetTrackMetadata`
  from the library (albums carry no genres here, so the track artist's
  are written, Lidarr's fallback), the album's kept cover embedded when
  "embed cover art" is on. "New files" tags a new download's file once
  placed (after its file date is set, as Lidarr's order); "all files"
  also a file imported where it is; "sync" also files after an artist's
  or album's refresh. Lidarr syncs the files of the tracks the refresh
  changed; the refresh here doesn't tell those apart, so every file of
  the artist (or album) is compared and only those whose tags differ
  are written. A file holding several tracks is left alone, as Lidarr's.
  A write that fails is logged and leaves no history (Lidarr records
  one anyway); a written file's size and time are kept, with a
  `trackFileRetagged` history row per track (`tagsScrubbed`,
  `releaseGroup`, `diff`). Its notification waits for the music's
  notices.
- **Retag (19j3):** `/api/v1/retag` lists, as Lidarr's, the files of an
  artist (or one album) whose tags a retag would change, with the
  changes, by album title, medium and track; an unknown artist or album
  has none (no 404). `RetagFiles` (`artistId`, `files`) and
  `RetagArtist` (`artistIds`) write them whatever the setting, as
  Lidarr's forced writes.
- **Preview Rename and Preview Retag (19j4):** pages from the artist's
  toolbar, as Lidarr's modals: every file that would change, checked,
  with its new path or its tag changes; the checked ones go to
  `RenameFiles` or `RetagFiles`. A note says when renaming or writing
  tags is off. Lidarr's per-album previews are left out: the artist's
  covers its albums.
- **Music notification messages (19i12a):** a notice with an artist
  (`artist`, `albums`, `tracks`, `failureMessage`, `tagChanges` beside
  the shared fields) gets Lidarr's messages: its titles and
  `NotificationService` lines for Telegram (no links, nothing on renames
  or retags) and Emby / Jellyfin, `Discord.cs`'s embeds and
  `WebhookBase`'s payloads. Health and update notices carry no artist
  and keep the shared messages. Lidarr's retag line keeps its ` ? `
  between old and new values; its "Lidarr failed to Import" reads
  "Denkeeper failed to Import". Lidarr's Emby update sends each media
  folder as the text `music` (it assigns the collection type where it
  means to filter on it); Denkeeper sends the music folders' paths, or
  refreshes the library when there are none. Webhook images keep the
  remote URL only, as the movies'.
- **Music notices queued (19i12b):** a notice about an artist goes to
  the music's connections only, and a connection with tags hears only
  about artists sharing one. Queued where Lidarr raises its events: a
  grab (with the release and client), each album an import brought
  files to when Lidarr's "new download" holds (its `ImportApprovedTracks`
  passes "replace existing" as that: downloads and `DownloadedAlbumsScan`
  yes, manual import by the choice, scans no), an incomplete download
  import (the download's title only, as Lidarr's message), a failed
  download that was in a client (Lidarr's handler reads the tracked
  download's artist, so one marked failed from history sends nothing),
  renames, an artist's first refresh after its add, artist and album
  deletes (read before they go), and each retag. Lidarr also notifies an
  album delete when a refresh drops an album MusicBrainz no longer has;
  Denkeeper's refresh doesn't. The deferred retag notification (19j2) is
  this.
- **Fingerprinting's dependencies (19k, the owner's choice of pure Rust
  over Lidarr's external `fpcalc`):** `rusty-chromaprint` 0.3 (MIT; a
  port of Chromaprint, with `rubato` and `rustfft`) computes the
  fingerprints; `symphonia` 0.6 (MPL-2.0, GPLv3-compatible) decodes the
  audio, default features off, with the decoders Lidarr's formats need
  that it has: FLAC, MP3, AAC and ALAC (in MP4), Vorbis (in Ogg), WAV,
  AIFF and PCM. Symphonia has no Opus, APE, WavPack, Musepack or WMA
  decoder: those files aren't fingerprinted. No native libraries.
- **A file's fingerprint (19k1):** `fpcalc`'s defaults: the first 120
  seconds, Chromaprint's second algorithm, the compressed fingerprint in
  Chromaprint's URL-safe base64; the duration is the track's length as
  the container gives it, else the frames decoded. Against `fpcalc`
  1.5 on the same audio, FLAC, MP3, Ogg Vorbis and WAV differ in one or
  two bits of 2400 (the resamplers differ); AAC in MP4 in about 3%,
  as symphonia doesn't apply the MP4 edit list's encoder delay. Both
  are well within what AcoustID's matching allows. Decode errors skip
  the packet and a truncated file ends where it breaks, as `fpcalc
  -ignore-errors`.
- **AcoustID lookups (19k2):** Lidarr's `Lookup` request and reading:
  a batch per POST, recording ids of results scoring over the
  threshold, distinct per file; "too many requests" (code 14) retried
  three times after a second; one request every 0.334 s; 5 s timeout.
  The key is the user's own (`acoustid_api_key` or
  `DENKEEPER_ACOUSTID_API_KEY`, never logged), never Lidarr's
  application key; without one there are no lookups. The form is sent
  plain, not gzipped as Lidarr's (no compression crate; AcoustID
  accepts both). The User-Agent is MusicBrainz's fixed one.
- **Identification by fingerprints (19k3):** Lidarr's `IdentifyRelease`:
  without tag candidates, or with a match not close (release distance
  over 0.15, files or tracks left over, a file over 0.40 from its
  track), the files are fingerprinted and looked up (score over 0.5),
  library releases sharing their recordings become candidates (not
  under an album or release override), the candidates' existing files
  are looked up too, and the best release is picked again; the
  recordings count in each track's distance. Lidarr's
  `allowFingerprinting` decides (never, new files: downloads and manual
  imports, all files: disk scans too), and only with the user's key.
  Divergences: Lidarr's candidate share (`CommonProportion`) divides
  whole numbers, so only releases sharing as many recordings as there
  are files passed; here it is the fraction it was meant to be (over
  0.6). Fingerprints are kept for one identification, not Lidarr's 30
  minutes; a file is looked up once in it. Releases not in the library
  (Lidarr's `AddNewArtists`) still aren't tried. There is no `fpcalc`
  health check, as nothing external is needed. A new index on
  `tracks.foreign_recording_id` (migration 99).
- **The Lidarr import (19l1):** on the Sonarr and Radarr imports'
  reader and plan items, into the music library, by the same rules
  (settings take Lidarr's values, same-named formats and profiles are
  replaced, tags reused, what is here left alone; a re-run adds
  nothing twice). There was no Lidarr database to read: its schema at
  migration 81 (`tests/fixtures/lidarr-schema.sql`) was derived by hand
  from Lidarr's migrations at the reference commit, replaying each
  table's creates, renames, alters and deletes with FluentMigrator's
  SQLite rules as Radarr's real dump shows them; the owner's database
  will check it later, and the reader takes missing columns as
  defaults. Lidarr's delay profiles keep protocol items (its migration
  43): the first is the preferred protocol. Metadata profile lists are
  read as stored (`{"primaryAlbumType": 0, "allowed": true}`, names
  too); Lidarr's validators skip a profile without an allowed primary
  or secondary type or release status, and Lidarr's built-in `None`
  (Denkeeper has its own). Root folders come after the profiles, their
  defaults mapped (a profile that didn't come: the music's first).
  Release profiles have no names: the plan names them by Lidarr's id
  and matches existing ones by terms; one limited to an indexer comes
  disabled for any indexer until the indexers come (19l3).
- **The Lidarr import's library (19l2):** an artist comes unless
  Denkeeper has its MusicBrainz id or its folder. Each is added from
  MusicBrainz in its Lidarr folder with Lidarr's monitoring, new-item
  monitoring, profiles, tags and added date, without add options (no
  "artist added" notice, no search; as Radarr's movies, D176), and is
  refreshed there and then: Lidarr's files point at tracks, so the
  albums and tracks have to exist before the files can come. Then the
  albums MusicBrainz lists for the metadata profile take Lidarr's
  monitoring, any-release flag and monitored release (by MusicBrainz
  id); albums it doesn't list are named in the log, not added by hand
  (a refresh would keep them, D177's 19i10a, but they'd have no
  releases to link). Track files come as Lidarr recorded them (quality,
  revision, sizes, dates, scene name, release group, media info),
  linked to the tracks holding them by MusicBrainz track id; a file
  whose tracks MusicBrainz no longer lists is left to the folder scan
  that the artist's usual queued refresh runs. Files aren't checked on
  disk, as the Radarr import's aren't. MusicBrainz is one request a
  second, so a large library takes a while: an artist is one unit,
  logged as it finishes. Exclusions come by MusicBrainz id.
- **The Lidarr import's providers (19l3):** as the Radarr import's
  (D176): indexers, download clients and connections by name with the
  music's field lists and validators, each linked to another library's
  copy of the same provider as Lidarr's API links it; remote path
  mappings (shared) when the local folder exists; import lists into a
  music root folder with their quality and metadata profiles mapped;
  Lidarr's metadata consumers' settings on the music's of that kind;
  auto tagging rules with tag, quality and metadata profile ids mapped.
  Release profiles now come after the indexers, so one limited to an
  indexer names its copy and stays enabled; only one whose indexer
  didn't come is added disabled. Lidarr's history and blocklist are
  still not imported (counted in the report), as the other imports'.

- Amended by D205: a music import keeps the files it replaces until the
  new ones are in.
- Amended by D206: the Lidarr import queues a new artist's refresh only
  once its files and dates are stored.
- Amended by D213: a new artist's folder is scanned in its first refresh, and the add finishes in one transaction.

## D178. Dry run mode (2026-12-22)
The owner asked for a switch in the settings that restarts Denkeeper
into a mode where Linux Landlock makes writing to disk impossible,
while Denkeeper still shows what it would do, so a newly added library
can be checked before anything happens to it.
- **Chosen on Settings > General** (Dry Run, Save and Restart), kept in
  `host_settings.dry_run`, read at start: saving restarts (D59), and a
  change takes effect then. The database stays writable: adding series,
  movies and artists, editing them and the settings all work, since the
  check is about what happens to files.
- **Two processes.** Landlock can't be lifted, not even by `exec`, so a
  sandboxed server could never restart into a normal one. With the mode
  chosen, the process started connects, migrates, reads the setting and
  becomes a supervisor (`dry_run_supervisor.rs`): from a thread it
  restricts (Landlock is per thread; the supervisor stays free) it
  starts the same program with the same arguments and
  `DENKEEPER_DRY_RUN_SANDBOX` and `DENKEEPER_DRY_RUN_SUPERVISOR` (its
  own process id; the child counts as sandboxed only when that is its
  parent, so a variable left in a unit file means nothing), passes
  SIGTERM and SIGINT on, and exits as the child does. The child restarting exits with 75; the
  supervisor then `exec`s itself, outside the sandbox, and reads the
  setting again. The process id systemd sees stays the supervisor's.
  The command-line imports (`--import-*`) aren't served and don't
  supervise.
- **The sandbox** (`write_sandbox.rs`) handles every write right up to
  Landlock ABI 3 (making, removing, renaming, linking, writing and
  truncating files) everywhere but the log folder (all of them) and the
  Unix socket's folder (making the socket only: the supervisor removes
  a stale one before each child and after it, so nothing else there
  can be deleted), plus writing
  `/dev/null` for child processes. Reading, running programs, device
  ioctls and connecting to Unix sockets (a database may be behind one)
  aren't handled, so they stay allowed. Best effort: an older kernel
  gives partial enforcement, one without Landlock none; the banner and
  System > Dry Run say which, and the mode still holds by Denkeeper's
  own checks.
- **Planned, not done.** While the mode is on, each flow that would
  change a disk keeps a row in `planned_actions` (library, action, what
  it's for, from, to; the same plan found again counts up `times`
  instead of adding a row, by a hash of its parts) and leaves the
  library's records as they were: grabs (nothing reaches a client;
  searches and RSS treat the release as taken for that pass, held
  releases stay held, and a grab asked for by hand answers with a
  conflict saying it was planned), imports
  of finished downloads (the download stays `importPending`, its files
  unrecorded, so it imports once the mode is off) and manual imports
  (each file fails with the reason "Dry run: not done"), renames, folder
  moves (the old path is kept), file deletions (the file and its row
  stay), a deleted series', movie's or artist's folder (the records go,
  the folder stays), removing or marking downloads in their clients (the download stays
  tracked and isn't blocklisted),
  the download folder cleanup, metadata files, audio tags (only files
  whose tags would change), empty folders a scan would make, backups,
  deleting backups and emptying the recycle bin. Restoring a backup and
  changing the config file are refused. Covers under `MediaCover` and
  housekeeping (empty folders, extras of files gone) are skipped
  without a plan.
- **A last check** below the flows: the helpers that place, move,
  recycle, date or delete files refuse (`writes_allowed`,
  `PermissionDenied`) or do nothing in the mode, beside the kernel's
  refusal. The folder-writable checks (health, root folders) read the
  folder's permissions instead of writing a probe.
- **System > Dry Run** (`/system/dryrun`) lists the plans, newest
  first, 50 a page, with Clear; every page carries a banner while the
  mode is on. No API: Sonarr, Radarr and Lidarr have nothing like it.
- Amended by D215: in-place manual imports, a gone artist folder's track rows, a movie list's clean and a due mark-imported are planned, not done.

## D179. The code audit's fixes (2026-12-22)
After dry run mode the owner asked for a code audit: performance, bugs,
security. Each fix is its own commit; what each settles:
- **Scheduled tasks:** a command updates its scheduled task's last run
  only when run for the whole library, as upstream's
  `UpdateScheduledTask` overrides say (refreshes with ids, a single
  import list's sync and manual backups don't).
- **Command leases:** a run's heartbeats and its result count only
  for its own attempt, so a command recovered and claimed again by the
  same worker (after the database was away longer than a lease) can't
  run twice with both runs believed; a run whose heartbeats have failed
  for a whole lease stops.
- **One download poll at a time:** `RefreshMonitoredDownloads` and the
  deprecated `CheckForFinishedDownload` are separate commands, so both
  could poll at once and import one finished download twice; the poll
  now takes a process-wide lock.
- **Upgrades of the same name:** a replaced file the new one would be
  named as goes to the recycle bin before the new one moves in (as
  upstream recycles every replaced file first; the movies' import did
  already); it used to be overwritten. A music file replaced from
  outside the artists' root goes to the bin under its folder's name,
  not its whole path (which made the join leave the bin).
- **Paging arithmetic** saturates: the series queue's `pageSize` of
  `i32::MAX` overflowed (a panic in debug builds, a negative page
  count otherwise), as the movies' and music's queues already did.
- **Sign-in:** argon2 runs at most one per core at once (a flood of
  sign-ins took every blocking thread and gigabytes); an attempt counts
  as a failure from its start until it succeeds, so attempts sent side
  by side can't all pass the lockout; addresses quiet for five minutes
  are forgotten; a return URL with any control character goes to `/`
  (a tab made `/\t/host` into `//host`).
- **Private files:** saving the general settings keeps the config
  file's permissions (it was rewritten with the umask's, often
  world-readable, though it may hold the database password and keys);
  an uploaded backup is written private, as backups are.
- **Compiled patterns are kept:** custom format conditions and release
  profile regex terms are compiled once per process
  (`denkeeper-profiles`' `regex_cache`, starting over past 10,000),
  not on every judge, queue, history or file list.
- **No lists searched per item:** albums' releases, movies'
  alternative titles, the music scan's known files (by path, and their
  de-duplication by id), a root folder's mapped paths and the movie
  cutoff's files are grouped into maps once instead of searched for
  each item (15,000 albums × 100,000 releases was 1.5e9 comparisons).
- **Health reads only removed artists** (`removed_artists`), not every
  artist's statistics; `music_history.track_id` has an index
  (migration 101), as deleting tracks nulls it.

## D180. The audit's leftovers (2026-12-22)
The owner asked for the findings D179 left (listed in PROGRESS.md then)
to be fixed too. Each is its own commit; what each settles:
- **An import is committed only once its file has its name.** The
  record used to be committed before the `.partial~` file was renamed,
  so a failed rename left an import counted with no file in place (and
  the client free to remove its copy). Now the record's transaction
  stays open while the file takes its name (`transfer::take_name`): a
  failed rename rolls it back, removes the temporary file and puts a
  same-named recycled file back, and the file's import fails as any
  other. A move's source goes only after the commit, and failing to
  remove it is a warning, not a failed import. Recycling a same-named
  file now has to succeed before the rename (it was overwritten when
  it didn't). If the commit itself fails after the rename, the file is
  in place unrecorded, which a rescan adopts. Series, movies and music
  alike; the script import commits straight away, as its file is
  already placed.
- **External sign-in only through a trusted proxy.** With the External
  method every request used to count as signed in, so anyone reaching
  the TCP port directly bypassed the proxy that signs in (upstream
  does the same). Now only requests from the Unix socket or a trusted
  proxy (loopback or `trusted_networks`; `ClientInfo::via_trusted_proxy`)
  are; others get the sign-in form, as with Forms.
- **The lockout's buckets.** An IPv6 address counts by its /64 (one
  client usually holds a whole one, so rotating addresses escaped the
  lockout). Attempts without a client address still share one bucket:
  not locking them out would allow unlimited guesses, so instead the
  first one logs a warning that the proxy isn't sending
  `X-Forwarded-For`, which is what puts everyone in that bucket.
- **Sessions are read, not written, per request.** A signed-in request
  deleted every expired session and moved its own expiry; now it reads
  its session, extends it only once it has fallen an hour behind the
  sliding expiry, and `MessagingCleanup` (every 5 minutes) deletes the
  expired ones.
- **Pages that need series' names read only those**
  (`library::series_names`): Wanted > Manual Import's series picker and
  Settings > Tags' series names used to build the whole `/api/v5/series`
  resource for every series.
- **Restores need a `pg_restore` with the `\restrict` fix.** A restore
  pipes `pg_restore`'s script into `psql`; before CVE-2025-8714's fix a
  crafted dump could put psql meta-commands such as `\!` (a shell) in
  that script. Uploading a backup with a dump and applying a staged
  one both refuse a `pg_restore` older than 13.22, 14.19, 15.14, 16.10
  or 17.6 (18 and later have it).
- **Queues read their grabs at once.** Radarr's and Lidarr's queues
  (and the music judge's queue) read each download's newest grab in one
  query (`DISTINCT ON (download_id)`), and the format scores read the
  series' quality profiles in one, instead of a query per row (the
  latter a ten-subquery series read for one column). The shows' queue
  already read each held release's series once.
- **The download poll writes only what changed.** Every poll upserted
  every client item, setting `last_seen`, so 1,000 seeding torrents made
  a new row version each a minute. The upsert now skips a row whose
  client view and state are unchanged (unless it comes back or gets a
  new match), so `last_seen` means when it last changed or reappeared;
  a match equal to the stored one isn't written again (its episode and
  album rows were rewritten each poll for unmatched downloads); the
  stored rows are looked up by download id, and the movie poll reads
  its items' grabs in one query. Each failed, import and blocked step
  still reads the client's rows itself (indexed reads, left as they
  are).
- **Bulk searches load the library-wide parts once.** The missing and
  cutoff unmet searches loaded, per movie or album, every quality
  profile and definition, the formats, delay and release profiles, the
  media settings, the decision settings and the whole library's
  identities (twice for music: the judge's own and the decisions').
  `MovieShared`/`MovieBulk` and `MusicShared`/`MusicBulk` hold those for
  the command; each movie's or artist's own state (files, history,
  blocklist, queue, pending) is still read per item, as upstream does,
  so a search after a grab in the same command sees the grab. A single
  search or decision loads them as before.
- **The movie calendar and Wanted filter in SQL.** The calendar, its
  iCal feed and the missing and cutoff unmet lists (and searches) read
  every movie row and filtered in Rust; `movies_released_between` and
  `movies_by_file` filter by dates, monitoring and having a file in
  SQL, leaving tags, the year and the cutoff to Rust. Sorting and
  paging stay in Rust over the filtered rows (Radarr's sort keys).
- **Allowed hosts for the local-address exemption.** With "Disabled for
  local addresses", a page on another site whose name is made to
  resolve to Denkeeper's LAN address (DNS rebinding) came from a local
  address with a matching `Origin`, so it was let in and could read
  the API key. A local address now skips signing in only when the host
  it asked for (`Host`, or a trusted proxy's `X-Forwarded-Host`) is an
  IP address, `localhost` or a name in `server.allowed_hosts`
  (`DENKEEPER_ALLOWED_HOSTS`); others get the form. A LAN name needs
  listing once.
- **The cross-site check compares ports when it can.** It compared host
  names only, because nginx's `$host` drops the port, so a page of
  another app on the same name and a different port could submit the
  UI's forms with the session (`SameSite=Lax` sends the cookie across
  ports). When the host Denkeeper sees carries a port (a direct
  connection's `Host`, or `X-Forwarded-Host $http_host`, now in the
  nginx example) the `Origin`'s port, explicit or its scheme's default,
  must match; without one, names alone are compared as before, so an
  existing nginx setup keeps working.

- Amended by D181: the rebinding check covers every host a request names,
  forwarded ones included.

## D181. The final audit's fixes (2026-12-22)

A last read over the code, by security, by correctness and data loss and
by performance, after D179 and D180. What it found and what changed:

- **Every host a request names must be allowed.** D180's rebinding check
  read the host Denkeeper keeps, which from a trusted peer (loopback
  included) is the last `X-Forwarded-Host`. A browser forbids scripts to
  set `Host` but not `X-Forwarded-Host`, so a page rebound to
  127.0.0.1:8989 could add `X-Forwarded-Host: localhost` and pass.
  `ClientInfo::named_hosts` keeps `Host` and, from a trusted peer, each
  forwarded host; all of them must pass. External sign-in over TCP now
  needs that too, since a page rebound to loopback reaches the port like
  a local proxy does; through the Unix socket, which only the proxy
  reaches, it doesn't. A TCP proxy on loopback serving External under a
  public name needs that name in `allowed_hosts` (or the socket).
- **No byte slicing of titles.** Upstream's leading-"the" check and
  SABnzbd's `error` prefix and the lookup's `tt` were sliced by bytes
  after a length check, so a title whose third byte falls inside a
  character ("Брат", "Amélie") panicked: searches failed and the bulk
  ones (Missing, Cutoff Unmet) stopped at that item. They use `str::get`.
- **The recycle bin knows every library.** Its validators compared it
  with the shows' root folders and series folders only, though the
  movies' and music's settings save the same bin, and the daily cleanup
  deletes every file in it older than the set days: a bin set to a movie
  root, or above one, would have emptied it. All three libraries' root
  folders and item folders count now, a bin above an item folder is
  refused too, all three root folder adds refuse a folder in the bin
  (upstream's `RecycleBinValidator`), and the cleanup refuses to run on
  a bin that holds a library folder anyway (one saved before).
- **A music import doesn't overwrite what it doesn't replace.** The
  series and movie imports refuse a destination that holds a file they
  don't replace; the music import didn't, so a file not scanned yet was
  overwritten, and an unmapped track file's record made the insert fail
  on `track_files.path`'s uniqueness. It refuses now with "A file already
  exists at", as Lidarr's `DestinationAlreadyExistsException`.
- **A download folder's delete keeps clear of every library.** After an
  import, a download folder goes when no video (series, movies) or no
  audio (music) is left, guarded only by the importing library's own
  folders, so a music scan pointed at or above a movie folder could
  delete it, videos and all (and the reverse). Both checks guard every
  library's root and item folders now.
- **One download's database error is that download's.** An import's
  database error (a constraint, a conflict) went up through the poll and
  failed the whole `RefreshMonitoredDownloads`, so the client's other
  downloads and every later client went unhandled, each minute. Now the
  download shows "Import failed: …" and stays `importPending` to be tried
  at the next poll; a client's poll failing on the database still lets
  the other clients be polled, the command failing at the end.
- **The poll's imports and the rescans wait for disk-access commands.**
  The queue runs one disk-access command at a time (moves, renames,
  manual imports, retags), but the download poll imports, recycles and
  retags without being one, and the rescans drop records of files they
  don't find: beside a `MoveSeries` an import landed in the old folder,
  and a rescan in the middle of a rename dropped the renamed file's
  record. Upstream gives the disk slot to `ProcessMonitoredDownloads`,
  which the poll does here, and splitting the poll would leave the queue
  stale during a long move; instead a disk-access command holds
  `commands::DISK_ACCESS` while it runs, and the poll's import step (only
  it, not the polling) and `RescanSeries` and `RescanMovie` take it too.
  One process, so a lock in memory suffices. (Lidarr's `RescanFolders`
  already has the disk slot.)
- **Tags are written on a copy.** Writing a track's tags rewrote the
  library file in place (as TagLib does for Lidarr): a crash or a full
  disk mid-write left it corrupt, the only copy once a download is moved,
  and after a hardlink import the download client's seeding file, the
  same inode, was rewritten too. The retag now copies the file beside it
  (`.partial~`), scrubs and writes the copy, flushes it and renames it
  over the original, which breaks a hardlink instead of writing through
  it. It costs a copy of each retagged file; the tag writer reads a file's
  kind from its content first, so the temporary name doesn't matter.
- **Import lists' errors leave their URLs out.** reqwest's errors end
  with the request's URL, and the import lists put their keys there
  (Last.fm's `api_key`, Headphones' `apikey`) or are secret addresses
  themselves (Plex's RSS, custom feeds); a timeout logged them. Their HTTP
  errors drop the URL now, as the indexers', TMDB's and the
  connections' already did.
- **A download's symbolic links aren't imported.** Listing a download
  folder followed links to files, so a torrent carrying a link (BEP 47)
  named like an episode would have the import copy or hardlink whatever
  it points at, a config file say, into the library. The automatic
  imports of all three libraries list downloads without links; library
  scans and manual imports, which the user points, still follow them.
- **Renames tell a file by itself, and copies are checked.** A rename
  counted a destination differing only in letter case as the same file
  and renamed over it, which on a case-sensitive filesystem is another
  file; it compares device and inode now, and takes the new name with a
  hard link (falling back to a rename where there are none), which fails
  rather than replace a file appearing meanwhile. An import's copy
  (across filesystems, or with hardlinks off) is flushed and its size
  checked against the source before a move deletes the source, as
  upstream verifies its transfers.
- **Music listings skip Lidarr's folders, not the videos'.** The music
  scans used upstream's video exclusions ("other", "interviews",
  "scenes", "sample"…), so tracks in an "Other" folder were invisible and
  `RescanFolders` dropped their records as missing. They skip Lidarr's
  `ExcludedSubFoldersRegex` folders (extras, @eadir, extrafanart, plex
  versions, dot folders) now.
- **A staged restore waits for dry run mode to end.** A restore staged
  before dry run was turned on was loaded at the restart that turned it
  on, by the unsandboxed supervisor. It waits now, staged, and System >
  Status says so, until a start with dry run off. The step before the
  migrations gets the pool for that (`Database::connect_then`), reading
  the choice as the schema stands.
- **A replaced file is recycled after the commit.** An upgrade of the
  same name recycled the old file before the new one took its name,
  while the import's record was uncommitted: with a recycle bin on
  another filesystem that is a copy of a whole file inside an open
  transaction, and a commit failing afterwards left the old file in the
  bin and no record. Now the old file is set aside by a rename into a
  hidden `.replaced~` folder beside it, recycled after the commit, and
  put back if the rename or the commit fails.
- **A folder move keeps clear of every library's folders.** A series'
  path edit checked only other series' paths, so a move into a movie or
  artist folder merged into it, replacing files of the same name. The
  move itself (`MoveSeries`, `MoveMovie`, `MoveArtist`, whichever page or
  editor queued it) now refuses a destination that is, holds or sits
  inside another item's folder of any library, or is or holds a root
  folder; the path stays the old one and the command says why.
- **`/api/v3/movie` reads no movie twice.** Its movie files' formats
  came from `RecordedMovies::load`, which read each movie with a file
  again, one query each: about 4,000 round trips for a 5,000-movie
  library, on every call from Overseerr and the like, and on the Movies
  page. The list's rows are used as they are (`RecordedMovies::from_rows`),
  and the other callers (history, blocklist, queue, files) load their
  movies in one query (`movies_by_ids`).
- **Lidarr's routes read the artists they show.** The music queue (and
  its status, polled by dashboards), history, blocklist, track files,
  Wanted and calendar with their artists, and a single artist or album
  each read every artist with its statistics (a lateral join over every
  album, release and track) and every artist's next and last albums, to
  use a few. They read only the artists shown now (`artist_views_of`,
  `ArtistContext::load_for`); the calendar's tag filter and feed read
  names and tags only (`artist_briefs`). The artist list itself still
  reads them all, as it shows them all.
- **Gone downloads are forgotten after 30 days, and the poll reads what
  it works on.** `tracked_downloads` rows were only ever marked gone, and
  each minute's poll read every row of each client, gone ones and their
  match subqueries included, five times (the poll, failed handling,
  imports, blocked notices, removals), filtering in Rust. The poll reads
  the rows still in the client and gone ones the client has again
  (`tracked_downloads_for_poll`); the steps after it read their state's
  rows (`tracked_downloads_in_state`), on a partial index of the rows not
  gone (migration 102). `MessagingCleanup` deletes rows gone for 30 days:
  a download coming back after that is tracked anew, as upstream, which
  forgets them at once.
- **Health reads less.** Radarr's health check read every movie's whole
  row (overviews, images, genres) to find the ones TMDB removed, on each
  `GET /api/v3/health` and every five minutes; it reads those only
  (`removed_movies`), as the music's already did. Whether `pg_dump`
  runs is asked at most every five minutes, not on each health report
  (three times per `CheckHealth`).
- **The music lists look for covers off the runtime.** `GET
  /api/v1/artist` and `/api/v1/album` checked each image's local copy
  (`fs::metadata`) on a runtime thread, a few thousand calls for a large
  library; they do it in `spawn_blocking` now, as the series and movie
  lists already did.
- **The movie and music polls match a title only when it counts.** Each
  minute's poll parsed every item's title and matched it against the
  library (every movie's identity, every artist's), and the music poll
  read each item's grabs with its own query. A title is matched now only
  for a new match (a new item, a changed title, no movie or artist yet,
  not grabbed) or a finished download whose state the checks decide,
  which are the only places the result is read; the music poll reads
  every item's grabs in one query (`music_grabs_of_downloads`).
- **Music release decisions do less per title.** Lidarr's inexact
  artist scoring cleaned every alias of every artist (a regex pass each)
  for each release title scored, which over an RSS feed of a hundred
  releases and a library with a thousand artists ran to hundreds of
  thousands of passes; the cleaned names are kept with each identity
  (`MusicArtistIdentity::new`, `clean_names`). A search's pattern of the
  artist and searched albums was compiled again for every release; it is
  compiled once per search (`AlbumSearchPattern`, `Searched`). The loop
  stays on the runtime: what remains per title is the parse and the
  fuzzy match, short enough not to need a blocking thread.
- **One silent connection doesn't hold up the others.** The outbox loop
  sent its up to 20 claimed deliveries one after another, each waiting
  up to the connection's timeout (100 s): a Discord or webhook endpoint
  that stopped answering delayed every other connection's messages by
  minutes. Each connection's deliveries still go in their order, and
  connections are sent to side by side (a `JoinSet` per tick).
- **Small costs that grew with time.** The blocked-download notices read
  each blocked download's grab and opened a transaction every minute
  even after announcing it; they read only those not announced yet
  (`blocked_downloads_to_announce`). qBittorrent's seeding-time cache
  (old versions only) kept every torrent hash ever seen; entries go
  after a day. Torrent downloads and connection sends built a new HTTP
  client (TLS setup included) each time; each shares one, without idle
  connections (a static client outlives the tests' runtimes). The
  collections list scanned every part for each collection; parts are
  grouped by collection first. Not changed: a poll writes each changed
  item with its own statement, in one transaction; batching those
  would rewrite `apply_poll` for little gain on a local database.
- **Activity > Cleanup knows every library's downloads.** It read only
  the shows' download clients and their tracked downloads, so a movie or
  music download was either missing or, when a client's copies shared a
  category, listed as "Not grabbed by Denkeeper" and offered for removal
  while its files still served the library. It reads every library's
  clients now; a download listed by several copies of one linked client
  is listed once, with the outcome of the copy that tracked it, and a
  leftover in a shared folder once. "Still in the library" counts
  episode, movie and track files: music imports record the track file
  each download file became (`download_files.track_file_id`, migration
  103, filled for earlier imports from their history, except files
  renamed since), and the hardlink check reads movie and track files'
  paths too. Its reason reads "Removed from the library" for any of the
  three.
- **Settings > Music sets audio tag writing.** The retag preview said
  "Turn it on in Settings > Music", but no page offered Lidarr's
  metadata provider choices: writing tags was set only through
  `PUT /api/v1/config/metadataprovider`. Settings > Music has Lidarr's
  "Write Metadata to Audio Files" section now (Tag Audio Files with
  Metadata, Embed Cover Art, Scrub Existing Tags), saved through that
  route with the metadata source left as it is.
- **The guides.** `docs/install.md` (requirements, building, the
  database, the service, nginx, first start, upgrading, backups) and
  `docs/usage.md` (the three libraries, importing from Sonarr, Radarr
  and Lidarr, dry run mode, the pages, sign-in, the other programs'
  APIs, troubleshooting) are for people running Denkeeper, linked from
  the README; the developer documents stay as they are. They say only
  what the code does now: a behaviour change updates them in the same
  commit.

- Amended by D182: a refresh's scans and tag writes take the disk lock
  too.

- Amended by D208: a staged restore waits when the dry run setting can't be read, except on a schema from before dry run mode.

## D182. The by-library audit's fixes (2026-12-22)

One more read after D181, split by library: the shows, the movies, the
music and what they share, each by correctness, data loss, security and
performance. What it found and what changed:

- **A torrent file is read without recursion and within a size.** The
  bencode walker that finds a torrent's info hash and file names called
  itself once per nested list or dictionary. A torrent is remote input,
  and one nested some tens of thousands deep would overflow a runtime
  thread's stack, which aborts the whole process, again at each RSS sync
  that approved it. It walks in a loop with a count of what is open now,
  and a torrent download over 64 MiB is refused (real ones are far
  smaller: a piece is 20 bytes of hash).
- **Recycling doesn't depend on setting the file's time.** A recycled
  file was given the current modification time, so the cleanup counts
  from then; only a file's owner may set that, and with the guide's
  shared group a library file is often the download client's. The move
  had already happened, so the delete answered 500 and kept the file's
  row, an upgrade logged its replaced file as not deleted, and the next
  cleanup deleted the file by its old time. Setting the time is now
  only tried, and the cleanup counts from the latest of the file's
  modification and change times and its folders' change times in the
  bin (a move into the bin sets the change time; a folder recycled whole
  changes only the folder's).
- **System > Backup's restore is refused in dry run mode.** D178
  refuses a restore, and the API's routes and the page's upload did, but
  the page's Restore of a listed backup staged it: without Landlock it
  would put the config file back and stage the dump. It answers with
  the dry run message now, as the others.
- **An import script doesn't get Denkeeper's settings.** The script ran
  with Denkeeper's whole environment, which the install guide fills with
  the database's connection string and the API keys; anything the script
  ran got them too. The `DENKEEPER_*` variables, the names from before
  the rename, `DATABASE_URL` and PostgreSQL's `PG*` variables are
  removed from its environment; it gets the rest and the `Sonarr_*`
  variables, as upstream's.
- **A missing episode search is of monitored episodes unless asked.**
  `MissingEpisodeSearch` read an absent `monitored` as false, though
  upstream's command defaults to true. The search after an add sends
  none, so adding a series with "search for missing episodes" searched
  and grabbed the aired episodes its monitoring had left out, and never
  the ones it monitored; an API client's search without the field did
  the same. Absent means monitored now.
- **A refresh monitors what it adds as the series says.** New seasons
  and episodes came in monitored whatever the series' "monitor new
  items" and the season's flag, so an unmonitored specials season or old
  season gained monitored episodes, and a series set to monitor nothing
  new got whole seasons to search. A refresh now follows upstream's
  `UpdateSeasons` (a new season is monitored when new items are, season
  0 never) and `GetMonitoredStatus` (a new episode as its season of the
  display ordering, an episode 0 outside season 1 never). Seasons and
  episodes already there keep their flags, and a series whose add
  choices are still pending gets them from the add, as before.
- **A movie folder's second video file doesn't take the movie's place
  unless it is better.** A scan recorded any approved video file it
  didn't know as the movie's, replacing the record of the one still
  there without history. With two copies of equal quality the record
  changed at every scan, its extras following. A file still on disk now
  stays the movie's unless a found one has a better quality (by the
  profile, then the revision); that one replaces the record with
  Radarr's `ManualOverride` history and the old file stays on disk.
  `RescanMovie` over every movie goes on past one movie's error and
  names the failures at the end, as the refreshes do.
- **A refresh's scans and tag writes take the disk lock.** D181's lock
  kept the imports and `RescanSeries`/`RescanMovie` apart from moves and
  renames, but `RefreshSeries` and `RefreshMovie` scan each series or
  movie they refresh (by "rescan after refresh", always by default) and
  aren't disk commands: a scan beside a move mid-copy forgot the file it
  couldn't see at its recorded place, with its history, and could
  unmonitor the movie. `RefreshArtist` and `RefreshAlbum` rewrite track
  tags under "sync", which could meet an import of the same name. Each
  scan and each tag sync now holds the lock for its own series, movie,
  artist or album, not for the whole refresh. The retag's copy is named
  `.retag.partial~`, apart from an import's `.partial~`.
- **Calendar dates stay inside chrono's.** The three iCal feeds added
  `pastDays` and `futureDays` to today with chrono's operators, which
  panic past its last dates: `futureDays=999999999` dropped the
  connection instead of answering. They answer 400 now. Calendar's
  `date` is read in years 1 to 9999 (others are ignored), since a view
  around chrono's last day panicked the same way.
- **Library scans walk linked folders.** A scan followed links to files
  but not links to folders, which it read as neither, so an artist
  folder linked into a music root from another disk was left out and
  the daily `RescanFolders` forgot every track file in it, with history,
  and set its albums searching. One link pointing nowhere failed the
  whole listing, so the root was skipped as empty. A library scan now
  walks a linked folder (once, by device and inode, so a link back up
  the tree doesn't loop) and passes a dangling link over. Download
  folders still leave every link out (D181).
- **The music import's quality order is total.** Approved files were
  ranked by quality when two had the same artist and by size alone
  when they didn't, which isn't an order across artists: Rust's sort may
  panic on such a comparison, and a `RescanFolders` passes every
  artist's files to one import, so it could fail before recording
  anything, again each day. Files are ranked by artist first now, then
  quality and size, as Lidarr groups them by artist.
- **A rescan keeps an album's other files' media info.** When a scan
  matched new files to an album, the album's files already recorded
  came back in the match and were recorded again with empty media info
  (no format, 0 kbps), so their `mediaInfo` went blank and the naming's
  audio tokens with it, and a rename preview proposed renaming correct
  files. They keep the media info their rows hold now, which their tags
  gave, as Lidarr's `ToLocalTrack` reads it from the tags again.
- **Three music paths read only the artists they use.** Deleting track
  files, `DownloadedAlbumsScan`'s check that a folder isn't an artist's
  and the cover cleanup after a refresh each read every artist with
  their statistics, which D181 took out of the Lidarr routes. They read
  the files' artists, the artists' paths and the artists' ids now.

## D183. A UX pass over the web UI (2026-12-23)

The common workflows walked through in a browser, at phone (390 px),
tablet (820 px) and desktop (1440 px) widths, on a copy of the owner's
library with movies from the Radarr database and a few made-up artists,
run without network access. What it found and what changed:

- **Toolbars wrap instead of running off the screen.** A toolbar was
  one row that never wrapped, and its buttons broke their labels over
  two lines, so on a phone most pages scrolled sideways and their last
  actions (Edit, Delete, the iCal feeds) were off the screen. Toolbars
  wrap now and labels stay on one line; season headers wrap too, and a
  season's size no longer sits above the line. The series index's
  totals, System > Status's details, the log files table and the
  Discover filters fit a phone as well: no page scrolls sideways at any
  of the three widths.
- **Menus fit a phone's screen.** A toolbar menu opens right-aligned to
  its button and 300 px wide, so a button on the left of a wrapped row
  opened its menu partly off the screen (View, Filter, Search All). On a
  phone a menu spans the screen under its button.
- **The calendar's three iCal feed buttons are one menu**, so its
  toolbar fits one row on a desktop.
- **The Movies list shows each movie's file.** Its Status column showed
  the release status, Released for nearly all, and nothing said which
  movies were downloaded. It shows Downloaded, Missing, Unmonitored, or
  the release status (Not Available when released but short of the
  minimum availability), coloured as the episodes are, with a Size
  column.
- **The music pages can search.** The artist page had no search and
  the album page no actions at all, so a search meant the Wanted lists.
  The artist page has Search Monitored (`ArtistSearch`) and the album
  page Search (`AlbumSearch`), as Lidarr's pages do.
- **Empty answers say why.** Interactive search with no indexer that
  has Interactive Search on said "No results found."; it says there is
  none and links Settings > Indexers. Manual import of a folder that
  doesn't exist said "No video files found"; it says the folder isn't
  there, as Denkeeper sees paths. A bare add link with no implementation
  (`/settings/indexers/new`) showed a plain-text error and goes back to
  the list now.
- **Smaller fixes.** The Add Indexer, Download Client and Connection
  cards read "Newznab" over "for Movies", "for Music", each a card of
  its own, as if they were three choices of which only the first was
  named; one card per implementation says "Add for Shows · Movies ·
  Music". The movie and music settings' links to their profiles,
  naming and lists sat in a section heading at the bottom of the page;
  they are the page's toolbar. The music list's album dates broke over
  two lines at their hyphens, quality profile cutoffs over two lines,
  and an artist's album groups read "Album 3" with the count unstyled.
  The Add New pages' hint was centred under a search box on the left.

Found and left: a series or movie with no local poster shows the
browser's broken image while its cover can't be fetched (here, without
network); the album page has no interactive search, track files or
manual import, which Lidarr's has; a reload of a page reached by a POST
(select mode) shows the browser's 405 page.

## D184. The feature program after the UX pass (2026-12-23)

Three research agents read what Sonarr's, Radarr's and Lidarr's users ask
for most (GitHub issues by votes, Sonarr's forums, Reddit through search
summaries); the list, with links, is `docs/feature-research.md`. The
owner chose the order: the D183 pass's own gaps first; then several
versions of one item; stalled downloads; removing a deleted movie's
download through the path Activity > Cleanup uses; custom filters with
OR (and dismissing health warnings); the small wins listed there; and
last single-file albums with a cue sheet.

The owner's choices for the two large ones:

- **Versions: series and movies, in the item's own folder.** An extra
  version of a series or movie (a second quality profile, say 2160p
  beside 1080p) keeps its files in the same folder as the main one,
  with the version's name in the file name, the way Plex and Jellyfin
  group a movie's versions. The Sonarr and Radarr APIs show only the
  main version, so Overseerr, Bazarr and the other clients see what
  they see today; extra versions are managed in Denkeeper's own pages.
  Music is left out: Lidarr's request (#729) is for two editions of an
  album, which is something else.
- **Cue sheets: split on import.** A single-file album with a cue sheet
  is decoded and written as one FLAC per track, losslessly and in pure
  Rust, then tagged and named like any import; a single file that
  players and media servers can't split isn't kept as the track files.

## D185. The UX pass's gaps closed (2026-12-23)

The gaps D183 left, built first in D184's order:

- **The album page** lists each track's state (its file's quality, or
  Missing) and the album's track files with a delete per file
  (`DELETE /api/v1/trackfile/{id}`, refused when the file is another
  album's; the API's guard against an empty root folder still applies).
  Interactive Search reads `GET /api/v1/release?albumId=` on the same
  page the series and movies use, Lidarr's release resource having
  Radarr's flat shape. Manual Import opens on the artist's folder from
  the album and artist pages.
- **The Movies list** sorts by its columns and Radarr's other keys (date
  added), filters by Radarr's index filters (monitored, unmonitored,
  missing, downloaded, not available), and has select mode as the
  series index does: Edit, Set Tags and Delete go through Radarr's
  `/api/v3/movie/editor`; Search queues `MoviesSearch` at once, since
  it has no options. The movies' custom filters stay for the OR step
  (D184), which reworks the filter builder for both lists.
- **Posters that fail to load** show a plain panel instead of the
  browser's broken-image icon. The CSP forbids inline `onerror`, and a
  server-side check would cost a disk read per poster on every list, so
  the stylesheet draws an image's `::after`, which browsers render only
  for an image that failed.
- **Reloading a select-mode page**, which was reached by a POST, now
  redirects to the list in select mode rather than answering 405.

## D186. Versions: their own tables beside the main ones (2026-12-23)

An extra version of a movie is a `movie_versions` row (name, quality
profile, monitored) and its file a `movie_version_files` row, a table
beside `movie_files` rather than a version column on it. The owner
chose that the Sonarr and Radarr APIs show only the main version
(D184): with separate tables every existing read of `movie_files`, and
everything built on them (the API, the judge, health, statistics,
cleanup), stays the main version's by construction, where a column
would need a filter in each of them and one missed filter would leak a
version's file into Overseerr or Bazarr. The cost is a handful of
duplicated queries for the version files.

- **Names.** A version's name goes into file names, so it is 1 to 32
  letters, digits, spaces and `+ - . _ ( )`, not starting or ending
  with a space, unique per movie ignoring case. The file is the main
  file's name by the naming settings with ` - {name}` before the
  extension (Plex's and Jellyfin's convention for versions).
- **Scans.** The movie's own scan leaves alone files recorded as a
  version's and files whose name ends with ` - {name}` of one of its
  versions, so a version's file never becomes the main one.
- **Downloads and history** (20b) are linked to their version by two
  small tables, `tracked_download_versions` and `movie_history_versions`,
  rather than a column on rows that dozens of queries read: a row
  without a link is the main version's. The judge tells them apart: a
  version's judge reads only its own downloads and history, the main's
  leave the versions' out (`movie_history_of` is the main's). The
  Radarr queue and the paged history still list a version's downloads
  and events under the movie, since they are real activity a client
  watching the queue should see. Removing a version removes its
  history with it, so none of it reads as the main version's
  afterwards; its finished downloads stay, unlinked (deleted, the next
  poll would find one still in the client as a new download and import
  it into the main version), and it is refused while one is in the
  queue. Its file goes to the recycle bin first: left behind, a file
  named for a version that no longer exists could be taken as the main
  one. The blocklist is shared: a bad release is
  bad for every version. Held releases stay the main version's (see
  automatic searches below).
- **Importing for a version** (20c1): a download linked to a version
  is judged by the version's judge and placed as the main file would
  be, its name ending with the version's, recording a
  `movie_version_files` row and linked history; an upgrade replaces
  only the version's own file. Extras and metadata files (NFOs,
  images) stay the main file's: a version's file gets neither, and a
  version's file deleted (by hand or missing from disk) doesn't
  unmonitor the movie.
- **Scans, renames and failures** (20c2): a scan judges a file named
  for a version by the version's judge and records it as the version's
  file when the version has none on disk or it is better (no history,
  as Radarr's found files); a rename of every file names a version's
  file as the main file would be named, with the version's ending,
  while the Radarr API's rename previews stay the main file's. A failed
  grab of a version is blocklisted for the movie, its history linked
  to the version, and the version's own search follows
  (`MovieVersionsSearch`), never the main one's.
- **Automatic searches** (20d): a movie's search (`MoviesSearch`, the
  missing and cutoff unmet searches) and the RSS sync judge the
  releases they found again for each monitored version of the movie,
  by its judge, and grab the best approved one for it: one indexer
  search per movie, not one per version. A release grabbed in the same
  run, for the movie or another version, isn't grabbed again. The
  missing and cutoff unmet searches also take a monitored movie whose
  main file is fine but a monitored version is missing or below its
  cutoff, searching it for its versions only. `MovieVersionsSearch`
  (Denkeeper's own command, `versionIds`) searches versions on their
  own: the version page's Search button, a failed version download's
  redownload. Releases a delay holds back are not kept as pending for
  a version: Radarr's pending table is per movie, and the next search
  or sync judges them again, which a delay then lets through.
- **Searching for a version** runs in the UI's handler (the API has no
  versions), with the API's release cache shared through the UI's API
  client so the grab finds what the search found.
- **Deleting a version** is refused while it has a download in the
  queue; its file is deleted (to the recycle bin) when asked.
- **Series versions** (20e) follow the movies': `series_versions`
  beside the series, `episode_version_files` with their own coverage
  (`episode_version_file_coverage`, per version, the same whole-or-parts
  rule) beside `episode_files`, so the trigger-kept copies on episodes
  and seasons and every API read stay the main version's. A refresh
  keeps an episode a version's file holds, as it keeps the main's.
  Downloads are linked through `tracked_download_series_versions`;
  history through `history_series_versions`, which has no key to
  `history` because archived rows keep their ids and their links. A
  version's file deleted (by hand or missing from disk) records
  linked history but doesn't unmonitor episodes or tell connections:
  they follow the main files. Removing a version recycles its files.
  A version's judge (20e2) reads the version's profile, its files in
  place of the main ones, its linked downloads and history, and no
  pending releases; its episodes count as monitored only while the
  version is. The main judge now leaves version-linked downloads and
  history out. A version's interactive search (by season or episode)
  runs in the UI's handler, its results kept in the API's release
  cache for the grab, as the movies' does.
  A version's download (20e3) is imported by the version's judge into
  its own files, named as the main ones with its ending, replacing only
  the version's; no extras, metadata files, import script or
  connection notices (they follow the main files), and its
  `download_files` rows name no episode file. Manual import stays the
  main version's.
  Scans (20e4) add a file named for a version as the version's when
  its episodes are free there, as they add the main's (unjudged, as
  upstream's scans); renaming a whole series renames version files
  with the main format and the version's ending, with linked history;
  a failed grab of a version is linked to it and searches nothing for
  the main version.
  Automatic searches (20e5): an episode, season or series search, and
  the missing and cutoff unmet searches through it, judge what they
  found again for each monitored version and grab the best for it;
  the search memos answer the versions' queries, so no indexer is
  asked twice. Anime season searches stay the main version's. RSS
  sync does the same with the feeds' releases. `SeriesVersionsSearch`
  (`versionIds`, `seasonNumber` or `episodeIds`) searches versions on
  their own: the version row's Search, and a failed version
  download's redownload. As with movies, a release grabbed in the run
  isn't grabbed again for a version, and delayed releases aren't held
  for one. The missing and cutoff unmet searches don't go looking for
  episodes only a version misses: the version's Search and RSS do.
- **Music** has no versions (D184).

- Amended by D205: a version import's `download_files` rows link its
  version file.
- Amended by D213: TV Manual Import leaves versions' files alone, and the UI can import into a chosen version.

## D187. Stalled downloads failed as failed ones (2026-12-23)

Step 21a, the owner's second feature (D184; Sonarr #958, Radarr #5407,
and the Decluttarr, Cleanuparr and Swaparr tools that exist only for
it). Settings > Download Clients > Options has **Fail Stalled Downloads
After** (minutes, 0 to 10,080; 0, the default, leaves them alone).

- **When a download moved** is `tracked_downloads.progress_at`, set by
  a trigger whenever `remaining_size` or `client_status` changes. The
  poll already writes only what changed (D180), so a poll with the same
  values leaves the time alone; a trigger keeps that rule in one place
  for all three libraries' polls rather than in each.
- **Stalled** is: grabbed by Denkeeper (a `grabbed` row in any
  library's history), still `downloading` by our state, the client
  saying downloading or warning, something left, and no movement for
  the set minutes. Queued and paused downloads don't count, and their
  change back to downloading restarts the clock, so a long client
  queue doesn't fail anything. Transmission reports a stopped torrent
  with data left as downloading, as upstream reads it; it is failed
  once stopped for that long.
- **Failing** marks them `failedPending` with the message "Download
  stalled: no progress for N minutes" and runs the library's own
  failed download handling right after the poll, so blocklisting,
  history, removal from the client and the redownload search (by the
  Redownload Failed settings; a version's search for a version, D186)
  are exactly a client-reported failure's. No new path to keep in step.
- **One setting for every library**, in `download_client_config`
  beside the other failed download options; it isn't in Sonarr's
  `/api/v5/settings/downloadclient` resource (the page reads and saves
  it beside it), so clients of the API see upstream's shape.
- **Not done**: per-client or per-indexer thresholds, a minimum speed
  rather than no progress, and torrents with no peers that never
  started (they count once the client says downloading). Asked for in
  the trackers, left until someone needs them.

## D188. A deleted item's downloads removed as Cleanup removes them (2026-12-23)

Step 21b, the owner's third feature (D184; Radarr #3918): "removing
the download when the movie is deleted. It can just trigger the same
path that cleanup does."

- **When**: deleting a series, movie or artist from anywhere (the
  pages, the three APIs and their editors, the movie lists' clean
  library) reads its
  downloads still in a client (`tracked_downloads` with its id, not
  gone) inside the delete's transaction, before the delete clears the
  link, and queues `RemoveDeletedDownloads` with their client ids in
  that transaction. A restart in between keeps the command; a delete
  that rolls back takes it with it. The artist's delete commits in its
  own transaction, so its command is queued just before; the removal
  only counts downloads whose item is gone, so a failed artist delete
  removes nothing.
- **How**: the command builds Activity > Cleanup's list with those
  downloads counted as "Removed from the library" whatever their state
  (downloading, waiting for an import or blocked too: nothing of the
  deleted item needs them), then removes the ones on it through the
  cleanup's own removal: the client deletes them with their data, dry
  run plans instead, and one with a file still hardlinked into the
  library stays. Downloads it doesn't list (another item's, unknown
  ones) are never touched.
- **Setting**: Settings > Download Clients > Options > Remove Downloads
  of Deleted Items, on by default as the owner asked for the behaviour;
  off keeps seeding them (private trackers' seeding rules), and they
  stay on Activity > Cleanup's list as before. Like D187's setting it
  sits beside Sonarr's resource, not in it.
- **All three libraries**: the owner named movies; the path is the
  same for series and artists, so they share it.
- Amended by D212: only Denkeeper's grabs go with their item, not downloads the poll only matched.
- Amended by D216: downloads Denkeeper reflinked into the library are kept by Cleanup as hardlinked ones are.

## D189. OR in custom filters: groups of rows (2026-12-23)

Step 21c1 (D184; Sonarr #4987, #5044, Radarr #9365). Upstream's custom
filter is a list of rows that must all match. Denkeeper's builder
joins each row to the one before with "and" or "or"; "or" starts a new
group, and an item matches when every row of any one group does, so
"A and B or C" is (A and B) or C, as people read it.

- **Stored** as an optional `group` number on each row of the
  `filters` list (`/api/v5/customfilter` keeps rows as given). Only
  rows after an "or" carry one, so a filter without OR keeps upstream's
  exact shape, and every filter saved before reads as one group.
- **Why groups and not a filter-wide "match any"**: "any" alone can't
  say "(monitored and continuing) or tagged anime", the shape the
  requests describe; nested brackets would need a tree editor the
  server-rendered form can't offer simply. One level of grouping is
  disjunctive normal form, which expresses any condition.
- Sonarr's own frontend, if pointed at these filters, ignores `group`
  and ANDs every row; Denkeeper doesn't serve that frontend.
- **The Movies list** (21c2; D185 left its custom filters for this
  step) gets the same builder at `/movies/filters`, with Radarr's
  `movieIndex` fields and `filterPredicates` (ratings from TMDb, IMDb,
  Rotten Tomatoes and Trakt, collection, release dates, keywords and
  the rest), stored as Radarr's `movieIndex` type through
  `/api/v3/customfilter`; the series' and the movies' lists each show
  only their own. One builder serves both, by a scope (type, fields,
  API, list). Left out: `movieFileQualities` (the movie resource's
  statistics don't carry it here) and `popularity`. Radarr's
  `qualityCutoffNotMet` ignores the value it is given (true and false
  keep the same movies); here it is compared.

## D190. Health issues dismissed or snoozed (2026-12-23)

Step 21c3 (D184; Radarr #7570, #11387). System > Status now lists every
library's health issues (it showed the series' only), each with a Hide
button: snooze a day, snooze a week, or dismiss. Hidden ones are listed
below, folded, with Restore.

- **Kept** in `health_dismissals` by library, check (`source`) and
  exact message, with an optional `until`. A changed message is a new
  issue and shows again (a dismissed "Indexers unavailable: A" doesn't
  hide "Indexers unavailable: A, B"). Dismissals outlive the issue, so
  one that comes and goes stays hidden, which is what the requests
  describe; a run-out snooze is deleted when the dismissals are next
  read.
- **Hidden everywhere it's shown**: `visible_health` filters the
  report for the three APIs' `/health` (dashboards such as Homepage
  count them) and the Status page. The full report still feeds the
  checks' own logic.
- **Announcements**: `CheckHealth` still records every issue, but
  queues no started or resolved notice for a check with a hidden issue
  (matched by source, as announcements are kept per source), so hiding
  isn't announced as resolved and a hidden issue's return isn't
  announced either. Restoring it makes the check loud again; an issue
  already recorded isn't announced a second time, as upstream.
- Denkeeper's own; no upstream API has it, so it lives on the page
  rather than in an API resource.

## D191. The small wins (2026-12-23)

Step 21d: the small requests D184 picked from `docs/feature-research.md`,
one commit each, recorded here as they land.

- **RSS sync up to once a day** (21d1; Sonarr forums 5900, 40433).
  Upstream's validator and Denkeeper's table stopped at 120 minutes;
  both now allow 10 to 1,440. Upstream's reason for the cap stands as
  the setting's help: past two hours a busy indexer's feed can roll
  past releases between syncs (searches still find them), which is the
  user's trade to make on a quiet library or a rate-limited indexer.
- **Hardlinks Only** (21d2; Sonarr #6260). With Use Hardlinks instead
  of Copy on, a torrent's file that can't be hardlinked (the library on
  another filesystem) is copied; on a nearly full disk that copy is the
  problem. Settings > Media Management > Options > Hardlinks Only makes
  it `Mode::Hardlink`: the hardlink or a failed import that says why,
  never a copy. Usenet downloads still move and an explicit Copy in
  manual import still copies. Kept as `hardlinksOnly` in the media
  management JSON beside upstream's options (as Radarr's and Lidarr's
  own are, D171), out of Sonarr's resource; read where each import
  chooses its mode rather than through a process-wide flag, which
  parallel imports and tests would share. An import script sees
  `HardLink` as the transfer mode, Sonarr's name for it.
- **Unsaved forms** (21d3; Sonarr #6102). The page script marks an
  edit form (a POST form with a Save bar, `.form-actions`) changed on
  any input, and the browser asks before the page is left while one
  is; submitting clears it. Keyed to the Save bar so menus, filters and
  one-button forms never ask. Checked by the served script's content
  and a syntax check, not in a browser.
- **Pause tasks, cancel the queued ones** (21d4; Sonarr #1194's panic
  button). System > Tasks has Pause Tasks (Resume Tasks while paused)
  and Cancel Queued (N). Paused is a row in `command_queue_state`,
  read by `claim` inside its lock, so it holds across restarts and for
  every worker: nothing starts, scheduled or manual, and new commands
  wait queued (pushes still de-duplicate by name). Running commands
  finish: stopping one mid-import could leave files half-moved, and
  upstream's cancel only takes queued ones too. Cancel Queued cancels
  every queued command at once. While paused, every library's health
  report carries `TasksPausedCheck`, so a forgotten pause shows on
  Status and to dashboards; `CheckHealth` itself is paused, so it isn't
  announced. Page-only, as no upstream API has it.
- **System > Recycle Bin** (21d5; Sonarr #1984). Lists the bin's files,
  most recently recycled first (500 shown, all counted), with Restore,
  Delete and Empty Recycle Bin. The bin keeps a file under its item
  folder's name and its folders below it (upstream's subfolder), so
  Restore puts it back under the one series, movie or artist whose
  folder has that name, then queues that item's rescan (RescanSeries,
  RescanMovie, RescanFolders) to take it into the library. No restore
  when no item or several have the name (a deleted item's folder, or
  a movie and a series both named "Twins"), or a file is already
  there: no record of where each file came from is kept, so the page
  doesn't guess. Paths posted are plain names below the bin (no `..`,
  no root) and must be regular files. Delete and Empty refuse a bin
  that holds a library folder, as the daily cleanup does (D181);
  restores take the disk lock beside rescans and imports; in dry run
  mode all three are kept as planned actions.
- **Indexer custom format condition** (21d6; Radarr #6697). A new
  `IndexerSpecification` ("Indexer"), last in the series' and movies'
  `schema`, matches a regular expression (case insensitive) against
  the indexer's name. Not music: Lidarr's users haven't asked, and its
  schema stays Lidarr's. A file must score as the release it came from,
  or every release from that indexer would look like an upgrade of it
  (the loop of Sonarr #5598), so `episode_files`, `movie_files` and
  their versions' tables keep the grab's indexer (migration 112),
  written at import from the tracked download or the grab's history;
  history, queue and blocklist rows score with the indexer they
  recorded. Files from disk scans, other programs' imports and older
  imports have none and never match: a format that scores an indexer
  positively makes those look worse, which the help text can't fully
  explain, so it says what the condition reads. Matching by name, not
  id: the linked copies of one indexer (D129) share a name, not an id,
  and a renamed indexer is the user's to follow in the format.
- **Blocklist from search results** (21d7; Radarr #5911). A series' or
  movie's Interactive Search lists a Blocklist button beside Grab: the
  release, from the 30-minute search cache, goes on the item's
  blocklist (for the episodes it holds, for a series) with the message
  "Blocklisted from search results", so no search or RSS sync takes it
  again; Activity > Blocklist removes it. Written by the page, not an
  API route: neither upstream API has one, and the blocklist rows are
  the ones a failed download writes. Extra versions' and albums'
  searches don't offer it; the blocklist is the item's, shared by its
  versions.
- **Mass rename previewed** (21d8; Radarr #5566). The Movies list's
  select mode gains Rename Files (it had none), queuing `RenameMovie`
  for the checked movies; on it and on the Series list's Rename Files,
  the confirmation now lists every file that would change, its name
  now and after, from the rename preview API (`/api/v3/rename`,
  `/api/v5/rename`), or says there is nothing to rename. One preview
  request per item, as the API takes one id at a time; selections are
  a page's worth.
- **A movie's title chosen** (21d9; Radarr #1447). Its edit page offers
  TMDB's title, its original title and its alternative titles; the one
  chosen becomes `title` (migration 113: `title_choice`, and
  `tmdb_title` keeping TMDB's meanwhile), so the pages, file names and
  both APIs show it, and refreshes write TMDB's changes to `tmdb_title`
  only. Clean and sort titles stay TMDB's, so release matching and the
  list's order don't move; searches send TMDB's title as well as the
  chosen one. Only titles the movie already has can be chosen (a free
  title would be one more thing matching doesn't know).
- **Artist aliases searched** (21d10; Lidarr #3481, #804). An album or
  artist search adds a last tier of text searches by the artist's
  MusicBrainz aliases, run only when the name's own searches found
  nothing on that indexer: three aliases at most (MusicBrainz lists
  sort names and misspellings too, and each is a request), skipping
  any that cleans to the name or an earlier alias. A result under an
  alias maps to the searched artist: Lidarr's `Map` takes the searched
  artist only when the names clean alike; Denkeeper also when an alias
  does, since aliases are what these searches asked for.
- **Albums monitored by release type** (21d11; Lidarr #5409). Each
  release-type group on the artist's page (Album, EP, Single, ...) has
  Monitor All and Unmonitor All, sending that group's album ids to
  `PUT /api/v1/album/monitor` at once. The group is the one the page
  lists the album under (its primary type, unknown types as Other).
- **MusicBrainz links in Add New** (21d12; Lidarr #5689). A lookup
  term holding `musicbrainz.org/artist/<id>` or
  `musicbrainz.org/release-group/<id>` (any scheme or subdomain, with
  more path or a query after it) reads as that id, as `mbid:` does, in
  Add New and the `lookup` and `search` routes. Another MusicBrainz
  page (a release's, a recording's) finds nothing rather than being
  searched as text: a release would need its release group looked up
  first, which no lookup here does yet.
- **DSD quality** (21d13; Lidarr #4655). Music quality 38, "DSD", after
  Lidarr's last id (its ids are copied, so a new one goes past them;
  Lidarr clients see one more quality in the definitions and profile
  items). `.dsf` and `.dff` are music files of that quality; a
  release name with `DSD`, `DSD64` to `DSD512`, `DSF` or `DFF`, and
  lofty's "DSD Audio" file description, read as it. Its definition
  stands alone above WAV (weight 25); migration 114 adds it to every
  quality profile, not allowed, so no profile starts grabbing DSD until
  the user allows it. AcoustID fingerprints can't be taken (no pure-Rust
  DSD decoder); identification falls back on tags and names, as for
  APE and WavPack.
- **More release statuses** (21d14; Lidarr #3731, #3741). Metadata
  profiles list MusicBrainz's Withdrawn (4), Expunged (5) and Cancelled
  (6), and Unknown (7) for a release with no status, after Lidarr's
  four ids. A release with no status used to count as Official (so its
  album wasn't lost); it is Unknown now, and Unknown follows Official
  wherever a profile doesn't say: migration 115 adds the four to every
  profile with Unknown allowed exactly where Official is, and the same
  rule (`with_every_status`) fills in profiles from the Lidarr import
  and from clients that send only Lidarr's four. Lists keep Lidarr's
  order, by name descending. Nothing a refresh keeps today is dropped by
  the change.
- **A self-hosted MusicBrainz mirror** (21d15; Lidarr #5546). The
  config file's `[metadata] musicbrainz_url` (or
  `DENKEEPER_MUSICBRAINZ_URL`) names a mirror's web service, such as
  `http://mirror:5000/ws/2`; every MusicBrainz request (refreshes,
  lookups, list syncs, the Lidarr import) goes there, without the
  one-request-a-second pacing, which is musicbrainz.org's rule and the
  reason to run a mirror. A URL naming musicbrainz.org (or a URL that
  can't be read) keeps the pacing. A config setting, not a UI one: the
  client is built at start, as the other metadata keys are. Lidarr's
  own `metadataSource` names a Lidarr metadata server, a different API,
  so it isn't reused.
- **Why an indexer rests** (21d16; Sonarr #6836). The indexer's status
  keeps the last failed request's error (migration 116: `last_failure`,
  300 characters at most; the errors already leave out request URLs,
  so no API key), and `IndexerStatusCheck` names each resting indexer
  with it: "Indexers unavailable due to failures: Jackett (HTTP 503:
  ...)"; the all-indexers error lists them too. It is forgotten once
  the indexer is usable again. Announcements are kept per check, so a
  new reason doesn't notify again; a hidden issue (D190) is matched by
  its message, so it comes back when the reason changes. Download
  clients have no back-off state to explain; import lists keep theirs
  without a reason for now.
- **Your own words in interactive search** (21d17; Sonarr forum 41230,
  #332). A series' Interactive Search (an episode's or a season's) has
  a query box: the words go to every interactive indexer as one plain
  text search (`SearchKind::Text`: `t=search&q=`, no ids or series
  titles), and what comes back is judged for that episode or season as
  any search's results are, so a release named oddly still maps to the
  episode or is rejected saying why. API v5 has no such search, so the
  page runs it and keeps the results in the API's release cache for
  Grab and Blocklist. The main series only: versions' and movies'
  searches keep their generated queries for now.
- **Previous and next episode** (21d18; Sonarr forum 39837). An
  episode's Interactive Search links the episodes before and after it,
  by season and number, so a run of episodes can be searched one after
  another without going back to the series. Specials step among
  specials, the other seasons into each other. The links run a fresh
  search; the query box's words don't carry over.
- **Album type tokens** (21d19; Lidarr #1024, #3520). Track formats
  gain `{Album PrimaryType}` (Album, EP, Single, ...; the same as
  Lidarr's `{Album Type}`, named to pair with the next) and
  `{Album SecondaryTypes}` (Live, Compilation, ..., joined by ", ";
  empty for an album with none), so live albums and compilations can be
  put in folders of their own. Lidarr has only `{Album Type}`; both are
  Denkeeper's.
- **Artist folders by sort name** (21d20; Lidarr #590). `{Artist
  SortName}` is MusicBrainz's sort name ("Beatles, The"; the name when
  there is none), in artist folder and track formats; Lidarr's artist
  folder rule (an artist name token) takes it too. Existing folders
  move only through Move or the editor, as for any naming change.
- **Cutting cue sheet images** (21e2; Lidarr #515, the owner's choice
  of per-track FLAC). `music_import::cue_split` cuts a single-file
  album (FLAC, WAV or AIFF, 8 to 24 bits) into one FLAC file a track,
  losslessly: symphonia decodes, and `flacenc` 0.5 (pure Rust,
  Apache-2.0, default features off: no threads, no logging) encodes a
  frame at a time straight to disk, so memory stays one block deep
  whatever the track's length. The header is written first and
  rewritten with the totals and MD5 at the end, min and max block size
  equal, as libFLAC writes it (flacenc's own put the last frame's in,
  which symphonia then fails to read). A track runs from its INDEX 01
  to the next one's, so pregaps go with the track before them; audio
  before the first track (a hidden track) is left out. Each file takes
  the sheet's title, performers, album, track and disc numbers, date
  and genre as Vorbis comments. The tracks are cut into a staging
  folder on the download's disk (since D192 a fresh
  `.denkeeper-split-<random>` in the download's folder), and the
  listings skip it. Monkey's Audio, WavPack and TTA
  images, which symphonia can't decode, and lossy ones are left whole.
- **Importing cue sheet images** (21e3). Before a music download's or a
  Downloaded Albums Scan folder's files are decided, each image a cue
  sheet under it cuts is replaced by its tracks (`cue_import`), so
  identification and the import treat them as any album's files. Cut
  tracks are Denkeeper's own: they are always moved into the library,
  whatever the import's mode, which also keeps Hardlinks Only from
  refusing them. The image and its sheet are left as they were (a
  torrent keeps seeding, and a move-mode folder with them in it isn't
  deleted). The staging folder goes after each attempt. A download
  records the image in `download_files` by its tracks' outcomes:
  imported when none was rejected (with a track file, for the cleanup),
  else rejected with each rejected track's reasons. So a failed album is
  cut again only when it is retried. An image that can't be cut is
  logged and goes through whole, as before. Dry run plans each cut
  ("Cut cue sheet image") without making files. Manual Import's listing
  doesn't cut images yet: its rows are files on disk, and a cut track
  would be gone by the time the user picks it.

- Amended by D192: cue sheets are split in a fresh
  `.denkeeper-split-<random>` folder.
- Amended by D214: the movie edit page's title choice is saved in the PUT's transaction.
- Amended by D216: Use Reflinks is a second Denkeeper option beside Hardlinks Only.

## D192. The fourth audit's fixes (2026-12-23)

A read-only audit after step 21, split into eight sections (downloads,
movie versions, series versions, search and health, the UI, music, cue
sheets and the database), looked for regressions in security and
performance. The fixes were made in seven parallel branches, merged and
tested once. What changed:

- **Stalled downloads count only watched time.** The stalled check read
  every client's rows, so a client that couldn't be reached, a disabled
  one, a restart or a paused queue failed every active download, and a
  disabled client's were removed with their data. Now it reads only the
  clients the current poll read successfully, enabled ones, and a
  client's stall clocks restart at its first good poll after an error,
  its first poll, or a gap over twice the poll interval (at least 5
  minutes). `tracked_downloads.client_on_hold` (migration 117) marks
  downloads the client holds on purpose, Transmission's stopped and
  checking torrents with data left: the queue still shows them as
  downloading, as upstream does, but they never stall. The progress
  trigger also restarts the clock when a hold ends and when a gone
  download comes back. The grab must be in the client's own library's
  history, as failed download handling requires, and a disabled client
  never has a failed download removed.
- **A deleted item's downloads** (`RemoveDeletedDownloads`, D188) are
  named with their tracking client, and the item's file paths are read
  in the deleting transaction. A download goes only when no library's
  copy of a linked client still has an item for it; another client's
  download with the same id is never touched; files the item kept still
  protect downloads hardlinked to them. The command asks only the
  clients involved, lists no leftovers and reads library inodes only
  when a candidate exists. Old `downloadIds` bodies remove nothing. The
  full cleanup list likewise lists a download only when every copy's
  outcome lets it go. Deleting an artist queues its notice and the
  command in the delete's transaction, as series and movies do.
- **The recycle bin** refuses a linked folder anywhere along a file's
  path; restoring needs a configured bin, as deleting does; the page's
  `?error=` is a key for fixed texts.
- **One download, one version.** A client answers a second add of a
  release it holds with the download it has, so a grab for the main
  version and one for a version could move a tracked download between
  them. A grab now refuses a release another version (or the main) has
  in a client: by title or matched title against all the item's tracked
  downloads, and by info hash (for a series, per client) before sending
  (one helper, `search::grab::queued_for_another_version`, since D208; TV
  checked the hash only), and by the locked
  tracked row's owner when recording. A version's search leaves
  releases queued for another version, and every series grab writes its
  link, so a main grab of a gone download clears an old one.
- **Versions in every import path.** A download grabbed for a version
  imports into it through the queue's Manual Import, `ManualImport` and
  `DownloadedMoviesScan`, judged by the version. A file recorded or named
  for a version is never listed or recorded as the main file, and a
  trigger (migration 125) keeps each movie path in at most one of
  `movie_files` and `movie_version_files`. A download linked to a
  version of another series is blocked, as movies already were.
- **Version side files and names.** Subtitles, NFOs and thumbs named
  after a version's file, or carrying its ` - {name}` ending, are never
  the main file's extras. A series version can't be named as a quality
  title (a format ending in ` - {Quality Title}` would make main files
  read as the version's). Renaming a version renames its files' ending,
  with linked history. Version file names stay within 255 bytes: the
  main name is cut at a character boundary to make room for the ending
  (`denkeeper_organizer::versions::versioned_path`, for both libraries).
- **Removing a version** counts its queued downloads again under the
  version's row lock in the delete's transaction. A series version's
  archived history is taken out of the packed chunks too (migration
  128, `history_archive_forget`), so none of it reads as the main
  version's. In dry run mode the file deletes are planned and the
  version stays with its records.
- **Version ids** stay out of upstream-shaped data: a version's import
  history has no `fileId`, and connections see a movie version's file
  with id 0, since its id is no Radarr movie file's. Searches count only
  main-version downloads as the movie being queued.
- **Versions cost less.** RSS finds each release's series once per sync
  for every series version, off the runtime. A movie's queue and its
  version links are read once per command (`MovieQueue`), and one
  movie's versions share one load.
- **RSS marks.** RSS sync paged each feed up to 1,000 results on every
  run. It keeps upstream's `LastRssSyncReleaseInfo` per indexer copy
  (`indexer_rss_marks`, migration 120: publish date and guid; not the
  download URL, which can hold the key): a sync pages only until a page
  holds the mark or something older, fetches one page before its first
  sync, and warns when the feed ends first. Marks are kept only after
  the releases are processed, so a failed run fetches them again. A
  look at the feeds (`GET /api/v3/release` and `/api/v1/release`
  without an item) fetches one page and moves no mark.
- **Remembered failures.** A search run's `SearchMemo` remembers an
  indexer's first failure; later queries of the run, the monitored
  versions' included, get `IndexerError::Remembered` without asking,
  and it doesn't count again toward back-off.
- **Cleansed indexer errors.** An indexer's error text can carry a
  tracker URL with a passkey (Jackett, Prowlarr), and it reached the
  health API, System > Status and HealthIssue notifications. Errors are
  cleaned before they are stored or shown, after upstream's
  `CleanseLogMessage`: the indexer's API key, URLs past their host, and
  `apikey=`, `passkey=`, `token=`-style values.
- **Pending releases** are judged by `ProcessPendingReleases` every 15
  minutes, whatever the RSS interval (up to a day since D191); a lock
  keeps it from running beside an RSS sync.
- **Health dismissals** match on the message without the indexer status
  check's failure reasons (a reason's own parentheses show as brackets),
  so a dismissal holds while only the reason changes. It quiets its
  check's notifications only while an issue of that library matches it.
  Permanent dismissals whose issue is no longer reported are deleted at
  `CheckHealth`, so a returning issue is new; snoozes run out. They are
  unique on `md5(message)` (migration 121): a btree key on the message
  fails for long ones.
- **The UI.** Custom filters take at most 100 rows: the builder refuses
  more and `POST`/`PUT /api/v{1,3,5}/customfilter` answer a validation
  failure (upstream has no limit, but its builder adds a row at a
  time); the index pages bucket a filter's rows by OR group once per
  list, not per item. A custom filter is saved or deleted only from its
  own list's pages. The interactive search GETs, which run indexer
  searches with the user's accounts, are refused when `Sec-Fetch-Site`
  is `cross-site` or `same-site` or a sent Origin or Referer names
  another host (`ui_access::same_origin_navigation`); a typed address or
  bookmark goes through. Search words are cut to 200 characters. Select
  mode's rename preview is one bulk call, showing the first 200 rows
  and counting the rest. Blocklisting a search result records its
  episodes only when it matched the page's series.
- **Music.** `{Artist SortName}` is MusicBrainz's sort name
  (`artist_metadata.sort_name`) in the editor's moves too, not
  `artists.sort_name`, the search name Lidarr's API calls `sortName`;
  `{Artist SortNameThe}` is no token. The artist-folder-as-root-folder
  check is skipped when the folder format reads the sort name. Missing
  music qualities (Lidarr knows 38) are added, not allowed, where the
  defaults rank them, so the Lidarr import no longer ranks DSD lowest
  and Lidarr clients' profiles are accepted. Searches of many albums try
  at most one alias each. A MusicBrainz mirror client follows no
  redirect to another host, and its 404 means "removed" only with
  MusicBrainz's own not-found body; `musicbrainz.org.` counts as
  MusicBrainz. When mapping a release, an exact library name wins over
  the searched artist's aliases. A pasted MusicBrainz link keeps its
  kind: a release group link in an artist search finds the artist it
  credits first.
- **Cue sheet images are hostile input.** Tracks are cut into
  `.denkeeper-split-<random>`, made with `create_dir` in the download's
  (or scanned) folder; an entry already there, a download's own
  `.denkeeper-split` or a link, is never followed, reused or removed
  (a linked one made `remove_dir_all` delete outside the download).
  Inside it each image's folder mirrors its folders under the download,
  so a set's `CD1` and `CD2` stay side by side for the multi-disc
  grouping, and a sheet without `REM DISCNUMBER` takes its disc
  folder's number. An import removes only the staging folders it made,
  and only the exact tracks it cut are always moved
  (`ImportOptions::cut_tracks`). Sheets over 1 MiB, links, more than 99
  audio tracks in a FILE, repeated track numbers and times past 9,999
  minutes are refused; UTF-16 sheets with a byte order mark are read; a
  FILE matches by its last path component only. Images flacenc can't
  encode (over 96 kHz, over 8 channels, depths other than 8, 12, 16, 20
  or 24 bits) are left whole, checked before any file is made. Tracks
  are new files, fsynced with their folder before the import may
  hardlink them; titles in file names lose control characters and are
  cut to 200 bytes. The decode is verified: a FLAC image failing its
  MD5, or a sample with bits below the image's depth, fails the cut.

Left as they were: only Transmission reports a hold (the other
clients' checking states stall as before); version files are not in the
cleanup's hardlink set (true before D192); `RescanMovie` reads a
movie's versions per movie.

- Amended by D208: TV checks title and matched title too, through one helper with movies.

## D193. Contributor documents for a public repository (2026-12-24)

The repository is public. `AGENTS.md` follows Foxden's: it is written
for any contributor and their agents, not for the maintainer's own
sessions. It covers the fixed decisions, the files to read and when,
the upstream references, the working notes in `.agent-tmp/`, how to make
a change (an issue first for larger ones, a pull request that says how
it was tested and how AI was used), what never to do, and the style.
The maintainer's working arrangements, such as committing to `main`,
the local test setup and its deployment, aren't in the repository.
- The code map moved to `docs/code-map.md`. A change that adds, moves or
  removes a module, test file or route file still updates its line.
- The toolchain, test database, database suites, migrations and
  upstream clones are in `docs/dev-environment.md`.

## D194. Findings from installing on a real server (2026-12-25)

PLAN.md step 22: what the maintainer's first install on a real server
turned up, collected first and then worked through.
- **The dry run's sandbox is proved, not believed (22a).** Landlock's
  answer to `restrict_self` said only what the kernel accepted. Now
  the supervisor makes a fresh folder in the temporary folder, outside
  the sandbox, and the restricted thread tries to make a file in it
  before it starts the child, which inherits that thread's sandbox. A
  refusal keeps the kernel's answer. A write that goes through, or
  fails for another reason, makes the mode Unavailable, which the log
  warns about and System > Dry Run shows. The folder and anything
  written in it are removed once the child has started. If the folder
  can't be made, the kernel's answer stands and stderr says why.
- **The install guide's gaps (22b).** TOML lists of quoted strings for
  `trusted_networks`; socket URLs with the folder, port, user and
  password in the query and percent-encoded passwords; `psql -h -p`
  when several PostgreSQL servers are installed; an absolute log
  folder, since a relative one is inside the working folder (`/` for
  a service). The example unit now sets `StateDirectory=` and
  `WorkingDirectory=/var/lib/denkeeper`, so the default `log` works.
- **TMDB's pace (22d).** Requests start 28 ms apart, about 36 a second,
  just below the "somewhere in the 40 requests per second range" TMDB
  documents (it was 50 ms, leaving room for other software behind the
  same address; the maintainer chose speed). A 429 is still retried
  after its wait.
- **Imports finish at once; the library follows in the background
  (22c).** The plan was placeholder series filled in later, which every
  scan, search and RSS grab would have had to skip. Instead an import
  from the page writes the settings and providers in its transaction
  as before, and stages each series, movie, collection or artist, with
  everything Sonarr, Radarr or Lidarr knew of it (episodes, files,
  albums, tags, profile), as a row of `import_items`. The command then
  finishes and queues `ImportLibrary`, which adds the items four at a
  time through the same code the inline import uses (a shared TMDB or
  MusicBrainz client keeps the spacing), so an item appears whole or not
  at all. Nothing else has to know about half-made items. An item a
  stop left half added is tried again; one an earlier try added is
  reported as already there. Collections are staged after the movies,
  so their movies are in, with Radarr's settings and files, before a
  collection sync could add them. With four at once the last movies
  can overlap the first collections; keeping a collection queues no
  sync, so only a scheduled or manual sync landing just then could add
  such a movie first, which then reports as already in Denkeeper. The
  job resumes after a restart (the command's lease, and
  every start queues it for an unfinished run), and the page offers
  Continue when nothing is adding a run's library. A second import of
  the same program is refused until the first has added its library,
  since its plan would be read against a library still filling. The
  CLI (`--import-sonarr` and the others) and the tests still add the
  library inline, one item after another.
- **One import page (22e).** Settings > Import asks which program the
  database is from; the old Radarr and Lidarr pages lead there. Each
  import checks the database's tables first (`Series` and `Episodes`
  are Sonarr's, `Artists` and `Albums` Lidarr's, `Movies` Radarr's) and
  refuses another program's, naming it.
- **An import's progress (22f).** Each run from the page is a row of
  `import_runs`: its stage (reading, planning, settings, library, done
  or failed), what it's on (written at most once a second), its report
  and, for the library, the items' counts and outcomes. Rows change
  through `ui_notify('imports')`, so the page updates itself, at most
  every half second; while a run is going it also reloads every 20
  seconds, so "Nothing has moved for N min" appears after 3 minutes
  without a change even when no event comes. The live script now
  throttles instead of debouncing, so a steady stream of events still
  shows. Runs are kept 30 days, and a command's run is replaced when
  the same command runs again.
- Amended by D214: an import item records its step and resumes from it.

## D195. A season search grabs the season before its episodes (2026-12-25)

PLAN.md 22g, from the owner's install. Indexers, anime's especially,
list a lone first episode beside the season pack. Upstream's
`DownloadDecisionComparer` ranks quality and custom format score before
the episode count, so a better lone episode was grabbed first; the pack
then overlapped that grab and was skipped, and later searches and RSS
rejected it in `QueueSpecification`, since one of its episodes was
queued. The owner's choices, departing from upstream:
- **Releases covering the season rank first in a season search**
  (`DecisionOrder::SeasonPacksFirst`): SeasonSearch; the per-season
  parts of SeriesSearch, MissingEpisodeSearch and
  CutoffUnmetEpisodeSearch; both steps of an anime season (D10); a
  version's season search (D186). Any search of more than one episode
  counts. Covering releases come before all others, whatever their
  quality or score, and each group keeps upstream's order. A release
  covers the season when it is a season pack, or holds two or more
  episodes including every searched episode still wanted (aired,
  monitored when the search asks for that, not queued, without a file
  meeting the cutoff). A lone episode never covers it. The profile
  still decides what is approved; a better single can come later as an
  upgrade. RSS, episode searches, pending releases, pushed releases and
  interactive results keep upstream's order (in interactive search the
  user picks).
- **A single the season's release covers isn't grabbed in that
  search.** Once the pack is grabbed, the overlap rule skips them. When
  the covering pack is held by the delay, the singles it covers are
  neither grabbed nor held, and the anime per-episode step leaves those
  episodes to it. Held beside it, a better single would be judged again
  with the pack in upstream's order when the delay ended, win, and take
  the pack's pending row with its grab. A pack held because a download
  client failed doesn't count as covering.
- **The queue check rejects a release only when every one of its
  episodes is in a queued download it doesn't beat** (upstream rejects
  on any one). A release bringing episodes nothing in the queue covers
  at equal or better preference goes ahead, in RSS and every search;
  the queued downloads keep downloading. The rejection's reason is the
  first such download's.
- Import needed no change: the pack's file for an episode already
  imported from the single is "not an upgrade", which is skipped, not
  rejected, so the download completes (D8, D28).

## D196. Music > Library Import reviews folders before adding (2026-12-25)

PLAN.md 22h. Lidarr's disk scan can add artists from files
(`addNewArtists`); Denkeeper's doesn't (D177, 19h6b1), so a music
folder that was never in Lidarr showed nothing. The owner chose a page
that proposes and lets the user confirm over adding by itself.
- **The folders are kept in PostgreSQL** (`music_folder_matches`,
  migration 130): each folder of a music root folder that no artist
  has, its status, how it was identified, the MusicBrainz candidates and
  the user's choice, so progress and choices survive a restart. Rows
  change through `ui_notify('musicfolders')`.
- **`IdentifyMusicFolders`** (one per root folder, resumed at start)
  lists the unmapped folders and identifies them one at a time under
  MusicBrainz's pace (about one request a second), writing each as it
  goes. A row the user acted on meanwhile is left as they set it;
  looking again keeps every choice. It reads up to 8 files' tags per
  folder (off the runtime) and uses, in order: the MusicBrainz
  album-artist id most files carry (as Picard writes it), the artist
  id, the album artist or artist name most files carry, then the
  folder's name without its notes. Compilations (the Various Artists
  id, various-style names, files of many artists) aren't guessed and
  wait for the user. A MusicBrainz failure marks that folder and stops;
  "Go on" continues.
- **Ranking.** Candidates whose name, sort name or alias equals the
  name searched for come first, otherwise MusicBrainz's order; five are
  kept. A tag's id or a single exact match is "proposed" and can be
  confirmed with the other sure ones at once; anything else is
  "guessed" and confirmed one by one. A candidate already in the library
  can't be chosen.
- **`AddMusicFolders`** adds the confirmed artists one after another,
  with the folder itself as the artist's path (not a name built from
  the naming settings) and the root folder's defaults as Lidarr's
  `EnsureArtistAdded` sets them. Nothing is searched for. The new
  artist's refresh scans its folder and links the files already there.
- The page writes each choice at once. The live script no longer
  replaces a live block while one of its fields has the focus, so a
  refresh can't sweep away a half-typed search. There is no API route:
  Lidarr has none for this.

- Amended by D198: a folder is taken as albums, not an artist
  (`music_folder_albums` replaces `music_folder_matches`).

## D197. Cleanup's long lists: pages, a reason filter, Clean All (2026-12-25)

The owner's list held over 2,000 items, and the page offered no way to
reach all of them or to pick many at once.
- **Pages of 50**, in a stable order (by reason in the filter's order,
  then title, then key), so the same items stay on a page between loads
  while the list doesn't change. A page past the end shows the last.
- **A reason filter** (`reason=`): All and each reason present, with
  their counts.
- **Pick All on This Page** reloads the page with its boxes checked, as
  the series and movie indexes' Select All do: no script.
- **Clean All** sends every item the filter shows, on every page, to the
  confirmation. Picks don't carry from one page to the next: a pick
  stored across pages would have to live on the server, and Clean All
  with the filter covers what that would be for.
- **The confirmation still names every item it removes**, as hidden
  fields; it shows the first 200 and says how many more go with them.
  So removal takes exactly what was confirmed, as before (D15): an item
  that joined the list after the confirmation isn't removed, and one no
  longer listed is skipped. Removal is unchanged.

## D198. Album-first music, as the files are (2026-12-25)

PLAN.md step 23. The owner's music is one folder per album, mostly
soundtracks, compilations and fan music. D196's Library Import took each
folder for an artist, and the Standard metadata profile keeps only
studio albums, so Music showed artists and not the albums on disk. The
owner chose local albums for what MusicBrainz doesn't know, moving
matched albums into Artist/Album folders, and keeping the better of two
copies with the other listed on Cleanup.
- **The walk** (`folder_walk.rs`): a folder with audio files is an
  album; a folder without, whose audio-holding folders all carry a disc
  marker (`disc`, `disk` or `cd` and a number, arabic or roman), is one
  album with discs; sibling folders equal but for their disc marker are
  one album too; any other folder is a container and is looked inside. A
  folder can be an album and a container at once. Hidden and NAS system
  folders are skipped, and files already in the library are left out.
  Each unit's files are grouped as an import groups them, and a group
  holding the same tracks in two formats is split, one row per copy
  (`music_folder_albums`, migration 131, replacing D196's
  `music_folder_matches`; the artists it added stay).
- **Identification** (`album_identity.rs`, `identify_job.rs`), one group
  at a time under MusicBrainz's pace, resumable: the release (or release
  group) id in the tags, else a search by the tags' album and album
  artist, else by the folder's name (container folders give the artist),
  else, with an AcoustID key, the fingerprints' recordings. The first
  three release groups' releases are compared with the files by
  Lidarr's distance, the import's own, and five candidates are kept.
  **Match** ("proposed") when the closest passes the import's close
  album match and has as many tracks as the files; **Check** ("guessed")
  under 0.40; else **Local**. A search the user types is at best a
  Check. Looking again keeps every row the user acted on.
- **Local albums** are marked (`artist_metadata.local`, `albums.local`,
  with `local-` ids; the schema checks each flag against its id's prefix). They are
  made from the group's tags and names: title, artist (the library's
  artist of that name, else a new local one, else Various Artists), year,
  discs and tracks, the folder's front image as the cover. A refresh
  never asks MusicBrainz about them, nor deletes or changes them (a
  local artist's refresh only notes its time); the Cover Art Archive
  isn't asked; searches, RSS, grabs (the API's release push included) and
  the Wanted lists leave them out; their files get no MusicBrainz ids,
  existing ones are removed, and Kodi's NFOs leave the ids out.
- **Adding** (`add_job.rs`): the album from MusicBrainz as Lidarr's
  `AddAlbum` adds one: a new artist with no other album monitored, the
  root folder's quality profile and tags, the new **Everything** metadata
  profile (every type and status) so the albums it has show, and a folder
  by the naming settings; Various Artists gets the **None** profile, as
  its whole catalogue would otherwise be fetched (albums added or with
  files are kept either way). Nothing is searched for. The files are
  imported as the manual import imports them to a named album and
  release, moved and renamed whatever the renaming setting says (each
  album gets its own folder), never replacing a track that has a file,
  then tagged with the cover embedded whatever the tag-writing setting
  says. The folder's images (a scans or artwork folder as it is), logs,
  cue sheets, notes and PDFs go along; playlists and checksum files
  (they name the old files) and Windows' `desktop.ini`, `Thumbs.db` and
  Media Player thumbnails don't. A `cover.jpg` is left in the album's
  folder. The old folder, and emptied disc and container folders up to
  the root folder, are removed once only files that don't go are left.
- **Copies**: the copies of an album are claimed together; the one
  whose files rank best by quality (the quality definitions' order,
  then bitrate) is imported, and the others' files are recorded in
  `music_library_leftovers` and listed on Activity > Cleanup as "A
  better copy is in the library" (keys `m:<id>`), with D197's pages,
  filter and Clean All. Nothing is removed without the user; removing
  one also removes its folder once only files that don't go are left.
- **The Albums view** (`/music?view=albums`): the albums with files as
  covers, by artist, date and title, filtered by origin, searchable,
  50 a page. The artist page can show only the albums with files.

- Amended by D204: another copy's files are listed per track.
- Amended by D224: files of no track are not the library's.
- Amended by D228: Cleanup's leftovers too.

## D199. A limited API key, for a media server (2026-12-25)

PLAN.md step 24. Foxden, the media server, stops autoplay at a gap in
the episode numbers and warns; with Denkeeper's episode list it can
tell an episode that aired and is wanted but has no file from one that
hasn't aired, isn't wanted or is numbered differently, and offer a
search. The owner chose to let Foxden read Denkeeper. The one API key
can change every setting and read providers' secrets and backups, more
than a media server should hold.
- **One more key**, `host_settings.limited_api_key`: NULL until made on
  Settings > General (New Key replaces it, Remove clears it). Generated
  as the main key is. It can't equal the main key (a CHECK).
- **What it may do** (`api/limited_key.rs`): `GET`/`HEAD` on a fixed
  list of routes, by the router's route pattern: the library (series,
  episodes, movies, artists, albums, tracks and their files), calendars
  and the iCal feeds, Wanted, the queue, a command's status, covers and
  system status, in all three APIs; and `POST` to the command routes
  when the body's name is one of the searches (`EpisodeSearch`,
  `SeasonSearch`, `SeriesSearch`, `MoviesSearch`, `AlbumSearch`,
  `ArtistSearch`, any case). An allowlist, not a denylist: a route added
  later is closed to it until listed. Lookups and release searches are
  left out because they reach TMDB, MusicBrainz and the indexers.
- **Answers**: a wrong key is still upstream's empty 401; the limited
  key outside its list gets an empty 403. Upstream has no such key.
- **At once**: the API keeps the key in memory (loaded at start), and
  the settings page replaces it there after writing it, so neither a
  restart nor a database read per request is needed.
- **Agreed with Foxden's agent**: Foxden pulls (one cached episode list
  per series) and stays usable without Denkeeper; Denkeeper's NFOs, with
  `<uniqueid>` for tvdb, tmdb and Denkeeper's episode id, stay the
  contract for ids. Foxden reads a finished `EpisodeSearch`'s message
  ("N episode(s) grabbed", upstream's, held by an api_v5 test) and its
  status values: a change to either is told to Foxden. Later, if wanted:
  Denkeeper acting on Foxden's
  watch-state webhooks, and a "moved from A to B" event.

## D200. Shared code across the libraries (2026-12-25)

A duplication audit compared the TV, movie and music copies of the
same jobs. Where two or three copies did the same thing in the same
words, the code now lives once: `search/common_specs.rs` (release
checks and the upgrade rejections' messages), `downloads/failed_common.rs`,
`upstream_import.rs` (the Radarr and Lidarr imports' providers and
settings), `api/editor_common.rs`, `api/queue_common.rs` and helpers in
`api/query.rs`; then `search/indexer_dispatch.rs` and the feed fetchers
in `search/rss_sync.rs`, `ui/wanted_common.rs` with
`templates/wanted_base.html`, `import/rename_step.rs`,
`import/manual_command.rs`, `transfer::Staged`, the extras' shared plan,
and the parser's, organizer's and profiles' helpers (patterns stay each
upstream's).
- **What stays per library**: anything an upstream does its own way,
  however alike it looks. That covers sort orders, decisions, parsers and
  patterns (D106, D107, D126), API resources (each its spec), messages
  that differ by a word, and database queries (`query!` can't be generic
  over tables, and dynamic SQL would lose the checks).
- **Parameters, not traits**, for what differs (the `Library`, a noun, a
  size function, the default sort direction), so each call site still
  reads as its upstream.
- **Moved, no behaviour changed**: every message, key, status code and
  order is as before; the drift the audit found was fixed first, as its
  own changes, so the refactor chose no side.

- Amended by D210: held releases, the polls and the shows' queue removal share cores too.

## D201. Behaviour audit fixes (2026-12-26)

A behaviour audit checked that settings, flags and functions do what
they say and are called where they should be. The fixes follow upstream;
where they couldn't, or upstream's way doesn't fit, this records why.
- **Post-import category**: upstream's `DownloadEventHub` marks a
  download imported in its client once, when its import completes.
  Here `tracked_downloads.client_marked_imported` records the mark before
  the client is asked (migration 133), so a later poll or a restart
  doesn't ask again; a failure is logged and not retried. Downloads
  imported before the migration count as marked.
- **ClearBlocklist** empties the blocklist of the API it was sent to:
  Radarr's and Lidarr's command routes add a `library` argument; without
  one (v5, the UI) the shows'. Commands are otherwise library-blind.
- **chmod Folder** is checked on saving, as upstream's
  `FolderChmodValidator`, but a four-digit mask may set setuid, setgid or
  sticky bits (D93), which upstream refuses: a working setting shouldn't
  start failing.
- **allowedHosts** is a config file setting, as `trustedNetworks` (D56):
  a `PUT` that changes it rewrites the file and it applies after a
  restart. Upstream's `*.` wildcards are refused, since the sign-in gate
  matches names exactly.
- **A series manual import of a file already in the series folder**, with
  no download behind it, is recorded where it is (upstream's
  `newDownload = false`): no move, rename, extras, import history or
  Download notice. A row covering the same episodes elsewhere loses its
  whole row (one file per episode), where upstream unlinks only the
  overlapping episodes.
- **Lidarr's `RescanFolders` with `artistIds` and no folders** scans those
  artists' folders; Lidarr scans every root folder then, but none of its
  callers sends that, and the recycle bin restore here does.
- **Do Not Prefer** propers: the upgrade check compares qualities alone
  first, as upstream; music's comparer already followed Lidarr's.

## D202. TV's missing Sonarr checks; the import script everywhere (2026-12-26)

The behaviour audit's second round ported what Sonarr checks and TV here
didn't, and gave movies and music the import script and their own media
management options in the UI. Where the port departs from upstream:
- **Release checks** added for TV, in upstream's order: RSS propers for
  files older than a week (shared `proper_against`), raw discs by title
  (shared `raw_disk`; upstream's container check needs a container only
  BroadcastheNet gives), anime version upgrades only from the file's
  release group (names compared exactly, as upstream), an RSS release
  waiting while an episode's file is missing from disk (with "Unmonitor
  Deleted Episodes" on; checked when the judge loads, off the runtime),
  a single-episode search turning down season packs, a release waiting
  behind one already pending (pushes and automatic searches), and a
  pushed release from a backed-off indexer waiting (all three
  libraries' pushes read the indexer's back-off; searches and RSS already
  skip such indexers). Pending releases are read once per judge, so ones
  held during a run don't hold later releases of the same run. A
  one-episode group of a standard season search is left as a season
  search (D195), where upstream would turn down packs.
- **Import checks** added for TV: the multi-season pack check completed
  (the folder's own parse, anime's absolute numbers, the season folder a
  file sits in, through the parser's `parse_season_folder`), an anime
  episode that aired recently without an absolute number while the name
  needs one, episodes the folder name doesn't name, and extrapolated
  (unverified) XEM scene numbers (D77). The absolute number hold is
  temporary, as the missing title's (D94); upstream's are all permanent.
  Airing in these checks, and in the title check, is `aired_at` (D25).
- **The import script** runs for movies with Radarr's `Radarr_*`
  variables and Sonarr's and Radarr's output protocol, and for music
  with Lidarr's `Lidarr_*` variables and exit codes (3 leaves the file
  to Denkeeper, 0 placed it, 2 asks for a rename). Lidarr passes no
  download; here its `Lidarr_Download_*` carry it. As for the shows, the
  script creates the destination folder itself.
- **The Media Management page** shows the movies' and music's own
  options and saves them through `/api/v3` and `/api/v1` after the shows'
  `/api/v5`, each resource read again just before it is sent whole.
  Stored-only fields (D171, D177) stay off the page and are kept on save.

## D203. Behaviour audit, third round: API inputs and the rest (2026-12-26)

The audit's last round: API inputs that were read and ignored, and the
smaller findings. Where it departs from upstream:
- **`GET /api/v5/release` without a search** lists the RSS feeds' first
  pages judged as RSS (D192), as Radarr's and Lidarr's here do; nothing is
  grabbed and no mark moves. A searched release's `history` reads the
  episode's or season's history, extra versions' rows (D186) included
  (the movies read the main version's).
- **v5 history** filters by languages and qualities and sorts by date,
  series sort title or quality (upstream's ranks); an unknown `sortKey`
  is the date. Those pages scan recent and archived rows together; a
  plain date page keeps the index walks. `qualityCutoffNotMet` judges the
  quality alone, as upstream's controller. `/history/season` without
  `seasonNumber` is season 0, as upstream.
- **`/api/v5/series/{id}/folder`** names the folder from the stored
  title: Denkeeper keeps no series translations (D52), so the language
  answered is the one asked for, as upstream's is when a translation is
  missing.
- **`GET /api/v3/movie?languageId=`** uses the stored translations; an
  unknown id is a 400 (Radarr's throws, a 500). Without it the stored
  `movieInfoLanguage` isn't applied (D171).
- **Lidarr's `monitorNewItems`** reads the enum's names in any case and
  its numbers; anything else is a 400, a number outside the enum too
  (.NET would store it). Stored add options are read field by field.
- **AlbumDelete** is sent for albums a refresh removes, with
  `deletedFiles` true as Lidarr's refresh deletes them; only albums
  without track files are removed, so no file goes.
- **Health**: the recycle bin not writable, completed download handling
  off, and the proxy. The proxy check resolves the proxy's host and
  connects to it, and sends no request through it: upstream's test
  request goes to Sonarr's own services, which Denkeeper never uses
  (D13). Its answer is kept five minutes per settings. Sonarr's
  migration-era import mechanism warnings aren't ported (the setting is
  always stored here).
- **Delete Empty Folders** also runs after an import replaces a file,
  for the shows and movies (Lidarr skips upgrades).

## D204. Data safety audit, first fixes (2026-12-26)

An audit for data lost, misplaced or deleted wrongly (`.agent-tmp`
notes; five areas). The first round fixes the four ways it found to
destroy data:
- **A failed restore leaves the database as it was** (D61 promised it;
  G6). The restore sends `BEGIN`, the drops and `pg_restore`'s script to
  psql, and `COMMIT` only after `pg_restore` exited successfully and the
  whole script reached psql. Staging refuses a dump `pg_restore --list`
  can't read ("The backup's database dump can't be read"); that check
  reads the table of contents only, so a dump cut short in its data is
  caught at the restore.
- **Activity > Cleanup reads each copy's own category.** A movie or music
  copy of a client is connected as its library reads it (`series_settings`,
  D130), as grabs and polls already were; before, it listed the shows'
  default category or the whole client, and Clean All removed other apps'
  downloads with their data. "Not grabbed by Denkeeper" is offered only
  from a copy that keeps to its own category, label or directory
  (`DownloadClient::has_own_category`; a blackhole always does). A
  download is listed once per link, from the first copy that offers it.
- **Library Import's other copies are listed per track** (D198). Another
  copy's file is listed as "A better copy is in the library" only as a
  copy of a track the library now has from the best copy, tied by number
  on the same disc, title, or name but for the extension, with nothing
  differing. Tracks the best copy lacks keep their only files, unlisted.
  A kept-back file (the library already had the track) reads "The library
  already has this track". Each leftover names its track (migration 134;
  rows from before name none and are dropped, their files left where they
  are). Cleanup lists and removes a leftover only while its album is
  there, its track has a library file other than it, and it isn't a
  library file itself, checked again right before removal; removed ones
  go to the recycle bin when one is set. Which copy is the better one is
  unchanged.
- **A move tells its destination by itself, not by its path.** A
  destination that is the source under another path (a symlinked or
  bind-mounted folder, another letter case on a case-insensitive
  filesystem) moves nothing: only a new spelling of the folder's name is
  taken, through a hidden name beside it, and the new path is recorded.
  Before, each file was linked to `.partial~`, renamed onto itself (a
  no-op) and removed as the source, and the folder was then deleted. A
  source is removed only when it is another name than the destination
  (one folder, by device and inode, and one name), never by the inode
  alone, since a hardlinked move's destination always shares it. A folder
  inside that the destination reaches again is refused. Symbolic links in
  a folder moved file by file move as links, never over something there,
  and a link left behind keeps its folder.

## D205. Data safety audit, second round (2026-12-26)

The audit's medium findings (D204):
- **A music import replacing an album's files keeps them until the new
  ones are in**, as D181's shows and movies. Lidarr's
  `RemoveExistingTrackFiles` recycled the album's files before any new
  one was placed, so a failure (Hardlinks Only across filesystems, a file
  at the name, a full disk) left neither copy, and a manual import of the
  album's own file recycled it. Now each new file replaces the files
  holding its tracks (and, when replacing, an album file at its name,
  never one the import was given), set aside and recycled after its
  commit; once all are in, the album's other earlier files are recycled
  with `Upgrade` history. Nothing more goes when no file imported or an
  approved one failed, and a file holding a rejected file's track stays
  (Lidarr loses the track). Notices name no replaced files, as Lidarr's.
- **A download grabbed again starts over.** A grab of a download already
  tracked (same client and id, gone or still listed) resets it as a new
  grab in the grab's transaction: downloading, no messages, the D201
  mark and the manual-interaction notice cleared, the stall clock
  restarted, its `download_files` outcomes deleted. Before, a re-grab
  after its file was deleted found every file settled (D8) and the
  download was removed without importing. Upstream's
  `TrackedDownloadAlreadyImported` reads the latest history event, then
  the grab. History stays.
- **A held release goes only when its indexer says it's gone** (404 or
  410, D38); a timeout, 429 or 5xx skips it for the pass. The grab's
  fetch failure puts the indexer in back-off since D206. A held release's date is matched to the microsecond, as
  the column keeps it (a push dated to the nanosecond never matched).
- **A music refresh keeps track files with their tracks.** A release
  MusicBrainz moves to another album takes its files' album with it
  (Lidarr's `GetLocalChildren`), whichever album is written first, so
  deleting the old album with its files leaves them. A release or track
  MusicBrainz drops first hands its files, Library Import's leftovers and
  history to the album's listed release (by recording, else by medium and
  position; only tracks without a file), which becomes monitored if the
  dropped one was. One that no listed release takes whole is kept, so no
  file loses its track (Lidarr merges through old ids, which MusicBrainz
  doesn't give). A single-album refresh doesn't see a release moved to an
  album it doesn't write.
- **Library scans keep what a broken link hides**, as upstream's
  `GetFiles` lists links without reading them: a record behind a link
  whose target can't be read (a disk offline), file or folder, is kept
  at its recorded size, and an unrecorded one isn't imported. A series,
  movie or music folder that is itself a broken link isn't scanned.
  Download listings still skip links.
- **Version downloads are judged by their version file.**
  `download_files` links a version import to its `episode_version_files`
  or `movie_version_files` row (migration 135, backfilled from the
  import's history); Cleanup counts it in the library, and its hardlink
  guard and RemoveDeletedDownloads' kept files include version files.
  Before, a seeding version's download read "Superseded" and could be
  removed with its data.
- **A lost tracked download takes its grab from history.** A download
  with no grab time whose grab is in the history (its row went with a
  deleted client, D129-D131) takes the grab's series and episodes
  (declared ones too, D14), movie, or artist and albums, with the grab's
  time, indexer and version link (D186), as upstream's `TrackDownload`.
  Ambiguity comes from the title only when it names the same series.
  Grabs archived before migration 137 aren't restored (open grabs stay
  out of the archive since D207); the finished state is since D206.

- Amended by D206: a grab's fetch failure puts the indexer in back-off,
  and a rebuilt download takes the state its later history left.
- Amended by D207: open grabs stay out of the history archive.
- Amended by D212: any read error under a library folder, not only a broken link, keeps the records there.

## D206. Data safety audit, third round (2026-12-27)

The audit's last findings (D204, D205):
- **Backups** (D60): retention runs only once the new backup is written,
  and while database dumps are on the newest backup of each kind that
  holds one is kept whatever its age, so failing dumps can't age out the
  last copy of the database (upstream cleans up first). Partial files a
  crash left in the backup folders go once a day old.
- **Restores** (D61): staging is all or nothing (the dump and the config
  file written beside where they go and put in place together; on a
  failure the earlier staged state stays), and the last restore wins (a
  config-only one removes an earlier staged dump). A config-only backup
  on a server started without a config file is refused, 400 (upstream
  404). The restore's drops wait at most 30 seconds for other sessions'
  locks (G7); the database is then unchanged and System > Status says so.
- **Settings** (D56): taken against the config file, not what runs; a
  field left out keeps its value (a v5 `PUT` without `port` had asked for
  TCP on every address at the next start); saves one at a time. UI
  deletes of exclusions and remote path mappings show a refusal.
- **Imports from the originals** (D35, D176, D177): the Radarr and Lidarr
  imports queue the new item's refresh only once its files and dates are
  stored, as the Sonarr import does, so its folder scan can't record the
  files first without the original's quality and dates; an item found
  already added gets its refresh queued; a Lidarr track file already
  recorded is reported, kept as recorded. The Sonarr import keeps a file's
  languages, date added, original path, release type and indexer flags,
  and the series' Added date.
- **Edits that stored what couldn't be read again**: an episode file's
  quality is stored as a whole `QualityModel` and one that maps to no
  quality is refused (400 on `Quality`), as are unknown languages on
  episode and movie file edits; upstream throws when reading. A save to a
  disabled provider copy whose shared fields reach an enabled linked copy
  (D129-D131) is validated as an enabled one's, without the test.
- **The history archive**: every rewrite of a chunk (the move, the
  episode-delete trigger, a version's forget) holds a per-series advisory
  lock taken before the chunk is read (migration 136), so a refresh
  deleting an episode during ArchiveHistory can't store a stale copy over
  the move's. Advisory, as chunks the move creates or forget picks by id
  range can't be row-locked first. A version delete now deletes its
  recent rows before forgetting archived ones (one lock order).
- **File operations**: an extra or metadata file following its file's
  rename keeps its old name when anything holds the new one (upstream's
  `MoveFile`); a script's RenameRequested goes through the import's
  rename (D181), the replaced file recycled; folders merged into the
  recycle bin number a file that lands on one there, as single files are
  (upstream overwrites); empty artist folders go folder by folder, each
  only while empty; a bin subfolder is plain names only, so a track file
  outside its root goes under its folder's name; a version is deleted
  (its queue checked again under its lock) before its files are recycled.
- **Download handling**: an imported download is removed from its client
  only once the client has finished it (nothing left, not downloading,
  queued or paused), stricter than upstream's guard; a poll writes a
  download's state only if it is still the one the poll read, so a queue
  action in between isn't undone; a queue "grab now" takes the held
  releases' lock and grabs only a release still held (404 otherwise); a
  grab held for another version is refused before it is sent; a grab's
  torrent or NZB fetch failing (not a 404 or 410) puts the indexer in
  back-off, a 429 at least its Retry-After (upstream's `DownloadService`);
  a lost download rebuilt from its grab (D205) takes the state its later
  history left (imported, failed, ignored; a show download imported once
  every grabbed episode was); a tag a music root folder holds is in use
  (409, as Lidarr), where migration 80 said it isn't.
- **A restore's config file** is put in place while no settings save
  runs.

- Amended by D207: one restore at a time, and a restore cut short is put
  right at the next start.
- Amended by D212: metadata files keep that rule through later writes, and a release's file is never moved aside over another.

## D207. The audit's open items (2026-12-27)

What D204-D206 left open:
- **Movie custom formats' languages**: a Language condition of a movie
  format is checked against Radarr's languages (D126, with Any) and
  `/api/v3/customformat/schema` offers them, ordered as Radarr's
  `LanguageFieldConverter`; the shows' keep Sonarr's, music has none.
  Matching already compared Radarr ids. Sonarr's ids are a subset of
  Radarr's, so every stored format still loads (reads re-validate); a
  condition picked by its Sonarr name now shows the Radarr language it
  always matched (45 is Telugu, not Macedonian).
- **One restore at a time**: a process-wide restore lock is taken before
  the config file's save lock (always that order); a poisoned one
  refuses restores until a restart. The last restore still wins. Each
  upload gets its own file in the staging folder
  (`backup.<pid>-<n>.zip.upload~`, upstream a fixed name), removed after
  staging; one cut short goes at the next start.
- **A restore cut short** (D206's staging): before each restore and at
  start, a set-aside `denkeeper.dump.earlier~` is put back while any
  partial file of the restore is left (it hadn't finished) and removed
  otherwise (it had: the last restore wins); `*.partial~` leftovers go.
  A failing commit puts the earlier dump back before removing its
  partials. Dry run (D178) leaves the staging folder alone at start.
- **Open grabs stay out of the archive** (migration 137): the archive
  move keeps a grab with a download id that no later (by date, id)
  import, failure or ignore of that id follows, so a client deleted just
  before ArchiveHistory leaves the rebuild (D205) its grabs. Any outcome
  closes a show download (a partly imported one is archived with its
  imports). A tracked download's outcomes stay with its grabs, or once
  untracked its grab would read as open for good. Rows archived earlier
  stay archived; a grab nothing followed stays in recent history; a grab
  older than the cutoff whose outcome is newer is still archived alone.
  Movie and music history have no archive.
- **The test folder** `denkeeper-restore` left in the server crate: no
  test at this point stages outside the test hook (it came from earlier
  runs); a unit test fails while the folder exists.

## D208. Maintainability, first round (2026-12-27)

A maintainability audit (`.agent-tmp` notes; the owner's ranked list)
found the three libraries' copies drifting, logic in the wrong layer,
strings for states, and copied helpers. Fixed in four rounds; this one
takes the bugs and quick wins:
- **Drift fixed**: a TV import script that reports MoveComplete but
  leaves no file is refused, "Script output media file doesn't exist", as
  movies (`script_import::check_placed`; upstream records an unnamed
  destination unchecked). TV's grab refuses a release another version has
  by title or matched title too (D192). Music compares revisions only
  when both rankings do, as movies (518b3a4). A TV release held because
  its protocol failed no longer counts as failed (upstream's
  `ProcessDownloadDecisions`); music warns on a client failure as TV and
  movies (upstream logs Debug in all three).
- **One HTTP client builder**: `denkeeper_http::client_builder()` (crypto
  provider, proxy, `denkeeper/<version>`); MusicBrainz, AcoustID and
  cover art set their contact User-Agent over it. G3 amended.
- **No silent failures**: blocking work goes through
  `crate::blocking::run`, which logs a panic; free space is read on the
  blocking pool everywhere. A staged restore whose dry run setting can't
  be read waits: only SQLSTATE 42703/42P01 (a schema from before dry run
  mode) reads as off (D181).
- **Lint attributes**: the `#[allow]`s for lints that aren't enabled are
  gone (AGENTS.md: restructure, don't silence).
- **Helpers in their homes**: `command_queue::queued`, `ui::form`,
  `api::body::read_body`, `ui::format::format_bytes`, `credentials` (no
  longer under `ui`, so the API doesn't depend on the UI), and
  `MAX_FILTER_ROWS` in denkeeper-api. Four dead functions deleted. Named
  once: `minimum_free_space_bytes`, `RECENT_EPISODE_WINDOW` (14 days),
  `RELEASE_AFTER_CINEMAS` with `physical_release_date`, `page_frame::PAGE_SIZE`.
- **Tests**: the restore's lock timeout is `RestoreSetup::lock_timeout`
  (30 s; the lock test 1 s); the API tests prepare the spec once and
  cache validators; `every_operation_served_is_listed` checks that the
  API router serves no operation its `ROUTES` list misses.
- **Docs**: DECISIONS.md in number order with an index and "Amended by"
  lines; PROGRESS.md's counts.

## D209. Maintainability, second round: types and the database (2026-12-27)

- **States and events are types**: `TrackedState` (the tracked download
  state, a TEXT column with its CHECK, read as the enum, bound as its
  string), `HistoryEventType`, `MovieHistoryEvent` and
  `MusicHistoryEvent` (the PostgreSQL enums of migrations 23, 62 and 84,
  read and bound as themselves; filters bind `enum[]`; the archive's
  JSON keeps text labels, cast back in SQL), and one `DownloadProtocol`
  in denkeeper-profiles (the lowest crate the db, download and indexer
  crates share), re-exported where the two copies were. A stored client
  status is read back as `DownloadItemStatus`. API strings are the
  enums' `as_str()`, unchanged. Command names are consts
  (`commands::command_names`).
- **Columns once**: the tracked download and history readers each name
  their columns in one local macro (sqlx joins literals with `+`).
  `apply_poll` is two statements: the client view and state (20
  parameters, D206's rule kept), then the match, only when there is one.
- **Constraint names**: a violation's answer ("name taken", "already
  added") is chosen by the constraint's name (`denkeeper_db::constraint`;
  a db test checks every name exists), where it was by kind alone; a
  violation of another constraint is the database error. The three
  exclusion `save_error`s are one.
- **Database access** (STYLE.md): single statements take
  `impl PgExecutor`, multi-statement work `&mut PgConnection` with the
  caller's transaction; `delete_series_in` and `delete_movie_in` are
  gone.
- **The schema snapshot**: `crates/denkeeper-db/schema.sql`, generated by
  `tools/schema-snapshot.sh` from a migrated database and checked by the
  `schema_snapshot` db test, shows every table and function as the latest
  migration left it. Refresh it with `.sqlx/` after a migration.

## D210. Maintainability, third round: structure (2026-12-27)

- **The libraries' shared cores** (D200's way: plain parameters and
  function pointers, decisions and queries per library):
  `search/held_common.rs` (held releases: the split, the hold reasons and
  fallback, a grab's outcome, `HeldKey`), `downloads/poll_common.rs` (the
  three polls: history by download, a lost download's state, the row
  written, the steps after a poll as `PollHooks`), and the shows' queue
  removal through `queue_common::client_step` with one `ignored_data`.
  Kept as they were, now explicit: a client that can't be built answers
  400 in the shows' queue and 503 in the movies' and music's
  (`UnbuiltClient`); ignoring a download with no known item marks the
  shows' row ignored, the movies' and music's are left; music's "release
  gone" warning has its own words.
- **Domain logic out of the API**: movie file deletion
  (`import/movie_file_deletion.rs`, its own error), the version file
  deletion's error, cutoff qualities (`search/cutoff_unmet.rs`), movie
  removal (`movie_removal.rs`), Radarr's quality and language JSON
  (`movie_search/movie_json.rs`) and one blocklist row from a decision
  (`search/release_blocklist.rs`). The UI still calls domain functions
  directly for reads and a few writes (D30's in-process API is the rule
  for new pages).
- **Importers**: what two or three share is in `upstream_import/` (the
  sqlite reader, row values and types, per-table readers, the plan item,
  the log and error); each reader reads one table per function. Search
  no longer depends on import (`disk::free_space`,
  `ReleaseType::as_str`, `rejected_files`).
- **Registries**: the API router is per program and area
  (`api/router/{app,v5,v3,v1}.rs`), the UI's per area
  (`ui/ui_router/`); the route set was compared before and after. The
  commands register by area through a `CommandContext`; the series and
  movie commands are in `series_commands.rs` and `movie_commands.rs`; the
  start is named steps (`open_database`, `run_import_mode`, `serve`,
  ...), and a bad MusicBrainz URL in an import now logs a warning.
- Left: a cycle through `api` (routes call domain code that calls the
  API's provider kinds, naming rules and metadata field lists), and the
  importers with `import_job`. A crate split waits on those.

## D211. Maintainability, fourth round: tests (2026-12-27)

- **Shared helpers in two dev-only crates.** `denkeeper-fakes` holds
  the fake TMDB, MusicBrainz, Transmission, indexer and webhook servers.
  It has no workspace dependencies, so the lower crates' tests use it
  without a cycle; it replaces 23 `#[path]` includes. `denkeeper-test-support`
  sits on the server: `TestApp` (the one app builder), the API and page
  requests, one `Spec` (prepared once per binary), shared fixtures and
  `html`, which reads pages by element, so attribute order and
  whitespace don't break a check. Data that tests check stays in each
  binary.
- **No process-wide test hooks.** The covers root and the restore
  staging folder are `Folders` on the app state and the command
  context, built once at start from the config file's folder, the same
  folders as before. Each test gets its own temporary folder, so no
  test moves id sequences to keep clear of another's covers.
- **The four big suites are folders**: `tests/api_v5/`, `api_v3/`,
  `api_v1/` and `ui/` are each one binary with a module per area. The
  three longest tests are split into named parts, and each part replays
  the earlier requests it depends on. Sections whose steps read the state
  the step before left stay together.
- Test asserts: clippy's `missing_assert_message` doesn't look at test
  code. `assert_eq!` prints both values, so a message adds little;
  a bare `assert!` prints only its expression.

## D212. Data integrity, first round: files and downloads (2026-12-27)

From the data-integrity audit (2026-12-27), its findings that lose files
or downloads.
- **A downloads scan deletes only the release's own folder.**
  `DownloadedEpisodesScan`, `DownloadedMoviesScan` and
  `DownloadedAlbumsScan` delete the scanned folder after a move only when
  its own name gives the series, movie or artist every imported file went
  to, or it is the output folder of the download the scan names. A folder
  whose files were matched one by one (`/downloads`) stays, with whatever
  else is in it; files are still imported one by one (D68). Upstream's
  `ProcessFolder` imports nothing from a folder whose name gives no
  series (Sonarr `DownloadedEpisodesImportService.cs`, Radarr
  `DownloadedMovieImportService.cs`).
- **No delete after an import touches a download client's own folder**:
  a folder that is or holds a client's completed folder (category, label,
  directory, watch folder) or incomplete folder, as the poll stores them
  (D15), is never deleted, in all three libraries. Our own guard.
- **A deleted item takes only Denkeeper's grabs** (amends D188): a
  tracked download with `added` set, or a `grabbed` history row for that
  download and item. The poll title-matches every download a client
  lists; one it only matched stays when its item is deleted.
- **Unticking a library on a provider form removes only the copy the
  form showed** (amends D132): the form posts the ids of the other
  libraries' copies it rendered as linked. A copy the API linked a new
  one to (D129 to D131), or one linked since, is kept and the page says
  so.
- **Settings PUTs are partial**: every v5 settings PUT lays the sent keys
  over the stored resource (case ignored), as the v3 and v1 routes did,
  so a field left out keeps its value. Upstream resets a missing field to
  its type's default; a partial body turned the recycle bin off. The
  general settings take upstream's mask `********` for the password (no
  change) and the proxy, certificate and sign-in secrets (kept).
- **Unreadable settings never delete permanently.** Media management
  settings are read field by field when the whole doesn't read; a recycle
  bin that can't be read is a placeholder the recycle functions and the
  bin's cleanup refuse ("nothing deleted"). Unreadable backup settings
  still back up but delete no old backup; a retention under a day counts
  as a day.
- **A download of no upgrade waits for removal** (amends D8; the owner's
  design). When nothing of a download was ever imported and its files
  were skipped only as not upgrades (quality, revision or custom format
  score), it goes to `awaitingRemoval` instead of `imported`, and is
  never removed on its own by default: private trackers want seed time.
  The v5 and v3 queues show it as `importBlocked` with the reasons. The
  Activity page offers: import anyway (only the three upgrade checks
  passed over), remove now (with or without the data), remove later (on
  the client's seed goal, or after a number of days, stored on the row,
  carried out by the poll and planned in dry run). A health warning names
  downloads waiting over 7 days. A Download Clients option, off by
  default, removes new waiting downloads on the seed goal. A pack where
  anything imported is done, as before (D8). Shows and movies, versions
  included; music only skips files already imported. The seed goal is
  known only from clients with Remove Completed on (they report
  `can_be_removed` only then).
- **Library scans keep what they can't read** (amends D205): any read
  error under a series, movie or artist folder other than NotFound is
  logged and treated like a broken link: the records there are kept and
  nothing there is imported. Download listings fail on such an error, so
  a download isn't imported in part.
- **Music Library Import removes a spent folder only as it listed it**:
  a folder that can't be listed whole is never spent; the listed files go
  one by one, then the folders deepest first, each only while empty.
- **Metadata files never take a name another file holds** (amends
  D206): a metadata file whose new name is taken stays on its old name
  through later writes, which retry the move without overwriting; TV
  Kodi moves a recorded other extra at the new name aside first, as
  upstream; a release's file moved aside to `-orig` never replaces a file
  there (upstream's `MoveFile`).

## D213. Data integrity, second round: records and identity (2026-12-27)

From the data-integrity audit (2026-12-27), its findings that lose or
double records.
- **An episode TMDB re-creates keeps its row.** A refresh matches
  episodes on TMDB's id first; an unknown id then pairs with a stored
  episode TMDB no longer lists at the same aired season and episode
  number, as upstream's `RefreshEpisodeService` matches on numbers. That
  row takes the new id and keeps its history, monitoring, files and
  queue links; only what stays unpaired is added or removed. Each re-key
  is logged and reported.
- **A withdrawn display ordering gives way to one of its kind**: a
  returned episode group of the same type is displayed, else TMDB's
  aired order, with a warning and a report entry. Never a silent fall
  to aired order, which renames every file (D14).
- **An empty answer is not a removal**: the episodes of a season TMDB
  answers with no episodes, or all of them when the show comes back
  with none, are kept with their numbers, orderings and season rows,
  with a warning; the rest of the refresh applies. Upstream deletes;
  here history goes with the episode. A season dropped from the list
  while others answer is still a removal.
- **A series gone from TMDB** (its own 404) is marked `deleted` and the
  refresh fails, as upstream; nothing else is written, and the next good
  refresh sets TMDB's status again. A listed episode group answering 404
  is skipped and its stored ordering kept; a listed season answering 404
  still fails the refresh.
- **A new series' add choices wait for its first scan** (amends D18 and
  D153): refresh, then scan, then the choices, the SeriesAdd notice and
  the searches in one transaction, as Sonarr's `SeriesScannedHandler`;
  `existing` and `missing` now see the files on disk. A failed or
  skipped scan still finishes the add with the files as recorded.
- **A new artist's add waits for its folder's scan** (amends D177): the
  first RefreshArtist scans the new artist's folder inline (under the
  disk lock) instead of queueing it, then in one transaction sets the
  monitoring from the albums with files, queues the ArtistAdd notice and
  the MissingAlbumSearch, and clears the options only if still set, so
  two refreshes finish an add once (Lidarr's `ArtistScannedHandler`).
- **An album MusicBrainz merged keeps its row.** A stored album no
  longer listed whose releases now belong to a listed album, or whose
  own lookup answers a listed id, is re-keyed to it (MusicBrainz gives no
  old ids, so the releases' stable ids find it), keeping monitoring,
  release choice, files and history. When both are stored they are
  folded into one, Lidarr's way (`MergeEntity`): into the listed album,
  unless it has no releases (an empty copy an earlier refresh left).
- **A release moved to another album takes along** its tracks' history
  and the matching grab rows, its leftovers and the tracked download's
  link, not only its files.
- **RefreshAlbum deletes nothing that gained a file**: it locks the
  album, and the DELETE carries the "automatic, not local, no files"
  test; otherwise the album is kept and its notices rolled back.
- **Music Library Import refuses an empty or missing root** (an unmounted
  share) as the disk scans do (D93), so the review choices stay.
- **TV Manual Import leaves a version's files alone** (amends D186): a
  file recorded as a version's, or named with a version's ending, is
  left out of the series listing (and of folder listings when existing
  files are filtered), rejected otherwise, and refused as a main file,
  as movies do. Migration 139 (`episode_file_path_once`) keeps one path
  in one of `episode_files` and `episode_version_files`, as 125 does for
  movies; rows already doubled are left as they are.
- **Manual import into a chosen version** (amends D186: "Manual import
  stays the main version's" no longer holds). The UI's TV Manual Import
  picks a version per row, starting on the download's version, else
  Main, sent as the command's own `versionId` (the v5 resources are
  unchanged). A file imported into a version is judged against that
  version's files and named with its ending; one already in the series
  folder isn't recorded in place as a version's. Import notices name
  only main files. This is how a download waiting for removal (D212)
  goes in as another version. The page's Recheck still judges against
  the main version.
- Amended by D215: Manual Import's Recheck judges a row against its version.

## D214. Data integrity, third round: atomic writes and importers (2026-12-27)

From the data-integrity audit (2026-12-27), its findings that leave writes
half done.
- **An import item resumes from its step** (amends D194). Migration 140
  adds `import_items.step` (`staged`, `added`, `finished`) and
  `created_id`, the row the item made, written in the transaction that
  inserts the series, movie or artist and in the one that queues its
  first refresh. The writes between can run again (files already stored
  are skipped, a movie's file replaces its record, recorded track files
  are kept). An item at `added` goes on with its row, by id, not by a
  lookup. A TMDB or MusicBrainz failure after the row fails the item and
  keeps its payload; the next import of the same program carries such
  items into its run and finishes them. Before, a restart counted the
  item done as "already in Denkeeper" without its files or refresh, and
  Lidarr counted a failed refresh as done. The command line records no
  steps.
- **A run's items, report, stage and `ImportLibrary` push are one
  transaction** (`imports::stage_library`); a failure marks the run
  failed instead of leaving it at `settings` with its items.
- **What an import can't bring over as it is becomes a `WARNING` line**
  in its report (unknown languages and qualities, priorities outside 1
  to 50, custom format and auto tagging conditions without a type or
  body); a Sonarr file that can't be stored is a failure, not "left".
- **An album's add is one transaction**: the exclusions' removal, the
  album, its add flags and its refresh (`store_added_album` too, for the
  import lists and Library Import). A new artist's own add commits first,
  as in Lidarr.
- **An album's or artist's delete** writes its import list exclusion,
  the delete and the notice in one transaction, as series and movies
  already did; the exclusion only when something was deleted.
- **A poll leaves a grab made while it ran alone** (amends D15): it
  reads the database's clock before listing its client, and marks gone
  only rows tracked before then; its title match is written only on rows
  without a grab time, so it never replaces what a grab recorded.
- **A queue action during an import stands**: an import's outcome,
  waiting for removal (D212) included, is written only while the
  download is in the state and gone-ness the import read; otherwise the
  user's removal, blocklist, mark-failed or ignore stands and the outcome
  is logged. The import notice still goes (the files are in); music
  writes no import history for an outcome not written.
- **A failed TMDB lookup on a movie list's item fails that list's sync**
  (amends D161): recorded as a list failure with its back-off, its
  earlier items kept, and nothing cleaned. Radarr drops the item and its
  clean removes the movie. TMDB's "no such movie" is still a miss.
- **A provider bulk PUT is all or nothing** (amends D129): every edit is
  worked out first, an unknown id answers 404 (upstream's `Get(ids)`
  throws), then all are saved with their linked copies in one
  transaction.
- **The UI movie edit is whole or nothing** (amends D191): the title
  choice travels with the settings to the PUT as an in-process request
  extension (`MovieTitleChoice`, which no outside request can carry) and
  is saved in its transaction; a refused title refuses the whole edit.
- **A library import adds all its items or none** (amends D65), as
  Sonarr's `AddSeries` and Radarr's `AddMovies` do: every item is looked
  up and its path checked against the library and the other items, then
  all are stored in one transaction. An item already in the library is
  still refused (D65), where Sonarr skips it.
- Amended by D215: a bulk PUT runs each provider's after-save step.

## D215. Data integrity, fourth round: the low findings (2026-12-27)

The audit's (2026-12-27) low findings, each checked against the code
first.
- **Files.** A series version's rename holds DISK_ACCESS, as a movie
  version's does. A movie version can't be named as a quality, as a
  series version can't. A movie file's extras are recycled only once
  the file is gone (Radarr's `DeleteMovieFile`, then
  `MovieFileDeletedEvent`). A rename falls back from a hard link to a
  rename only where links can't be made (EXDEV, EPERM, EOPNOTSUPP,
  ENOSYS, EMLINK); other link errors fail the move. Each file a replace
  sets aside has its own numbered folder in `.replaced~`, so none is
  overwritten. Saving `config.toml` through a symlink writes the file it
  leads to and keeps the link.
- **Music files.** A scan follows links for extras as for audio, and an
  extra behind a broken or unreadable path keeps its record (as D212's
  track files). An artist's move repaths only its own files, not those
  of an artist nested in its folder. A folder move failing part way puts
  back what it moved (series, movies, artists, the recycle bin). A
  track's extras of one extension are numbered `.1`, `.2` on import and
  rename instead of overwriting each other (Lidarr overwrites). A
  symlinked track file is never retagged: writing through could change
  a seeding download (Lidarr writes through). A refresh's tag sync
  leaves a file tagged as another recording than its track. Showing
  Activity > Cleanup deletes nothing; leftover rows are pruned by the
  removal, only when nothing is at their path.
- **Dry run** (amends D178): a manual import of a file already in the
  library is planned and not done, like other manual imports; a track
  file of a gone artist folder keeps its row ("Delete file" planned); a
  movie list's clean plans "Remove from library"; a due mark-imported is
  planned without being claimed, so it is still due once dry run ends.
- **Queue.** A TV blocklisting removal that leaves the download in the
  client (ignore, change category) still removes it as failed handling
  does (Sonarr's `DownloadFailedEvent`), as movies and music did.
  Removing a held release takes the series' others only for the same
  episodes, else the same air date or absolute numbers; a title naming
  none matches only itself (upstream's empty lists match each other). A
  `failedPending` download without its grab shows upstream's "Unable to
  mark download as failed, no grabbed history available" as a warning.
- **Settings and providers.** A download client's save replaces only the
  shared settings the saved copy has (amends D130). The secret mask with
  nothing stored is no secret, never the mask. The clean library's
  `keepAndTag` tag can't be deleted while it tags (409, upstream's
  message). Secret inputs are `autocomplete="new-password"`. The v3 and
  v1 naming PUTs are partial, as D212's v5 settings. An unreadable
  recycle bin (D212) shows as empty in GETs, as a health warning and as
  "unknown" on System > Recycle Bin; a save naming it empty is refused
  while it can't be read, so a round trip never turns it off. A bulk
  PUT runs each provider's after-save step after its commit (amends
  D214). XEM mappings that name no episode keep the stored scene
  numbering (amends D77). Manual Import's Recheck judges a row against
  its `versionId` (amends D213).
- **Tests** write stand-in programs through a child process
  (`denkeeper_test_support::stand_in_program`), so none is busy when run.
- **Kept as upstream**: a changed known track file is deleted and
  reinserted by a scan, a replaced music file's row goes before its
  recycle, imported TV extras overwrite untracked files, an unmounted
  artist folder isn't scanned, a movie list answering an empty 200 is
  cleaned, upstream databases are read table by table, and a grab is
  sent before it is recorded. Also kept: stalled torrents aren't removed
  (D187), a season TMDB drops from its list is a removal (D213), rows
  doubled before migration 139 stay, an album delete removes no
  downloads (Lidarr removes none; D188 covers series, movies and
  artists), and a TMDB lookup error on a show list's item can't clean
  the show (its items are stored before any lookup). Albums don't
  move between two artists: each settles on the artist MusicBrainz
  credits first.

## D216. Reflinks before hardlinks, and hardlinks made reflinks (2026-12-27)

The owner's request: Denkeeper runs on Linux, and a reflink takes no
space, as a hardlink doesn't, while the library's copy is a file of its
own, so retagging or rewriting it never touches the copy the client
seeds. Upstream has none.
- **Use Reflinks** is Denkeeper's own Media Management option, off by
  default, stored as `useReflinks` beside upstream's options as Hardlinks
  Only is (D191). It is in none of the v5, v3 or v1 resources, whose
  PUTs keep it (they merge only their own keys).
- **While it is on, a file placed into the library is cloned first**
  (FICLONE through rustix's safe `ioctl_ficlone`; no unsafe): reflink,
  hardlink, copy for a torrent's hardlink-or-copy; reflink, copy with
  hardlinks off; reflink, hardlink under Hardlinks Only (a reflink takes
  no space either); hardlink, reflink, copy for a move. The clone is made
  under the import's `.partial~` name with the source's permissions and
  times, its size checked and synced; any clone error falls back to the
  next way (debug log). Library moves, the recycle bin and script
  renames are as they were. One helper, `import/reflink.rs`.
- **ConvertHardlinksToReflinks** (Denkeeper's own command, and a button
  on Media Management > Options while the option is on) replaces each
  recorded library file whose link count is above one by a reflink of
  itself: cloned beside it, owner and group kept where allowed, renamed
  over it; the download's file keeps its inode. A failure is logged,
  counted and left as it was; the first "no reflinks here" error on a
  filesystem skips the rest of it. "N files converted to reflinks, M
  skipped (K filesystems without reflinks), E failed". Dry run plans
  each file ("Reflink file").
- **Activity > Cleanup keeps the downloads Denkeeper reflinked** (amends
  D188): a reflink shares no inode with its source, so each one
  Denkeeper makes is recorded in `reflinked_sources` (migration 141): the
  source's device, inode and size, read before the clone, and the
  reflink's own device and inode, with its path. On import it is written
  in the import's transaction (extras and the conversion right after,
  logged on failure); a file placed at that path that isn't a reflink
  forgets the row. A download file whose device, inode and size match a
  row is the library's while a library file has the row's reflink
  identity (so through renames and moves within its filesystem) or the
  row's path is still there or out of reach. Only the removal POST
  forgets rows that protect nothing (D215: GETs delete nothing). A move's
  reflink isn't recorded: its source goes. Reflinks made outside
  Denkeeper aren't known.
- Amended by D221: Cleanup also keeps a download sharing blocks with a
  library file, so reflinks made outside Denkeeper are known.
- **The cost**: tools that judge torrents by their hardlinks (qbit_manage's
  noHL tag, cross-seed setups) see reflinked downloads as unlinked. The
  user guide warns, and the option stays off by default.
- Tests probe whether the build's target folder makes reflinks and
  assert the clone where it does, the fallback where it doesn't.
- Amended by D227: conversions recorded batch by batch, a file that is its own destination never cloned, EINVAL one file's failure, extended attributes kept.

## D217. Music library reset (2026-12-27)

The owner asked for a way to clear, all at once, the artists the
earlier, artist-first Library Import added, and then redo Music >
Library Import.
- System > Library Reset (`/system/libraryreset`), music only for now.
  It counts what goes and says what stays. Typing `RESET MUSIC` queues
  `ResetMusicLibrary`, Denkeeper's own command. No upstream has one.
- The command is exclusive and holds the disk lock. It refuses without
  the confirmation in its body (an API client naming it alone resets
  nothing), in dry run mode (its backup can't be written there, as D178
  refuses a restore), and while Library Import has albums queued or
  adding.
- A manual backup comes first. If it fails, or a dump was configured and
  not made, nothing is reset. With dumps off, the backup holds only the
  config and the page warns.
- One transaction, with the written tables locked against writers,
  deletes: artists, albums (releases and tracks), artist metadata, track
  files, extra and metadata file records, music history, blocklist, held
  releases, Library Import's albums and leftovers, and the downloads'
  artist and album links. It cancels queued artist and album commands
  and Library Import's jobs.
- Files, root folders, profiles, naming, import lists and exclusions,
  tags, settings, indexers, download clients, the downloads themselves
  (unlike D188) and `reflinked_sources` (D216: the files stay, and a
  re-import's move keeps their inodes) stay.
- No ArtistDelete notices; one info event records the counts.
- Amended by D225: the reset pauses music import lists and marks its downloads' files as still in the library.

## D218. WMA tags read, and a busy MusicBrainz waited out (2026-12-28)

Found on the owner's Library Import: a clean WMA album matched at 33%,
and identifying stopped again and again.
- `lofty` doesn't read WMA, so its files had no tags or durations and
  matched on file names alone. `music_import/asf_tag.rs` reads the ASF
  header's objects (Content Description, Extended Content Description,
  Metadata and Metadata Library, File and Stream Properties; at most 64
  MiB of header), mapped as TagLib maps them for Lidarr (`WM/AlbumTitle`,
  `WM/AlbumArtist`, `WM/TrackNumber` or the zero-based `WM/Track`,
  `WM/PartOfSet`, `WM/Year`, `MusicBrainz/...`). Every reader of tags
  gets them (imports and Library Import). Tags are still never written
  into WMA; retagging one logs that it failed, as before. Fingerprints
  still can't be made of WMA (no pure-Rust decoder).
- MusicBrainz answers 503 in busy spells. With the client's three quick
  retries spent, identifying stopped and the user had to press Go on.
  A transient error (5xx, 429, a network failure) now pauses 30 s, 1, 2,
  5 and 10 minutes, trying the same album again after each, before
  stopping as before with the album marked.
- Amended by D225: the retry after a pause reads its album again, and a write never overwrites a newer row.

## D219. Running tasks in the sidebar (2026-12-28)

The owner asked for Sonarr's sidebar activity: seeing that a search is
running.
- Every signed-in page ends its sidebar with the running commands (named
  as System > Tasks names them, with the command's message when set) and
  the queued count, linking to System > Tasks. An idle queue shows
  nothing.
- Housekeeping nobody watches is left out (none sets
  `SendUpdatesToClient` upstream): RefreshMonitoredDownloads,
  CheckForFinishedDownload, RemoveDeletedDownloads, MessagingCleanup,
  ProcessPendingReleases, CheckHealth, ArchiveLogFiles, ArchiveHistory,
  CleanUpRecycleBin; ImportListSync when the scheduler starts it. The
  `send_updates_to_client` column can't decide it: the API sets it for
  everything.
- One statement with a LIMIT, read in `require_viewer` for requests that
  render the sidebar (not `/events` or covers) and kept on the `Viewer`;
  a failed read shows the sidebar idle.
- Live as D29 allows: `GET /system/activity` sends the block alone, and
  the script fetches it again on the `commands` topic, over the page's
  one `/events` stream, now open on every signed-in page. Without script
  the block is as of page load.
- Denkeeper's commands post no progress while running (the message is
  written when they finish), so the block mostly shows names.
- Amended by D226: the sidebar's stream is closed in a hidden tab, and it fetches at most once a second.

## D220. Interactive search opens before its results (2026-12-28)

The owner: the click on interactive search seemed to do nothing until
the indexers had answered.
- The search pages' GETs answer at once with the page and a waiting
  results area. The page's script fetches the same address with
  `results=1`, which runs the search and renders the results area alone;
  `run=1` renders the whole page with its results, linked from a
  `<noscript>` (D29).
- The variants are the same routes, so `same_origin_navigation` (D192)
  still refuses cross-site requests; the script's same-origin fetch
  passes. A failed fetch says "The search failed; reload to try again".
- No results cache: each variant searches when asked, and a grab or
  blocklist still returns to the item's page.
- Amended by D226: the page's flags need the value 1.

## D221. Cleanup knows reflinks made outside Denkeeper, through FIEMAP (2026-12-28)

The owner reflinked their library's hardlinks with a command-line tool
before Denkeeper did it (D216), so Activity > Cleanup listed almost the
whole download folder: those reflinks have no record and share no inode.
- **A download file whose blocks on the disk are shared with a library
  file's is the library's.** Linux's FIEMAP says where a file's extents
  sit and flags the shared ones. Cleanup asks it, for a download file no
  inode or record keeps, about up to 8 extents from the file's middle (a
  large file can have hundreds of thousands; a tag rewritten at a file's
  start or end leaves its middle shared). Only if one of them is shared
  does it read every library file's sample the same way, once per list,
  and keep the download when a shared span overlaps one on the same
  device. The flag alone proves nothing: bcachefs keeps it after the
  other file goes (its `vfs/fiemap.c`, 1.39.7), so the addresses decide.
  Extents without a real address (inline, delayed, unknown) are skipped.
- **Where FIEMAP isn't answered** (tmpfs, ZFS, network shares) or the
  sample misses, the download is listed as before. A wrong overlap, such
  as bcachefs's per-device offsets matching across its devices, only
  keeps a download. A plain copy shares nothing and is listed, which
  comparing contents (the other way weighed) couldn't tell.
- **Unsafe code, once** (amends the Fixed decision "unsafe is forbidden
  workspace-wide"): rustix wraps FICLONE safely but has no FIEMAP, whose
  result has a variable length. `import/shared_extents.rs` holds the
  workspace's only `unsafe`: building rustix's `Updater` for
  `FS_IOC_FIEMAP` and the `ioctl` call, each with its SAFETY comment,
  over a `#[repr(C)]` header plus a fixed array whose length the header
  gives the kernel. Its tests pin the layout (32 and 56 bytes) and the
  opcode (`0xC020660B`). The workspace lint is `deny`, not `forbid`
  (which can't be lifted for one module), and the module states
  `#![expect(unsafe_code)]` with this decision as its reason: any other
  `unsafe` still fails the build.
- Tests: a download reflinked outside Denkeeper is kept and a plain copy
  listed, in the build's target folder where its filesystem makes
  reflinks; the overlap lookup; the layout.
- Amended by D227: spans keyed by the mount's superblock, so btrfs subvolumes share them.

## D222. An absolute-numbered title in a standard series' episode search (2026-12-28)

The owner's interactive search for episode 12 of a standard series (one
season, no absolute numbers from TMDB) turned down
`[SubsPlease] Show - 12 (1080p) [hash]` as "Wrong season".
- The parser, as upstream's, gives such a title season 0 as a
  placeholder, absolute number 12 and no episode number. Denkeeper
  matches it by aired position (`at_absolute`, D14) to 1x12, the episode
  searched, but upstream's `SingleEpisodeSearchMatchSpecification` then
  compares the title's seasons, `[0]`, with the searched season 1.
  Upstream doesn't get that far for a standard series without absolute
  numbers: it matches no episode.
- **Denkeeper judges such a title by the season it was matched to**, as
  upstream does for a title without seasons (`MappedSeasonNumber`), and
  doesn't take it for a season pack for its missing episode number. That
  the matched episode is the one searched is checked as before ("Episode
  wasn't requested"). Titles with a season and episode number, and anime
  searches, are judged as upstream.
- Setting the series to Anime is upstream's answer and still works.
- Test: the title accepted when matched to the searched season, turned
  down when matched to another or to none.
- Amended by D226: only a series with one regular season, and never another season the title names.

## D223. Cleanup opens before its list (2026-12-28)

The owner: clicking Activity > Cleanup showed nothing but the browser's
loading sign until the list was read, as interactive search did before
D220. Reading every client's downloads and walking their folders (and,
since D221, the library's shared blocks) takes a while.
- **As D220**: `GET /activity/cleanup` answers at once with the toolbar,
  the notice of a removal and the page's text, and a list area that
  says it is reading the download clients and folders. The page's
  script fetches the same address with `list=1`, which answers the list
  alone (`activity_cleanup_list.html`), and puts it in; `run=1` answers
  the whole page with its list, which the area links to for a browser
  without script. The filter, paging and pick links keep their
  addresses and open the same way.
- The script's loader is D220's, made to serve both: the area's
  `data-failed` gives its failure text, and the fragment's `data-count`
  the toolbar's count (the items on every page, not the rows shown).
- Tests: the plain page reads no client and points at `list=1`, with
  the link for no script; the fragment is the list alone with its count;
  the list's tests read `run=1`.
- Amended by D226: links of the page without script carry run=1.

## D224. Library Import lists the files a disk scan left unmapped (2026-12-28)

The owner: Library Import had listed 204 albums of a root folder,
identifying stopped on MusicBrainz's busy spells, and after Go on the
list was empty and Look at the folders found nothing. Their log: the
daily `RescanFolders` had read the root in between. Like Lidarr's, it
keeps every file it can't match as a track file of no track; the walk
left out every file `track_files` holds, so it found no album, and the
listing's sync forgot the albums and their identifications.
- **The walk leaves out only files of an album** (`album_id` set): a
  file of no track is exactly what Library Import is for.
- **An import that moves such a file forgets its old record**, in the
  same transaction that records it at its new path; it used to stay at
  the old path until the next disk scan forgot it. Imports from
  downloads and manual imports get the same.
- The files themselves were never touched: identifying again lists
  them, and asks MusicBrainz again for the identifications lost.
- Tests: a root whose files are unmapped track files is listed, one
  whose file is an album's is not; an add of such files leaves no record
  behind. Both failed before the change.
- Amended by D225: only a move forgets the source's record; a stale one at the destination goes.

## D225. Music audit fixes: in-place adds, unreadable folders, the reset's pauses (2026-12-29)

A behaviour audit of D216 to D224 (the owner: "Another behavior and
correctness audit"). The owner had reset their music library (D217) and
not yet added anything, so these came first.
- **A file already at its name is added in place.** A Library Import add
  (or any music import) of a file whose naming destination is its own
  path, or the same file under a spelling differing only in case, used
  to fail with "Failed to import track": every album already organized
  failed to come back after a reset. It is now recorded where it is: a
  record at that path is replaced keeping its extras, history and tags
  written, the album's other files holding those tracks replaced as in
  any import, never the file itself.
- **A folder the walk can't read keeps its albums.** The walk reports
  the folders it couldn't read whole (a failed stat or listing, an entry
  whose metadata fails; a link pointing nowhere is still passed over),
  and the listing's sync keeps the rows at or under them, the user's
  choices included, instead of forgetting them as gone. They are stored
  on the root folder (`unreadable_folders`), named on the page and in
  the summary. D224's wipe could happen this way too.
- **A search during a busy pause stands.** The retry after a pause
  (D218) reads its album again and goes on only if it is still pending;
  identification writes are guarded by the row's `updated_at`, so an
  older read never overwrites a newer row.
- **Records of no track (D224):** one at the destination whose file is
  gone is removed before the import records its file there (it used to
  fail the whole command on the path's unique key); the source's is
  removed only when the file was moved (a move, or a script that moved
  it), not by a copy or a link that leaves it.
- **The reset pauses music import lists.** A list sync every 5 minutes
  would add the artists again and search for albums on disk long before
  Library Import is done, so a warning can't help: the reset switches
  off automatic add on every music import list and marks it
  (`paused_by_reset`) in its own transaction; a CHECK keeps a marked
  list off. Music > Library Import says how many and turns exactly those
  back on with one button; nothing turns them on by itself, as there is
  no clean moment a Library Import is finished. Turning one on by hand
  clears its mark. TV and movie lists are untouched. The owner chose
  this over a warning.
- **The reset's downloads aren't offered as removed.** The reset marks
  the downloaded files whose track file it forgets
  (`download_files.unlinked_by_reset`); Cleanup counts them as in the
  library, and recording the download anew clears the mark. Re-linking
  them to the files Library Import adds was rejected: the history that
  named the imported paths is reset with the library, and Cleanup's
  inode, reflink and shared-block checks already keep a hardlinked
  download. A copied download stays off Cleanup until it is gone.
- Tests: an album at its names is added in place; a skipped album under
  an unreadable folder stays listed and skipped; a search during a pause
  is kept; a copy keeps its source's record and a stale one at the
  destination goes; the reset pauses exactly the music lists that were
  on, the button turns them on, a hand edit clears the mark; after it,
  the download counts as in the library.

## D226. Search and UI audit fixes (2026-12-29)

- **D222 only for a series of one regular season.** A title like
  `[SubsPlease] Show S2 - 03` parses as series `Show S2`, season 0,
  absolute 3; matched by id to a standard series of two seasons, its
  aired position is 1x03, and D222's reading accepted it for 1x03. In a
  series of several regular seasons (counted in scene seasons) an aired
  position can't tell a second season numbered from 1 apart from the
  first, so upstream's rule applies again ("Wrong season"); a title that
  names a season (`S2`, `Season 2`, `2nd Season`) is never taken for
  another. Continuous numbering in such a series needs the Anime type,
  as upstream. Open: RSS sync and import still place such titles by
  aired position (`denkeeper-matching`, D14).
  - Amended by D228: RSS sync and import read the season the title
    names too; `title_season` moved to `denkeeper-matching`.
- **The page's event stream closes in a hidden tab.** Since D219 every
  page held `/events` open, and over HTTP/1.1 a browser keeps about six
  connections to a host: with several tabs, a page's fetches waited
  behind the streams. It is closed while the page is hidden or left, and
  reopened when shown, each listener running once to catch up.
- **The sidebar fetches at most once a second.** The commands event
  doesn't say which command changed, so housekeeping can't be told
  apart; throttling is the change that needs no migration.
- **Cleanup without script:** on the page answered with `run=1`, the
  filter, pager and pick links carry `run=1`; the fragment's stay plain.
- **Interactive search's flags** turn on only with the value `1`, as
  Cleanup's.
- Tests: the two-season and season-named rejections, the scene-season
  count, the title's season marker; Cleanup's links with and without
  `run=1`; the flags' values.

## D227. Reflink audit fixes (2026-12-29)

- **Conversions are recorded batch by batch.** Converting hardlinks
  (D216) ran on one blocking task and recorded its reflinks only at the
  end: a restart, abort or lost lease left every converted file
  unrecorded (on ZFS, with no FIEMAP answer, their downloads were then
  offered for removal), and the blocking task outlived the command and
  its disk lock. It now converts at most 4 files (or reads 512 paths) per
  blocking task and records each batch before the next; a stopped run
  leaves at most one batch unrecorded and nothing runs past it.
- **A file that is its own destination isn't cloned.** With Use Reflinks
  on, an import whose source is its destination under another spelling
  cloned it, set the original aside and recycled it; it now hard-links
  as before D216, leaving the file untouched.
- **EINVAL is one file's failure.** Btrfs answers EINVAL for a single
  file (a nodatacow one against a datacow one); it no longer marks the
  whole filesystem as making no reflinks, unless 3 come in a row with
  nothing cloned on it in the run.
- **Btrfs subvolumes share their spans.** D221's index was keyed by
  `st_dev`, which differs per subvolume although they share one address
  space; it is keyed by the mount's superblock device
  (`/proc/self/mountinfo`, found through statx's mount id), falling back
  to `st_dev`. `f_fsid` was rejected: btrfs mixes the subvolume into it,
  and rustix doesn't expose it.
- **Extended attributes and ACLs are kept** by a conversion; one that
  can't be copied is skipped and logged, except the access ACL, whose
  failure leaves the file unconverted.
- **An offline library keeps its reflink records.** Cleanup forgets a
  record only when its library file is missing and the nearest folder
  above it that exists isn't empty (an empty mount point is an offline
  share, as D93's rule).
- Tests: batches recorded before the next and a stop ending the work; a
  destination that is the source not cloned; EINVAL counted per file;
  the subvolume keying; attributes kept; an empty mount point keeping
  its records.

## D228. The audit's last items: a title's season in the matcher, unmapped leftovers (2026-12-29)

- **A season named in the title holds its absolute number.** D226 kept
  search from taking `[Group] Show S2 - 03` for 1x03, but RSS sync and
  import go through `match_episodes`, which read absolute 3 as the third
  episode in aired order: such a release could be grabbed and imported
  over 1x03. When the parsed series title ends by naming a season (`S2`,
  `Season 2`, `2nd Season`; `title_season`, moved from search to
  `denkeeper-matching`), the number is that season's episode, as
  upstream's `GetAnimeEpisodes` reads a scene season's title; else the
  absolute number when it lies in that season (a group counting on from
  season 1); else nothing, never an episode of another season. An
  ordering without such a season (an absolute one) gives no reading, so
  the others decide. A series whose own title ends that way is read the
  same way; none was seen.
- **A leftover a disk scan recorded is still spare.** Cleanup offered a
  Library Import leftover (D198) only when no track file had its path,
  and the disk scan's record of a file of no track (D224) counted: such
  leftovers were never offered. Only a library file counts now, and the
  removal forgets the unmapped record with the file.
- Left as they are, with reasons: a multi-episode absolute release
  spanning two seasons is judged by its first (upstream does the same);
  a reflink record of an extra the library no longer tracks keeps its
  download while the file is there, and btrfs's compressed extents can
  make spans look shared (both only keep downloads); the reset's old
  cover folders go at the next artist refresh, since ids aren't reused.
- Tests: `Show S2 - 03`, `S2 - 15` and `S2 - 05` read in season 2 of a
  two-season series in every ordering kind and series type, and `S3 - 03`
  matching nothing; a leftover with an unmapped record listed and its
  record removed with it.

## D229. Settings > Metadata: one row per kind, a box per library (2026-12-29)

The owner: the page listed Kodi three times, Roksbox and WDTV three
times each, with nothing saying whose; it should work as indexers and
download clients do, one entry and a checkbox per library.
- Behind the page nothing changes: each library keeps its own consumer
  of each kind (D148), so `/api/v5`, `/api/v3` and `/api/v1/metadata`
  still list what Sonarr, Radarr and Lidarr would. They aren't linked
  as providers are (D129): they share no settings to keep in step.
- The list has one row per kind (Kodi, Plex, Roksbox, WDTV, Emby
  (Legacy)), with the libraries that have it and those it is on for.
- Its form has a box per library that has the kind (its `enable`), then
  each library's own settings under the library's name. Saving puts
  each library's consumer the form showed through that library's API;
  a library missing from the post is left alone. Any library's id opens
  the same form.
- The form has no Test button; `/metadata/test` stays in each API.
- `metadata_pages.rs` replaces the provider pages' metadata kind.
- Tests: the five rows, the one form from either library's Kodi, a
  save turning Kodi on for the shows and movies and not the music with
  each one's settings, and a kind only the posted library changes.

## D230. Sonarr's API v3 after all (2026-12-29)

The owner reopened D2: Ombi uses Sonarr's v5 only as an extension and
relies on v3 for the rest, so it doesn't work against v5 alone. Sonarr's
v3 is to be served (PLAN.md step 25). `/api/v3` is Radarr's (D98) and
the two v3 APIs share paths with other meanings, so they can't share
one path; the proposal is a prefix per program, for the owner to
confirm.
- Amended by D232: the owner confirmed the prefixes (2026-12-30), and
  v3 is served under `/sonarr/api/v3`.

## D231. Root folders imported from Sonarr are stored clean (2026-12-30)

The owner: adding a series failed with "Root folder '/mnt/Anime/' does
not exist" although the root folder was listed and its folders seen.
- Sonarr stores a root folder with a trailing slash. Radarr's and
  Lidarr's imports cleaned it (`disk::clean_path`); Sonarr's import
  plan didn't, so the folder was stored as `/mnt/Anime/`, while adding a
  series compares the clean path to the stored one.
- Sonarr's plan cleans it now, as the others do, and an existing one
  is matched clean.
- Migration 143 strips the trailing slash from the root folders already
  stored, unless the clean path is a root folder already (both are left
  for the user to remove one) or another row with the same clean path
  was cleaned first. Checked by hand on a database at migration 142:
  slashed rows cleaned, a clean twin left alone, `/` untouched.
- Test: Sonarr's slashed root folders planned clean, and one already
  here skipped.

## D232. Sonarr's v3 served by the v5 handlers (2026-12-30)

Sonarr's v3 (D230) is served under `/sonarr/api/v3` (and its feed under
`/sonarr/feed/v3`); every API is also under its program's prefix, so
`/sonarr/api/v5`, `/radarr/api/v3` and `/lidarr/api/v1` are the plain
paths. Bare `/api/v3` stays Radarr's.
- v3 and v5 are one resource model with renames, so v3 has no handlers
  of its own: each v3 route forwards the request, in process, to the v5
  route for the same resource (`config/*` is v5's `settings/*`,
  `notification` its `connection`), converting where the versions
  differ and pointing `Location` back under v3. The key is checked once,
  on the v3 path; the limited key (D199) has no v3 routes.
- Conversions: a series names upstream's one deprecated language profile
  (`languageProfileId: 1`, and v3's `languageprofile` routes serve it as
  upstream's stub does); a missing `seasonType` is `official` and a
  release profile's missing grace period 0, as upstream's v3 `ToModel`;
  v3's one `indexerId` is v5's `indexerIds`; queue items, releases and
  media info get v3's fields; quality definitions v3's sizes; the paged
  exclusions are paged from the list; the episode and remote path
  mapping updates answer 202, as every v3 update does.
- Most of the v3 spec's resources allow no extra fields, so every
  successful answer is pruned to its v3 response schema, read from the
  vendored spec, rather than by a list of v5's additions per resource.
- ASP.NET matches a route's literal segments in any case and with a
  trailing slash, and `RestPutById` is `{id:int?}`; Ombi relies on all
  three (`PUT /api/v3/series/`, `/api/v3/Episode/`). v3 paths are put in
  their route's spelling before routing (parameter values keep their
  case), and each update also takes `PUT` on the bare resource with the
  id from the body.
- Tests: `tests/api_sonarr_v3/` checks the served routes against the
  spec both ways and every answer against it, and follows Ombi's calls
  (read from its public source): status, profiles, root folders,
  lookup by TVDB id, add, episodes, a search and the season pass.
- Amended by D233: a v3 series update never changes the season type,
  as upstream's `UpdateSeries`; the `official` default is for adds only.

## D233. Audit 2026-12-30, first round: urgent fixes (2026-12-30)

The owner asked for audits of performance, the UI on desktop and mobile,
data integrity and security (findings P, V, I, J, S), and approved five
rounds in order. This is the first.
- **A v3 series update keeps the season type (I1).** D232 filled in
  `seasonType: official` for v3 updates too, so Ombi updating a series
  it already had (another season requested) switched its display
  ordering to aired order, renumbering episodes and renaming files.
  Upstream's v3 `UpdateSeries` never changes it; the v3 update now drops
  whatever season type it is sent.
- **A series update keeps what it leaves out (I6, the owner's choice).**
  A v5 or v3 body without `seriesType`, `monitorNewItems` or
  `seasonType` keeps the stored value, where upstream resets the first
  two to their defaults: a client with an older model (Ombi) must not
  change what it doesn't know.
- **Cleanup offers no folder it doesn't own (J1, J2).** A qBittorrent
  category without a save path of its own, a SABnzbd category without a
  folder and an NZBGet category without its folder appended reported the
  shared folder they fall back to as their completed folder, so Cleanup
  listed every other category's folder, other programs' downloads and
  the temp folder as leftovers, and Clean All deleted them. Those
  clients now report no completed folder, as `ClientFolders` always
  said. A leftover is also never an entry that is or holds a client's
  configured folder, nor the output folder of any download Denkeeper
  ever tracked for that client (a usenet client lists only its last 60
  jobs), and qBittorrent's `.!qB` names are read as their torrent's.
  Removed leftovers go to the recycle bin (deleted only without one), as
  a deleted series' folder does.
- **The database password stays off the command line (S1).** A
  `password=` parameter in the database URL (the form docs/install.md
  shows) went to pg_dump, pg_restore and psql in `--dbname`, readable in
  the process list; it now goes through `PGPASSWORD` as the user part's
  did. Found with it: a socket URL (`postgres:///db?host=...`) has no
  host, which the URL crate's password setter refuses, so database dumps
  and restores failed with "the database URL can't be read" on every
  socket install; the password is cleared only when there is one.
- **The generated first password is printed, not logged (S2).** It went
  through tracing into the log files and the database log, which the API,
  the log pages and every backup carry. It is printed on standard error
  (the journal) now, with a log line saying where. The example unit sets
  `UMask=0027`, so logs and backups are no longer world-readable.
- `url_base` and the program prefixes: the prefixes come after the base
  (`/sonarr/sonarr/api/v3` with `url_base = "/sonarr"`); docs/usage.md
  says so. Not changed: the base is the whole site's, so the prefix can't
  be both.
- Tests: Ombi's v3 update without `monitorNewItems` and with a season
  type the series lacks keeps both; a v5 update without the three fields
  keeps them; the three clients without a folder of their own report
  none; leftovers holding the temp folder, known to Denkeeper or
  unfinished qBittorrent files aren't offered, and removed ones reach
  the bin; a `password=` parameter and a socket URL.

## D234. Audit 2026-12-30, second round: data integrity (2026-12-30)

The second of the five rounds D233 opened: data deleted too early or
by the wrong part.
- **A rebuilt download remembers its import (I2).** A tracked download's
  files records go with its row when the client is deleted, or when the
  row is forgotten 30 days after the client stopped listing it. If the
  client lists it again (a client added back, a torrent re-added), the
  new row knows no import, and Cleanup offered a seeding download whose
  files are in the library as "Never imported". A download with no
  files records whose import the history shows (`downloadFolderImported`
  for shows and movies, `trackFileImported` for music, by download id)
  now counts as imported and in the library, as a reset's unlinked files
  do: off the list.
- **RefreshArtist locks the albums it deletes (I3).** It read which
  albums to remove, then deleted them, without a lock, so a file an
  import linked to one meanwhile could be lost with it (the delete's
  `NOT EXISTS` sees only committed files). The candidates' rows are now
  locked first, in their own statement, as RefreshAlbum's
  `lock_deletable_album` does: the import's link waits, or the refresh
  waits for the import and keeps the album.
- **The run purge keeps half-added items (I4).** Starting an import run
  deleted runs finished over 30 days ago with their items, before the
  new run carried on the items an earlier run left half added (D214):
  a series made but not refreshed or given its files stayed that way. A
  run holding one is no longer purged.
- **An empty XEM name list changes nothing (I5).** XEM answering
  `/allNames` with no series cleared every series' scene titles at its
  next refresh and was cached three hours. It is refused as upstream
  refuses an empty mapping list, keeping the cached names (or none, as
  when XEM is unreachable). Replacing a series' titles is one
  transaction now.
- **Download client folders are kept like library folders (J3).** The
  recycle bin is refused when it is or holds a client's completed or
  incomplete folder (as its last poll stored it; `DownloadClientFolderValidator`,
  not upstream's), and the bin's cleanup refuses to run when one is
  inside it; a deleted series', movie's or artist's folder that is or
  holds one stays, and a move never goes into or over one.
- **Manual file deletes wait for disk work (J4).** Deleting episode,
  movie or track files through the API or the pages takes the disk lock
  (D181), so it never runs beside an import replacing the same file.
- **A download client an indexer names can't be deleted (I7, the owner's
  choice).** The foreign key unpinned the indexer silently (`SET NULL`),
  so its grabs went to whichever client came first; upstream fails the
  grab instead. The delete is now refused with 409 naming the indexers,
  through the API and the page, which checks every linked copy first so
  none goes while another is refused.
- Tests: a rebuilt download with a history import isn't "Never
  imported"; an album given a file while its artist refreshes keeps it;
  a half-added item of a run finished 40 days ago is still finished; an
  empty XEM list keeps the titles; a bin at or above a client's folder is
  refused; deleting a client an indexer names gets 409 from the page and
  the API.

## D235. Audit 2026-12-30, third round: security (2026-12-30)

The third of D233's rounds: what endpoints let through, what leaks, and
the headers.
- **Nothing is cached or sniffed unless it says so (S3).** API answers
  carry API keys and settings, and the backup and log downloads carry
  everything; none set `Cache-Control` or `X-Content-Type-Options`. An
  outer layer now adds `no-store` and `nosniff` to every response that
  sets neither (upstream sends `no-cache, no-store` on its API). Covers
  and static files keep their own caching.
- **An unreadable forwarded address is no one's (S4).** A trusted proxy's
  `X-Forwarded-For` hop that isn't an address left the client as the hop
  before it, usually the loopback proxy, which "Disabled for local
  addresses" lets in. The client is unknown now, so not local (ASP.NET,
  upstream's, keeps the proxy's address). A proxy that sends no
  `X-Forwarded-For` at all still makes every visitor the proxy;
  docs/usage.md says the header is needed.
- **More secrets are masked (S5).** Headphones' API key, a Discord
  webhook's URL (it holds the webhook's token) and a webhook's header
  values went out in the clear, as upstream sends them. They are masked
  now; a masked header value keeps the stored value of the header with
  its key.
- **A masked secret never goes to a new address (S6).** A save that
  keeps a masked password or key while changing `host`, `baseUrl`, `url`
  or `server` kept the stored secret, so an edit could send it to
  another server (a test runs at once). Such a save now keeps none: the
  secret has to be typed again. Not upstream's.
- **The calendar's feed links use the limited key (S7)** when one is set
  (D199): the links go into calendar apps and their sync services.
- **More pages refuse other sites (S9).** As D192 did for the
  interactive searches, the GETs that start outside work refuse another
  site's navigation: the add pages (their TMDB and MusicBrainz lookups),
  the import pages (folder scans), Cleanup (it lists every client) and
  Wanted > Manual Import. Typed addresses and Denkeeper's own links pass.
- **Going back never leaves the site (S10).** The queue's redirect back
  to the referring page took a `//host/...` path with no URL base; it
  now goes through the sign-in's return check.
- **Sonarr v3 reads at most 16 MiB of a request (S11)**, down from
  256 MiB, which every read buffered whole; responses keep the larger
  bound.
- **Not changed: slow headers (S8).** hyper's 30-second header timeout
  needs a timer, which `axum::serve` doesn't give it, so a client can
  hold a connection by sending its headers slowly. Fixing it means
  serving through hyper-util directly, a new dependency, which starts as
  an issue (AGENTS.md); the reverse proxy in front (the deployment's
  fixed decision) already times such clients out.
- Tests: API answers and `/ping` carry both headers; an unreadable hop
  leaves the client unknown (the unit test that pinned the proxy's
  address now pins this); masked pairs keep their values by key, and a
  new host keeps no masked secret; the feed links carry the limited key;
  the newly guarded pages refuse a cross-site GET; a `//host` referrer
  isn't gone back to.

## D236. Audit 2026-12-30, fourth round: performance (2026-12-30)

The fourth of D233's rounds.
- **The UI hears of command changes only (P5).** `commands_ui_notify`
  fired per statement, rows or none: the lease recovery's empty update
  every five seconds and each heartbeat (which moves only
  `lease_expires_at`) made every open page refetch its activity. Two
  transition-table triggers replace it (migration 144): an insert
  notifies when it added a row, an update when a row changed more than
  its lease time.
- **The movie pages read less (P1).** The index asks the API without
  covers on disk (`excludeLocalCovers`; it shows only the remote
  poster), one file check less per movie. Manual import's movie list
  reads the rows for their names instead of every resource with its
  files and scoring. The index still builds full resources: custom
  filters read their fields, and `isAvailable` is the API's rule.
- **One artist's lookup reads one artist (P2).** `artist?mbId=` loaded
  every artist's next and last albums for the one it answers.
- **Music searches read only what they found (P3).** The artist and
  album lookups and `search` loaded every artist and album to mark the
  hits already in the library; they now read the stored hits and their
  artists.
- **Track file folders use an index (P4).** The prefix tests on
  `track_files.path` (an artist's rescan, a move, folder albums) scanned
  every track file: the `UNIQUE` b-tree can't serve a prefix under the
  database's collation. An SP-GiST index (migration 145) serves `^@`,
  which the queries use now (`starts_with`'s operator; the function
  itself isn't indexable in a generic plan, which a check confirmed).
- **Not changed:** the two listeners' pool connections (P6; the pool's
  size is set in the config), the per-request sign-in reads for covers
  (P7; covers are cached a day), the remaining small linear scans (P8,
  P9, P12) and per-series RSS judging (P10), low findings not measured
  and left for now, the v3 re-parse (P13, accepted in D232), and
  compression in the nginx example (P11): JSON answers carry API keys,
  and compressing secrets beside request-chosen text over TLS invites
  BREACH-style guessing.
- Tests: an empty lease recovery and a heartbeat notify nothing, an
  added, started or finished command does.

## D237. Audit 2026-12-30, fifth round: the UI on desktop and mobile (2026-12-30)

The last of D233's rounds: every page looked over at 1440 and 390
pixels wide, in a sandboxed copy of a real library without network.
- **Nothing widens the page (V1, V2, V13).** The backup, status, library
  reset, quality, profile and library import tables scroll inside their
  own box like the others; long messages and file names keep a readable
  width instead of a column one word wide.
- **Less above the content on a phone (V3, V4).** The dry-run banner
  keeps its label and link; the toolbar is one row that scrolls sideways
  instead of two or three rows.
- **Episodes fit (V5):** the episode table drops the air date on a phone,
  so status and actions stay on screen.
- **Touch targets (V6, V7):** icon buttons are 32 pixels (40 on a phone),
  monitor toggles take taps around them, and buttons, inputs and sidebar
  links grow to 40 pixels or more on a phone.
- **Unmonitored rows are muted, not faded (V8):** their text takes the
  muted colour, so badges and links keep their contrast; posters and
  cards keep the fade.
- **The phone's drawer (V9):** the menu button says whether it is open,
  a scrim behind it or Escape closes it, and its links leave the tab
  order while closed.
- **Labels name their controls (V10)** in every provider, metadata,
  custom format and auto tag form.
- **A new profile offers a cutoff (V12):** with no quality allowed yet
  every quality is listed, where the list was empty until a save.
- **The calendar on a phone (V14, V15, V16):** days stack with their
  names, empty days are left out, titles take two lines (all on a
  phone) instead of a dozen characters, the special mark is readable,
  and movies and albums drop the agenda's empty time column.
- **An A–Z bar on the series index (V17, the owner's choice over
  paging):** sorted by title, each letter jumps to its first series in
  every view; letters with none are greyed.
- **Events (V18)** keep the message readable beside the time.
- **Controls outside a form field (V19, V20)**, such as Add Version's,
  the row selects and the file input, look like the rest. Buttons keep
  their label on one line (V21); a disabled one looks it, so "Cancel
  Queued (0)" is no red call to action (V22); naming examples wrap
  (V24).
- **Not changed:** errors beside their fields rather than at the top
  (V11; the API's failures name properties, not the form's inputs), and
  the remaining low findings (V23, V25 to V30: link colours, heading
  styles, several primary buttons, upstream's help texts, the episode
  page's actions, an empty movie toolbar).
- Tests: the A–Z bar's letters and anchors; the auto tag form's two
  exact markup checks now include the control id.

## D238. Sonarr v3 reports `/sonarr` as its URL base (2026-12-30)

- Found by the owner: Ombi, given the base URL `/sonarr`, said "We could
  not connect to Sonarr!". Ombi's test (TesterController, `Sonarr`)
  passes only when `system/status`'s `urlBase` equals the base URL it
  was given; Sonarr's v3 reported Denkeeper's own `url_base` (empty by
  default), so it failed although every call worked.
- Sonarr's v3 lives under `/sonarr` (D230), which is the base a client
  is given, so its `system/status` reports `url_base` followed by
  `/sonarr`: `/sonarr`, or `/x/sonarr` with `url_base = "/x"` (the base
  URL usage.md already tells Ombi to use). API v5 still reports
  `url_base` alone.
- Tests: Ombi's flow checks `urlBase` is `/sonarr`.

## D239. A display ordering the user chose decides between readings (2026-12-30)

- Found by the owner: a series TMDB airs as one 60-episode season, with
  two episode groups ("Seasons" 24/24/12, "Cours" 4 x 12). A scan left
  `Season 03/... S03E01 ...` unmatched: the aired order can't read it,
  and the groups read it as episodes 49 and 25, so the choice fell to
  the first ordering (D21), which is ambiguous, and scans never link an
  ambiguous file (D14). Nothing in the UI could pick a group.
- Owner's choice: the series Edit page gets **Episode Numbering**, the
  display ordering, picked by kind as v5's `seasonType` (orderings of
  one kind share an option, named together). It is shown when a series
  has more than one kind.
- In matching, a displayed ordering other than TMDB's aired order is a
  choice, not a default: when readings differ and no episode title
  settles it, its reading is taken as `ChosenOrdering`, which is not
  ambiguous, so scans, imports and grabs act on it. Nothing displays
  another ordering unless asked: the add and edit `seasonType`, or a
  refresh standing in a group of the same kind for a withdrawn one
  (D213). The aired order displayed stays only a
  default (`DisplayOrdering`, ambiguous), as before.
- Not done: the track record of the series' other files (D14's
  evidence list) still doesn't decide; the owner chose the explicit
  pick. Changing the numbering doesn't rename existing files; Organize
  does.
- Tests: matching's chosen group settling `S03E01` (and the aired order
  leaving it ambiguous), the DVD order displayed now deciding; the Edit
  page offering a group with its shape and saving it.

## D240. Manual Import's Recheck keeps the listed size (2026-12-30)

- Found by a user: after Recheck every row's size read 0 B. The pages
  took the size from the reprocess answer, and Radarr's and Sonarr's
  `ManualImportReprocessResource` has none (the vendored specs agree).
- The size the listing showed now goes back with each row as a hidden
  field and is shown again after Recheck, on the series and the movie
  pages. Nothing stored the wrong size: imports read it from the disk.
- Tests: the movie page's listing carries the size and Recheck keeps it.

## D241. Media info from ffprobe, when installed (2026-12-30)

- A user's files imported as Unknown quality and language although the
  video said 1080p. Sonarr and Radarr read media info with ffprobe
  (FFMpegCore); Denkeeper read none (D28).
- ffprobe is an optional outside program, not a library: found on `PATH`
  at startup and run as a child process, so Denkeeper stays pure Rust.
  Without it nothing changes. System > Status says whether it was found.
- It is run as upstream runs it (`-show_format -show_streams`, a larger
  probe when no stream has a channel layout, the first frame of PQ video
  for its HDR side data), with a two-minute limit; disc images and
  playlists (`.img`, `.iso`, `.vob`, `.m3u`, `.strm`) aren't read.
  Its answer becomes upstream's `MediaInfoModel` (schema revision 16),
  kept in the file row's `media_info` column, which was there unused.
- Imports, Manual Import and disk scans read the files they judge. As
  upstream (`EnableMediaInfo`), a file already in the library is read
  only with Analyse video files on; a download's files always are.
- Quality: upstream's `AugmentQualityFromMediaInfo`. The video's width
  and height give the resolution (3200 x 2100 and up 2160p, 1800 x 1000
  1080p, 1200 x 700 720p, 1000 x 560 576p, else 480p), with media info's
  confidence, above the names'. A source the container title names
  replaces the names' source. The quality is the one with that source and
  resolution (`FindBySourceAndResolution`).
- Language: upstream's `AugmentLanguageFromMediaInfo`, last and winning:
  the audio streams' ISO languages, leaving out commentary tracks, when
  any is a language upstream knows.
- Manual Import's Recheck keeps the quality the row names, as Radarr's
  `ReprocessItem` does; the first listing uses media info.
- Not yet: naming tokens, the APIs' `mediaInfo` (still null), reading
  files already stored, and samples by runtime. The Sonarr and Radarr
  database imports don't copy upstream's model.
- Tests: the model from ffprobe's JSON (streams, HDR formats, bit depth),
  the probe against stand-in programs, quality and language aggregation,
  and a movie disk scan with a stand-in ffprobe, with Analyse video files
  on and off.

## D242. Library Import's adds wait out a busy MusicBrainz (2026-12-30)

- Found by the owner: many confirmed albums ended "Not added" with
  MusicBrainz's 503. The logs show busy spells of 7 to 37 minutes. The
  client retried three times, and MusicBrainz's `Retry-After: 1`
  replaced its 1, 2, 4 s backoff, so a request gave up within seconds.
  Identifying already paused for busy spells (D218); adding didn't.
- The client waits the longer of the backoff and `Retry-After`, so the
  header can lengthen a wait but not shorten it. It still retries three
  times: more retries would hold every MusicBrainz caller (refreshes,
  searches, the API) for a minute, and the tests' fakes use the real
  backoff.
- Adding pauses instead: a busy or unreachable MusicBrainz (5xx, 429, a
  network error, `is_transient`) while the album or its artist is looked
  up, before anything is written, tries the same album again after 30 s,
  1, 2, 5, 10, 15 and 20 minutes, about 55 minutes in all. Past the last
  pause the run stops and the album, with the rest, stays queued:
  queued albums are added at the next start (D198's resume) or with the
  page's Add button, which counts queued albums no add is working on. Other MusicBrainz errors fail the album as
  before.
- Identifying keeps D218's 18 minutes; the longer adds wait for the same
  spell, and a stopped identification is picked up with "Go on".
- Tests: the wait rule, and an add through 503s: past the pauses it stays
  queued with no file moved, then is added after a pause.

## D243. Scans move files an earlier numbering linked (2026-12-30)

- Found by a user: after choosing a numbering (D239), half a series'
  files sat on the episodes TMDB's aired order reads their names as.
  They had been matched before the change, and a scan never looks again
  at a file it has, so the episodes they belonged on showed Missing and
  the files meant for the taken ones were left out.
- A scan now reads each stored file's name again (the main version's;
  extra versions' files keep their links). A file moves when its name
  matches other episodes without doubt (not ambiguous, as for new files)
  and the episodes it holds are another ordering's reading of the same
  name: an earlier numbering linked it, not the user. A file on
  episodes no ordering reads its name as was placed by hand, in Manual
  Import, and stays.
- A move that would leave an episode with two files isn't made, nor the
  moves that clash with the files kept that way; Manual Import settles
  them. Moves are made in one transaction, all old links removed before
  the new ones are added, so files may trade episodes. Only the links
  change, nothing on disk, so dry run mode (D178) records them as it
  records a scan's new files. The files then left out are added by the
  same scan when their episodes are free.
- Changing the numbering in the series' edit (the API, so the UI too)
  queues `RescanSeries` for the series. Sonarr has no such choice;
  `RescanSeries` is its scan.
- Tests: two files linked by the aired order trade episodes after a
  story order is chosen, one placed by hand stays, a scan under the
  aired order moves nothing, and saving the same numbering queues no
  scan.

## D244. Manual Import from the series page (2026-12-30)

- Found by a user: a series whose files TMDB's orderings read
  differently (an OVA a story-order group puts between episodes 4 and 5)
  had 05 to 13 left unmatched, as D14 and D239 mean, but the series page
  had no Manual Import to settle them; movies and music have one.
- The series toolbar gets **Manual Import**, opening
  `/wanted/import?seriesId=`: v5's `seriesId` listing, the series'
  stored files and the folder's others. As on the movie page, a file
  already stored starts unchecked; one left out starts checked when
  nothing rejects it. Recheck and Import keep the series.
- Not done here: picking the aired order on the Edit page wasn't yet a
  choice (D239); D246 made it one.
- Tests: the series page links it, the listing offers the file left out
  checked and the stored one unchecked, and the form keeps `seriesId`.

## D245. Library Import's actions come back to the row (2026-12-30)

- Found by the owner: every Confirm on Music > Library Import came back
  at the top of the page. Each action is a form post answered with a
  redirect (no JavaScript, D29), which had no fragment.
- Each album row now has an anchor (`album-<id>`) and carries the id of
  the row above it. An album's action redirects to that row, which is
  still listed when the album acted on leaves the filter, so the next
  album to review is just below; the first row's goes to the table
  (`#albums`). Root folder actions still come back to the top.
- Tests: the first row's Confirm comes back to the table, a later row's
  Leave out to the row above, which has its anchor.

## D246. The aired order can be picked; ambiguous rows keep their reading (2026-12-30)

- Found by users: series whose names carry only a number (`- 07`) and
  that TMDB also numbers in a story-order group were left unmatched, as
  D14 and D239 mean, with nothing to settle them for good: the aired
  order was only ever a default. Manual Import's rows for them had empty
  Episodes boxes, so every number was typed by hand.
- `series.numbering_chosen` records that the user picked the Episode
  Numbering. Matching's `OrderingData.is_chosen` is the displayed
  ordering when it isn't the aired order (D239, unchanged) or when the
  series' numbering was picked; a chosen ordering's reading is
  `ChosenOrdering`, not ambiguous.
- The Edit page's picker starts on **Not picked** (the aired order, not
  chosen) and offers the aired order itself as a pick. It sends
  Denkeeper's own `numberingChosen` with the PUT; a v5 client leaving it
  out picks a numbering by changing `seasonType`. A pick newly made
  queues `RescanSeries`, as a changed numbering does (D243). Going back
  to Not picked moves nothing.
- An ambiguous file's rejection keeps the default's reading as its
  episodes and names each numbering's reading ("1x02 by the aired order,
  1x01 by Story"); only approved decisions are imported, so nothing acts
  on it. The series' Manual Import (`seriesId`, D244) judges the files
  the scans left out as a folder's are, so those rows show why and what.
- Tests: matching's picked aired order is a choice; the UI flow, from a
  file left unmatched with its reading shown on Manual Import, through
  picking the aired order (stored, a scan queued, the file linked), to
  Not picked again leaving the link.

## D247. Library Import's album actions act in place (2026-12-30)

- Found by the owner: after D245 each Confirm still reloaded the page,
  which flashed and jumped back to its row.
- A submit button marked `data-inline` inside a live section (D29's live
  refresh) posts its form with `fetch` instead: the server answers as
  before (a 303 to the page, or the page with an error), and the script
  swaps in the answer's live section and its `data-inline-messages`
  block (notice and error), as the live refresh swaps the section. Fields
  the user changed but didn't send keep their values, other than the
  acted-on row's; the address takes the answer's, without the fragment.
  On a failure the page reloads. No WebSocket or new endpoint: the same
  form post, so without script it works as D245 says.
- Library Import's album buttons (Confirm, Add as a local album, Leave
  out, Include again, Search, and Enter in a search field) are marked;
  the root folder's (Look again, the bulk confirms, Add) reload.
- Tests: the markup (which buttons are marked, the messages block). The
  script was checked in headless Chromium against a stand-in server: one
  POST with the action, no reload, the row and notice updated, another
  row's unsent choice kept. No browser test runs in the suites.

## D248. An absolute number several episodes hold reads nothing (2026-12-30)

- Found by a user: a four-season series named by number alone
  (`[Group] Show - 01 [1080p]`) and with no TMDB episode groups was left
  unmatched. Manual Import's reason (D246) said "1x01 by the aired order,
  1x01 2x01 3x01 4x01 by Scene (XEM)": XEM's scene numbers for it start
  again each season, so the scene ordering read absolute 1 as every
  season's first episode, the readings differed, and the default's
  choice was ambiguous.
- Upstream's `GetAnimeEpisodes` drops a scene absolute lookup that finds
  more than one episode ("Don't allow multiple results without a scene
  name mapping") and falls back to the plain absolute number. Matching's
  `at_absolute` now does the same: an ordering's own absolute number
  held by more than one episode reads nothing (the parts of one episode
  still read together), so that ordering doesn't read the release and
  the others decide. Upstream's scene season lookup by release title is
  not ported here.
- Test: a scene ordering numbering each season from 1 leaves `- 02` to
  the aired order, agreed, not ambiguous.

## D249. A group of specials alone doesn't compete in matching (2026-12-30)

- Found by a user: `Show - S01E01` to `S01E05` were left unmatched
  while 06 to 24 linked. Manual Import's reason (D246): "1x01 by the
  aired order, 0x02 by OAD Limited Edition Blu-ray (Japan)". That TMDB
  episode group (type DVD) holds five specials only, the OADs, laid out
  as its own season 1, so its `S01E01` to `S01E05` were OADs and the
  readings differed.
- An ordering every episode of which is a special in TMDB's aired order
  no longer reads releases in matching, unless it is the displayed
  ordering (picked on the Edit page, D239). Its season 1 is an OAD only
  by its layout; a group that also holds regular episodes (a story
  order placing an OVA among them) still competes as before.
- Test: an OAD group leaves `S01E01` to the aired order, agreed; picked,
  it reads it as its OAD.

## D250. Simple buttons act in place (2026-12-30)

- Found by the owner: clicking an episode's monitor toggle reloaded the
  page, which jumped to the top and collapsed the season (the seasons'
  `<details>` are rendered by the server). The owner: buttons for simple
  tasks should not reload the page.
- Such a button keeps its plain form POST and the handler's 303 back to
  the same page, so it works without script. It is marked `data-inline`,
  and `denkeeper.js` posts it with `fetch` and swaps in the answered
  page's copy of the form's nearest `data-inline-region` (found by id);
  `data-inline-also` names further regions; with none, the page's live
  section (D247); `data-inline="messages"` swaps only the
  `data-inline-messages` block, for a command that only queues
  something. A swap keeps open `<details>` (by id, else by place; the
  menu the action came from closes), fields changed but not sent, focus
  and the acted-on region's place on screen; a notice out of sight shows
  briefly in a corner; an error answer shows its message; a second click
  while one is pending is ignored; an answer without the region (a
  sign-in page) or a network failure reloads.
- Converted: monitor toggles for series, seasons, episodes, movies,
  artists and albums, Monitor All / Unmonitor All; the series, movie,
  artist and album command buttons; Update All and RSS Sync; the
  calendar, Collections and Wanted searches; the queue's Refresh and
  Grab now; import list Sync; delay profile reordering; System > Tasks'
  run, pause, resume and cancel; Status's health Hide and Restore.
  Actions that navigate elsewhere, delete or change files, or replace
  the page still reload (deletes, add and edit pages, Manual Import,
  bulk selections, backups, restores, library reset), as do the edit
  forms that stay on their page (versions, settings forms), for now.
- The artist page's album monitor forms carry its "Albums with files"
  filter, so the page answered (and the one reloaded without script) is
  the one acted on. The queue's Grab now answers page 1.
- Tests: the markers and regions on the series, movie and artist pages,
  and the artist redirect keeping its filter. The script was checked in
  headless Chromium on the series page as rendered (captured from a UI
  test), against a stand-in server: one POST, no reload, the episode's
  toggle and the notice updated, a season the user opened (rendered
  collapsed) still open, the toggle kept in place on screen. No browser
  test runs in the suites.

## D251. One import lists page for the three libraries (2026-12-30)

- Found by the owner: Settings > Import Lists offered Sonarr but not
  Radarr. The movies' lists (D163) and the music's (D177) were on their
  own pages, reached only from the Movies and Music settings toolbars,
  and the sidebar's entry didn't say it was the shows'. The owner: one
  page, separated by type.
- Settings > Import Lists has a TV, a Movies and a Music section (ids
  `tv`, `movies`, `music`), each as its own page was: its lists, Add
  links, sync options and exclusions; the field ids carry the section's
  prefix so the three don't clash. The movies' and music's list pages
  (`/settings/movies/importlists`, `/settings/music/importlists`)
  forward to their section with their notice, so their forms' saves and
  deletes, and old links, land there; their new, edit, save and delete
  routes are unchanged. The Movies and Music toolbars link the sections.
- Settings > Import (the Sonarr, Radarr and Lidarr database imports,
  D35, D176) was only on the Settings index; the sidebar's Settings menu
  lists it too.
- Tests: the old pages forward to their sections, which hold what the
  pages held; the TV section keeps a movie list out; the sidebar links
  Import.

## D252. The movie index's Posters view (2026-12-30)

- Found by the owner: the movie index had only its table, where the
  series index has Table, Posters and Overview (Radarr's has posters
  too).
- A View menu offers Table and Posters. A poster card shows TMDB's small
  poster (as the details page does), the release status dot, the title,
  the year and the file state, faded when unmonitored; select mode puts
  a checkbox on each card. `?view=` picks one and is kept for a year in
  the `denkeeper-movie-index-view` cookie, as the series index keeps its
  options; while Posters is shown the page's sort, filter and select
  links carry `view=posters`, and the Table choice names `view=table` to
  replace a kept Posters.
- Tests: the table is the default; Posters shows the cards, sets the
  cookie, which a later visit follows with its links keeping the view;
  Table goes back over it.

## D253. Episode-only file names in a season pack's folder (2026-12-30)

- Found by the owner: a season pack whose files are named only by
  episode and title (`Show.S03.2160p.REMUX-GROUP/E01.Title.mkv`) was
  refused file by file: "Single episode file contains all episodes in
  seasons". Upstream does the same (`Parser.ParsePath`,
  `FullSeasonSpecification`): it reads such a name with its folder only
  when the folder is named for the season (`Season 3`); otherwise the
  file name alone parses to nothing, the folder and file together parse
  as the whole season, and the import refuses it.
- `parse_path` now also reads it when the folder parses as one season's
  whole pack (one season, no episodes, not partial, extra or special):
  the file is `{folder's series title} S{season}E{episode}` and its
  title. Its own reader of the name needs the leading `E` and lets the
  title start with digits (`E03.4-5-1.mkv`), which upstream's
  `SimpleEpisodeNumberRegex` refuses even in a season folder; `E04E05`
  and `E04-05` are two episodes. Upstream's season folder rule is kept
  as it is and runs first; a several seasons' pack reads as before.
- The file takes the pack folder's quality when its own comes only from
  its extension (a `.mkv` reads as HDTV-720p), and the folder's release
  group (found by the D254 audit).
- Tests: the pack's season, title and episodes; a title starting with
  digits; two episodes; a `Season 3` folder as upstream; a several
  seasons' pack unchanged; upstream's path cases all still pass.

## D254. A file's episode title finds or questions its episode (2026-12-30)

- Asked by the owner after D253: a pack whose every file names its
  episode's title shows the reading is right, unless the titles in the
  library disagree. Upstream reads episode titles only for specials
  (`FindEpisodeByTitle`), and Denkeeper also to choose between
  orderings (D246).
- `file_match::match_file` matches files on disk (imports, Manual
  Import, the disk scan and its relinking): `match_episodes`, then the
  titles of the episodes the file's season holds in any ordering,
  looked for as whole words in the file's own name (not its folder's,
  so the series' name names nothing). Titles are compared as upstream
  normalizes them, apostrophes dropped first since file names drop them;
  titles under four characters are ignored, and a title inside another
  found one gives way to it.
  - A file read as the whole season (and so refused, upstream's
    `FullSeasonSpecification`) whose name holds exactly one episode's
    title is that episode.
  - A file whose numbers read episodes none of whose titles are in its
    name, while exactly one other episode's title of the season is
    (not one part of the read episode's own title, as "Big Week" of
    "Big Week (2)"), is `TitleDisagrees`: ambiguous, so neither import
    nor scan links it, and Manual Import shows the numbers' reading with
    "The file's number reads 3x03, but its title names 3x05; check the
    episodes, then import."
  - Titles the library spells otherwise find nothing, and the numbers
    decide as before. Releases (grabbing) are matched by numbers alone:
    a season pack release stays a season pack.
- Another episode's title counts against the numbers only when it
  starts the text after them (upstream's release tokens), and the whole
  season's fallback skips episodes titled as the series: release names
  carry the series' name before the numbers, and short titles ("Return")
  sit inside longer ones.
- Audited against the owner's real trees (about 27,000 TV and movie
  paths, kept out of the repository) and a copy of the real library,
  before D239 and after: nothing that matched stopped matching. 60 files
  are now held whose number and title name different episodes (series
  TMDB numbers otherwise than the releases: a season off by one, two
  episodes swapped, double-segment episodes), which imported to the
  wrong episode before; one is held because the library's title lacks a
  word. The first version held about 130 more for an episode titled as
  the series, fixed as above.
- Tests: the title finds the episode (apostrophe dropped, the longer
  title winning); no title keeps the whole season; agreement; a
  disagreement and its alternative; a part's title isn't another's;
  another spelling and a word inside another word change nothing; the
  series' name and a phrase inside a longer title name nothing; through
  Manual Import, both rows and the reason.

## D255. With no default reading, the one most orderings share (2026-12-31)

- Found by the matching audit on the owner's current library: a fansub
  name for a season the aired order lacks (`Show S4 - 01`, the aired
  order holding it as its season 2) was read by three TMDB groups, one
  numbering two side-story specials as its season 4 and two the
  season's first episodes. Neither default ordering read it, so the
  first ordering's reading (a special) was the one Manual Import showed.
- `choose()` now takes, before falling back on the first ordering, the
  reading more orderings share than any other (`MostOrderings`). It is
  still ambiguous (D14): files are left to be checked, with the shared
  reading shown first and the other offered. The display and aired
  orders still come before it.
- Audit: of about 27,000 paths, 13 changed, all held as before; two now
  show the right episode first, 11 the same one under the new decision.
- Test: a season the aired order lacks, read by three groups.

## D256. A large cleanup runs in the background, its progress shown (2026-12-31)

- Reported by the owner: removing almost 2,000 items from Activity >
  Cleanup left the confirm button loading with nothing to show, and
  leaving the page might stop it. The removal ran inside the request,
  one client call or file at a time.
- More than ten confirmed items (`IN_PLACE_MOST`) are now queued as
  `CleanUpDownloads`, Denkeeper's own command, whose body holds every
  confirmed key: it is written before anything is removed, so a restart
  runs it again (what it already removed is off the list by then and
  counts as left alone). The page goes to `?task=<id>`, which follows
  the command on the `commands` topic: a bar from its progress message
  ("40 of 1953 done", posted every ten items through the new
  `commands::progress`), then its report with what failed and why. The
  sidebar's activity shows it as other commands. Ten or fewer are still
  removed in the request, as before.
- Pressing Remove again queues nothing new: `push` returns the
  identical command already running, and the page follows that one.
- The removal itself is unchanged: it re-reads the list and takes only
  what is still on it (D15), dry run and all.
- Test: Clean All's sixty leftovers, queued, followed waiting, part way
  and finished, the second press and a rerun.

## D257. A season missing an episode moves onto its season pack (2026-12-31)

- Asked for by the owner: trackers such as BTN merge a season's singles
  into its pack once the season ends. A season that missed one single
  (Denkeeper off, the feed skipped it) then never completes: an episode
  search refuses packs (upstream's `SingleEpisodeSearchMatchSpecification`)
  and the pack fails Season Pack Upgrade (1 of 12 upgraded under All).
- The owner's choices: the season moves onto the pack (not only the
  missing episode taken from it), automatically under an option, with a
  manual action to come (D258); the wait is time based, seed based or
  none; the single downloads are removed only once seeded, with a margin
  beyond the indexer's seed time (default 7 days), as private trackers
  punish early removal and their counts lag the client's.
- Options, Denkeeper's own, beside the media management JSON (D191's
  way): `seasonPackFill` (`off`, the default; `time`; `seed`;
  `noLimit`), `seasonPackFillHours` (24), `seedMarginDays` (7), under
  Media Management > Options > Season Packs.
- `FillSeasonPacks`, hourly: the gaps are the seasons (not specials) of
  monitored series, monitored themselves, aired whole, with a file and a
  missing monitored episode, none of it queued, no replacement under way
  or failed in the last day, not searched in the last day (trackers limit
  API calls; `season_pack_searches`). Time based waits from the last
  missing episode's air time; seed based until every single of the season
  is done (seeded, gone, or usenet).
- A pack may move a season when it is a full-season release of that
  season holding every missing episode, rejected for nothing but
  `diskNotUpgrade`, and loses nothing against any file it replaces:
  quality not lower in the profile, custom format score not lower
  (`SeriesJudge::replaces_without_loss`). The SDTV pack of an HDTV season
  is never taken.
- State (D3): `season_replacements` is written with the season's torrents
  (`season_replacement_downloads`, from `download_files`) in one
  transaction before the grab; `grabbing` then `grabbed` (the download
  id), `imported`, or `failed` with why. A grab unanswered for 15 minutes
  (a stop while it ran) fails. One replacement per season under way.
- The pack's import passes over the not-an-upgrade checks
  (`UpgradeCheck::Overridden`, as Import Anyway does), every other check
  standing, the old files recycled as upgrades are.
- The singles: each poll of a series client with singles waiting lists
  it once; a single goes with its data when its seed time reaches its
  indexer's seed time plus the margin; one the client no longer lists is
  done. Seed time only: a ratio goal alone never removes. Without a known
  seed time goal (the indexer sets none, the download wasn't grabbed by
  Denkeeper, or the client reports no seed time: Deluge and rTorrent) it
  is never removed on its own, and Activity > Cleanup lists it once the
  library no longer links it. Dry run plans the removal.
- Left for later: extra series versions (the main version only), and
  Remove Completed still follows the client's own seed limit without the
  margin.
- Tests: the wait modes, the HDTV pack chosen over an SDTV one, the
  replacement and its singles, no second search while one is under way,
  the singles removed one by one as each seeds 5 + 7 days; and the pack's
  import replacing two equal files and filling the gap.

## D258. Replace with Season Pack on a season's menu (2026-12-31)

- The owner's manual half of D257: a season with files (not the
  specials) offers Replace with Season Pack, whatever the option says,
  at `/series/{slug}/season/{number}/pack`.
- The page reads the season's downloads from their clients now
  (`seed_status`): seed time, the indexer's seed time, and where each
  stands (seeded the goal and the margin, time to go, no goal set, seed
  time not reported, gone, usenet), with the shortest seed time so far
  for the user to judge; and how many files no known download is behind
  (nothing of theirs is removed). It also shows the last replacement and
  how many of its singles are gone.
- Packs are searched only when asked (trackers limit calls): the page
  opens with `?search=1` and its script fetches `?list=1` (D223's way),
  which runs D257's `pack_choices` as a user search (no delay) and keeps
  the decisions in the release cache, as interactive search does. The
  list is the packs `moves_season` allows, best first.
- The confirmation posts `indexer id:guid` with `confirm=yes`; the
  decision is found in the release cache (older than 30 minutes: search
  again) and judged again against the season now, then
  `replace_season(Manual)`: the same replacement, import and removal of
  the singles as D257.
- Test: the menu link (none for a season without files), the page before
  any search, the script's list (the HDTV pack, not the SDTV one), an
  unconfirmed post refused, a stale pick sent back, and the grab with its
  manual replacement shown.

## D259. An episode title decides between readings from a word's start (2027-01-01)

- Reported from a user's library: a season's files named
  `Show.S02E08.1080p.BluRay.Remux...` went to another season's episode
  in Manual Import, though the series followed the ordering the user
  picked. A TMDB story-arc group read `S02E08` as an episode titled
  "Rem", and `choose()`'s title evidence (D21), which comes before the
  chosen ordering, found "rem" inside "remux".
- Titles are now found from a word's start in the normalized release
  name. A title under six characters must be a whole word; a longer one
  may run on at its end (a plural, a title glued to the quality, as
  real names do). `_` separates words, since multi-episode names join
  their titles with it (`The.Kids_The.Fan`). The file title check of
  D254 is unchanged.
- Audit: a whole-word rule alone held 24 of the owner's files the title
  had settled rightly (22 joined by `_`, one glued, one plural); with
  the rule above, none of about 27,000 paths changes.
- Test: the reported shape (the chosen ordering decides), the whole
  title still deciding, a short title not running on, a long one glued
  to the quality, and titles joined by `_`.

## D260. Season pack fill audit: goals, fit, settling, one move per season (2027-01-01)

Round 1 of the 2027-01-01 audit, on D257 and D258, by two reviewers
reading the code, each finding checked against it. Fixed:

- **A single that was a season pack** waited for the indexer's episode
  seed time, though the grab may have told the client its season pack
  seed time, and a tracker's pack rule can be the longer. Now a download
  whose title parses as a full season waits for the longer of the two
  (`SeedGoals::of`), on the page, in the `seed` wait and for removal.
- **The same season was grabbed again every day** when the pack left an
  episode missing (one TMDB lists that releases fold into another): the
  full-season match holds every episode whatever the files. A season
  with an imported replacement is no longer a gap; the manual page still
  works.
- **Extras and parts**: `S01.EXTRAS` parses as a full season; `moves_season`
  now refuses `is_season_extra` and `is_partial_season`, and requires the
  pack's episodes to be every episode of the displayed season (an
  ordering could read it as a part).
- **Loses nothing** now compares the revision (`compare_models`: a repack
  isn't traded for the original) and languages: every language a file is
  known to have must be among the release's.
- **No override at import**: the pack imported with the not-an-upgrade
  checks passed over, trusting the judgement made at the grab (a proper
  imported meanwhile, a pack's files of another quality than its title).
  Those checks refuse only a worse file (as upstream's), so the pack now
  imports as any download: equal files replaced, a worse one skipped,
  judged at import. `import_upgrades` became `replacement_of`.
- **A replacement stuck in `grabbed`** blocked its season for ever (the
  unique index, the gaps). `settle_grabbed`, at each FillSeasonPacks
  run, reads the pack's tracked download: imported by any path (poll,
  Manual Import, Import Anyway) makes it imported; failed, ignored, gone,
  waiting for removal, or untracked a day after the grab, failed.
- **Which singles go**: not the pack itself (the same hash picked again),
  and none a library file still comes from (`download_files` still
  linked): an episode the pack didn't replace keeps its single. So a
  partly imported pack removes only what it replaced.
- **Cross-seeds**: a single whose `output_path` another listed torrent
  shares is removed without its data. The client lists only its
  category, so a twin elsewhere isn't seen (usage says so).
- **At most five season searches a run** (hourly), the rest left for
  the next; the message says how many.
- **The pack list searches on a GET**: its route now has the
  `same_origin_navigation` layer of the other search pages (D192). The
  page and its POST refuse the specials.

Not changed: a post-import category hides singles from the listing, so
they are left alone (documented); dry run plans the same removal at each
poll (harmless); the grab answered after the 15-minute sweep imports as
an ordinary download, now the same import.

Tests: a pack's goal for a pack single; a season moved once; extras and
an original refused against a repack, a repack refused for a language,
then grabbed (each refusal checked to fail without its rule); settling
by failure, absence after a day, and another path's import; a
cross-seeded single removed without data; a single still behind a file
kept; the specials page not found.

## D261. Background work and removal audit (2027-01-01)

Round 2 of the 2027-01-01 audit: the command queue, Activity > Cleanup's
background run (D256), and every path that removes a download or its
data, by two reviewers reading the code, each finding checked. Fixed:

- **A library inside a download folder could be a leftover.** The
  leftover scan skipped only the client folders' parents and files it
  could prove linked (by inode), so with a save path of `/data` and a
  root folder `/data/media/tv` whose files are new or out of reach,
  `/data/media` was offered and Clean All would recycle it. Now every
  root folder (all three libraries), every library file, and every
  folder holding one, by path, is never a leftover or a download to
  remove.
- **A long cleanup run worked from one reading of the list.** The
  background run reads the list again every two minutes
  (`RELIST_EVERY`) and acts only on what is still on it, so a download
  imported or grabbed again meanwhile isn't removed from under it; each
  reading removes at least one item. Keys are taken once each; a failed
  progress update is logged, not the run's failure; a dry run is
  counted, not named item by item, and a report names 20 failures, the
  rest counted.
- **A read-only torrent blackhole was removed, data and all.** Upstream
  sets its `CanBeRemoved` from Remove Completed (`TorrentBlackhole.cs`),
  though Read Only means another client seeds from the watch folder:
  Denkeeper never removes a read-only torrent watch folder's items.
- **"Remove later: seed goal" needed Remove Completed.** The clients
  folded Remove Completed into `can_be_removed`, as upstream's do, so
  D216's later removal, said to work whatever the setting, never fired
  with it off. `can_be_removed` is now the seed goal alone; the poll's
  removal of imported downloads already asks Remove Completed itself,
  and moving files still needs it (`can_move_files`, as upstream's).
  Remove Failed, asked by its own setting, now also removes a failed
  torrent past its seed goal with Remove Completed off.
- **rTorrent**: a torrent with no finish time recorded (`0`, one added
  complete) counted as seeded since 1970; it now has no seed time.
- **Sonarr v3 queue removal** always answered 400: v5 requires
  `removalMethod` and `blocklistMethod`. The v3 prefix turns v3's
  `removeFromClient`, `blocklist`, `skipRedownload` and `changeCategory`
  (upstream's defaults) into them.
- **Three long commands stopped the download poll for hours.** The
  worker keeps a fourth slot only high-priority commands take
  (`reserved_for_high`, `claim_from`): a departure from Sonarr's three
  threads.
- Removed `movie_failed::remove_from` and `music_failed::remove_from`:
  unused, and without the dry run check.

Not changed: removals from the queue API and Remove now don't take the
disk lock (a user action at the wrong moment); NZBGet's removal ignores
keep-data as upstream's does for history; Transmission counts a stopped
torrent as past the global idle limit, as upstream; two overlapping
cleanups report each other's removals as failures until their next
reading.

Tests: a root folder's parent and a library file's folder kept off the
list; the report counting a dry run and naming 20 failures; the
blackhole read-only rule; rTorrent's missing finish time and the goal
without Remove Completed; Transmission's goal shown with files kept;
the v3 queue query; the kept slot taking only high-priority commands.

## D262. Matching and import audit: title evidence, daily parts, one file per episode (2027-01-01)

Round 3 of the 2027-01-01 audit: matching (`episode_match`,
`file_match`) and the import, scan and delete paths, by two reviewers
reading the code, each finding checked; matching changes run through
the match audit on the owner's real names.

- **Title evidence between readings** (`choose()`, D21; amends D259). It
  searched the whole text after the numbers, tags and group included,
  so a reading whose episode is titled "Hybrid", "Vision" or "Flux"
  won over the user's chosen ordering, unheld, from
  `...Remux.DV.Hybrid.HEVC-FLUX`; with nothing after the numbers the
  parser gives the whole name, so the series' name was read as a title;
  and apostrophes were kept ("we ll"), unlike the file check. Now:
  - no title evidence when nothing follows the numbers;
  - a one-word title counts only right after the numbers; a longer one
    anywhere after them (anime names put "Session #2-" first);
  - titles are keyed as D254's (`title_key`, apostrophes dropped);
  - as before, only a title one reading alone holds decides: a name
    naming two readings' titles ("The Responsible - The DVD") is left
    to the orderings.
  Audit, against D261: of about 27,000 paths, 26 changed; two now go to
  the episode their title names (Futurama, Helluva Boss, apostrophes),
  21 held files are settled rightly (titles with apostrophes), three
  are held whose one-word title isn't right after the numbers or
  matched by accident ("Who's That" for "Who?"). No file goes to a
  different episode wrongly. A first version, title only right after
  the numbers, settled two-segment files to one segment unheld and held
  25 anime files; the rule above replaced it.
- **Daily parts** (`by_air_date`): several episodes on one date were
  chosen among by id, specials included. Now as upstream's
  `FindOneByAirDate`: specials left out, then the only one left, or the
  part's place in season and episode order (the aired order's).
- **DownloadedEpisodesScan imported every approved file**, each judged
  against the library as it was, so two files of one episode replaced
  each other in path order (the better one recycled, or a multi-episode
  file replaced by a single, its other episode left without a file).
  Now as upstream's `ImportApprovedEpisodes`: most episodes first, then
  the largest, and a file for an episode another already takes is
  skipped ("Episode already imported from another file of this
  download").
- **Deleting a file read its row before the disk lock**: an import
  replacing it meanwhile left a new row at the same path, which the
  delete then recycled. Series files, and movies' main files, are read
  again under the lock.
- **Manual Import paths with `..`** passed the series-folder checks by
  their components; they are refused.

Not changed, for the owner: XEM scene numbering loses to the chosen or
aired ordering unless a title or only it reads the name; a name the
chosen ordering can't read, read alike by the others, is Agreement
(unheld); a scan moves a file Manual Import placed back when it matches
another ordering's reading (D243: nothing records a hand placement);
part packs titled "Part N" match part N of any season; the D254 title
check barely runs for absolute and daily names; the disk scan links the
first file in path order; Organize moves before it records (a crash
between leaves the next scan to re-add it); a crash between naming and
commit leaves the old file in `.replaced~`.

Tests: tags, the group and a bare name deciding nothing; a longer title
further on deciding; two readings' titles left to the orderings; daily
specials left out and parts by season and episode; a scan importing the
larger of two files of one episode (failing without the fix); a `..`
path refused.

## D263. Security audit: feed entities, response sizes, guarded previews (2027-01-01)

Round 4 of the 2027-01-01 audit: access control on every route, and
untrusted input (indexer, list and metadata data, file names, request
fields) reaching files, processes, templates, parsers and outbound
requests. Two reviewers read the code; each finding was checked. No
route was reachable without sign-in or the API key, and the limited key
(D199) stayed inside its list.

- **Feeds declaring XML entities are refused.** Newznab/Torznab feeds
  and capabilities, Plex RSS and the movie RSS lists are parsed with
  DTDs on (some feeds carry a DOCTYPE), and roxmltree bounds an
  entity's depth, not how often a top-level one is used: a few entities
  each repeating the last expand a feed of a few MB into gigabytes. A
  DOCTYPE alone still reads.
- **Response sizes.** An indexer's feed is read up to 32 MiB, an NZB up
  to 256 MiB (torrents already stop at 64 MiB), instead of whole.
- **Previews guarded against cross-site navigation** (D192, D235 S9):
  Discover (TMDB and the movie lists on open), and the series Organize
  and the music Rename and Retag previews (a read of the library).
- **External sign-in docs**: over TCP anything reaching the port from
  loopback or a `trusted_networks` address is let in, as the proxy is,
  and may set `X-Forwarded-For`; `docs/usage.md` said direct clients get
  the form. Use the socket or keep the port to the proxy.

Not changed: other outbound bodies (list and metadata responses, the
download clients' replies) are still read whole; release download links
and fanart.tv image addresses are fetched wherever they point, as
upstream; `sqlite3 -safe` for the upstream import (needs sqlite 3.37,
and the file is the admin's choice).

## D264. Performance audit: locks kept short, unchanged rows not rewritten (2027-01-01)

Round 5 of the 2027-01-01 audit, for a large library (500 series,
27,000 episode files, 3,000 movies, 50,000 tracks): SQL, and blocking,
CPU and locking. Two reviewers read the code; each finding was checked.

- **The download poll no longer waits on long disk work.** Its imports
  took `DISK_ACCESS`, held for a whole daily music rescan or a rescan of
  every series: the poll, one at a time for every client, stopped, and
  queue state, failures, stall checks and removals with it. A poll's
  imports now wait at most 30 s (`DISK_WAIT`), then leave the downloads
  pending for the next poll and the rest of the poll runs. Not a bare
  try: the lock is one per process, and tests running side by side
  would skip each other's imports.
- **The held-release lock is taken after the feeds arrive.** An RSS
  sync held it across every indexer fetch of every library (minutes
  with slow indexers), so a grab of a held release from the queue
  waited; it now covers judging and processing only, per library.
- **Unchanged rows aren't rewritten.** A refresh's episode update and a
  music refresh's track upsert skip rows whose fields are the same
  (`IS DISTINCT FROM`): every refresh made a new row version of every
  episode and track.
- **Music grouping by folder and by key uses maps**: each folder filtered
  every track (5,000 folders × 50,000 tracks on a first scan).
- **Movie adds read only the movies' folders** for the path checks, not
  every whole movie row, twice per movie of an import.
- **Indexes**: movie and music history by event type and date (the
  pages' common filter walked the table), and the music leftovers by
  album (an album's delete scanned them for its foreign key).

Not changed, larger work for later: a series refresh still replaces the
official ordering's entries whole (its display triggers clear and reset
every episode's numbers); the poll writes each client item in its own
statement and rematches unmatched items every minute; RSS judges reload
the shared settings per series, and parsing, matching and custom-format
scoring run on the runtime's threads; music inexact artist matching is
done twice per release; the movie Wanted lists and the movie and music
history counts are computed over every row; the music rename preview
reads each file's release one by one; the music import picker loads the
whole library; rescans of every series hold the disk lock for the whole
run.

## D265. Manual Import placements kept by scans (2027-01-01)

D243 moves a stored file when the chosen numbering reads its name as
other episodes and the episodes it holds are another numbering's
reading: an earlier numbering linked it. A file the user placed on that
other reading in Manual Import (the release uses aired numbering, story
order is chosen) looked the same, and every scan, which every refresh
runs, moved it back. The D262 audit found it; the owner chose to record
the placement.

- `episode_files.placed_by_hand`: set by the `ManualImport` command (not
  `DownloadedEpisodesScan`, which is automatic) for a main file placed
  on other episodes than a scan would read its name as, without doubt
  (`disk_scan::reads_otherwise`, the check the relink makes). Placed
  again where its name puts it, the mark is cleared, so it follows the
  numbering once more. A replaced file is a new row, unmarked.
- The scan's relink skips marked files.
- The mark is written after the import commits, under the same disk
  lock, so no scan comes between; a crash between leaves the file
  unmarked, as before this decision.

Test: in the D243 test, a file placed by hand on the aired reading
stays through a scan (it moves back without the mark), and is unmarked
once placed where its name puts it.

## D266. A part title naming no season decides only when it is the only one (2027-01-01)

A partial season pack (`S01 Part 2`, D14) goes to the season of an
ordering titled as that part, else to the season's blocks between
air-date gaps. A title naming a part but no season ("Part 2") fitted a
`Part 2` pack of any season, so with an episode group titled "Part 1",
"Part 2", "Part 1", "Part 2" an `S03 Part 2` pack took the first "Part
2" season. The D262 audit found it; the owner chose to let such a title
decide only when unambiguous.

- A title naming this season as well ("Season 3 Part 2") wins.
- A title naming no season counts only when it is the ordering's one
  season titled as that part; otherwise the pack's season's blocks
  decide, as for untitled seasons.

Match audit on the owner's names: no change. Test: two "Part 2" seasons
leave `S01 Part 2` to season 1's second block (it went to season 2
before); one "Part 2" still names it.

## D267. Rescans lock per item; RSS judging off the runtime (2027-01-01)

The performance items of the D264 audit users notice, chosen by the
owner.

- **`RescanSeries` and `RescanMovie` of everything take the disk lock
  per series or movie** (as a refresh's scan does, D182), not for the
  whole run: an episode or movie file delete, the recycle bin, Manual
  Import and the poll's imports waited for every folder to be scanned.
  A series' metadata files are written after its scan, outside the lock,
  as after a refresh.
- **RSS judging runs on the blocking pool.** Matching every feed release
  to its series and deciding each one (parsing, episode matching, custom
  formats) ran on a runtime thread, thousands of releases a sync; both
  now run on the blocking pool, as the versions' judging already did
  (D192). A panic there fails the sync instead of being lost.
- **An RSS sync reads the shared settings once** (`SharedSettings`:
  custom formats, delay and release profiles, media management, naming)
  rather than once per series judged.
- **Music Manual Import's album picker** reads one slim query
  (`album_choices`) instead of every artist and album resource, with
  their statistics, releases and covers, on each render and submit.

Left, as not worth the rewrite: the movie Wanted lists still load the
slim rows of every movie and page them in Rust (resources are built for
the page only; tens of milliseconds for thousands of movies).

## D268. XEM confirms the display ordering's reading (2027-01-01)

XEM's scene numbering (D248) maps scene numbers onto TVDB's episodes,
and Denkeeper's episodes are TMDB's, whose seasons often differ for
anime; so XEM never wins over an ordering. The D262 audit asked whether
it should break ties; the owner chose a tie-break only, measured first.

- When the readings differ and no ordering the user chose reads the
  name (the display is TMDB's aired order by default), and the scene
  numbering reads it as the display does, with no other reading being
  XEM's, the display's reading is taken and the file isn't held
  (`SceneNumbering`).
- Against the display, XEM decides nothing: the file stays held, as
  before.

Match audit on the owner's names: XEM alone (taking its reading when the
only one) settled 193 held files, 186 on the episode already shown, all
right on inspection, and 7 on another, all wrong (a franchise's later
arcs numbered 13–15 read as another arc; the display was wrong too).
Confirming only: 186 settled, none moved. Test: confirming settles;
against the display stays held; a chosen ordering stands.

## D269. Settings categories with a tab per library (2027-01-01)

The settings had grown a page per library in places and one shared page
in others: Settings > Movies and Settings > Music held root folders,
links to their profiles, quality, formats, naming and lists, and a
metadata option each, while Media Management mixed the shows' options
with the shared ones and the other two libraries'. The owner asked for
one entry per category, its libraries as tabs.

- The sidebar and the settings index lose Movies and Music. Media
  Management, Profiles, Quality, Custom Formats and Import Lists show a
  tab bar over the page, one tab per library (`PageFrame::with_tabs`);
  each tab keeps its address (`/settings/movies/profiles`), and the
  sidebar marks the category for any of them (`sidebar_path`).
- Media Management's tabs are All, Series, Movies and Music (the owner's
  choice): All (`/settings/mediamanagement`) holds the options every
  library acts on (each option's readers checked: Delete Empty Folders,
  importing, hardlinks and reflinks, propers, analysing video files,
  rescan after refresh, the recycle bin, rejected extensions,
  permissions). Each library's tab holds its root folders, its naming
  and an Options page with its own options (`/settings/mediamanagement/
  series/options`, `/settings/movies/options`, `/settings/music/options`).
  `/settings/mediamanagement/options` forwards to the All tab and still
  saves.
- The series' options share Sonarr's resource with the All tab's, and
  each page saves only the options it shows, so a save on one leaves the
  other's; Denkeeper's own Hardlinks Only and Use Reflinks go with the
  part that shows them, the season pack options (D257) with the series'.
- Import Lists shows one library per tab (D251's single page is split);
  the old forwards to its sections are gone.
- The movies' certification country (D155) and the music's audio tag
  writing (D181) move to Settings > Metadata, beside the metadata files;
  their forms post where they did and come back there.
- Metadata stays one page (D229): its consumers are one row each with a
  box per library already.

Test: each category's pages mark their sidebar entry and tab; each
options tab shows its own options only; a save on the All tab keeps the
series' options and the reverse; the old options address forwards.

Audit after it (a code review and a headless browser pass through every
settings page under a URL base): no setting lost or doubled, every link
answered, saves round-trip. Fixed: a refused certification country or
tag writing save came back on the old hub's page, now on Metadata with
its error; a library's Options page refused for a shared setting (a
recycle bin taken away) now names it and the All tab, as each page saves
its whole resource; the old options address keeps its query; Import
Lists' tabs drop the section heading that repeated them; help texts and
pointers that still named the old pages or only the series.

## D270. Tags read by content; implausible tag years ignored (2027-01-01)

Reported by a user, with their own agent's analysis, from Music > Library
Import.

- **Opus in an `.ogg` file lost every tag.** `read_audio_tag` opened
  files with lofty's `read_from_path`, which takes the format from the
  extension: `.ogg` is Vorbis, whose reader refuses an Opus stream
  ("file missing magic signature"). The album then fell back on its file
  and folder names. Such files are common: `mkvextract` writes Opus under
  `.ogg`. TagLib, and so Lidarr, reads the codec from the stream. The
  reader now probes the content first (`Probe::guess_file_type`), which
  falls back on the extension; the tag writer already did (D181).
- **A tag date of `0001-01-01` showed as year 1** and beat the folder's
  `(1980)`, since a tag's year comes before the name's. Some taggers
  write that date for none. Lidarr takes it too (TagLib's year), but its
  ID3 reading of a year alone believes only 1860 to next year
  (`ReadId3Date`). That bound now applies to every tag's date and year,
  WMA's included: outside it there is no date or year, so the folder
  name's year, or nothing, is used. The original date is read on its own,
  so a good `ORIGINALDATE` is kept.
- Not changed, as the report also found: untagged `01 - Title` files read
  as artist "01", and soundtrack folders split by track artist, both as
  Lidarr does.
- Tests: an Opus stream saved as `.ogg` reads its tags and duration
  (failing before the fix); a FLAC with `DATE=0001-01-01` and
  `ORIGINALDATE=1980-01-01` reads no year or date and original year
  1980; `parse_date`'s bound.

## D271. A movie folder's only file is its movie's; a rescan says what it refused (2027-01-01)

Reported by a user, with their own agent's analysis: a movie whose folder
held one video file named without a year (`Some Movie [BD] [AV1]
[Group].mkv`, in a `[tmdbid-…]` folder) was never found by RescanMovie,
which reported "0 file(s) found, 0 removed" and logged nothing.

- The rescan judged each file with no folder or download reading, as
  Radarr's `DiskScanService` does, so a path `parse_movie_path` reads as
  no movie (every pattern wants a year; its folder fallbacks failed too)
  was refused "Unable to parse file". Radarr does the same. The refusal
  was then dropped unseen, and Manual Import, unjudged as Radarr's, showed
  none.
- The rescan already knows the movie. When a file's own path reads
  nothing and it is the folder's only video file (not a sample), it is
  judged on a stand-in reading: the folder's name, cleaned and read as
  Manual Import reads it, or else the movie's `Title (Year)`. Beside
  other video files nothing stands in: which one is the movie isn't
  known, and an extra named without a year must not become the movie.
- A file the scan refuses is logged (`movie scan didn't take a video
  file`, with its path and reasons), and RescanMovie's message names the
  first three refused and counts the rest ("0 file(s) found, 0 removed;
  1 not taken: … (Unable to parse file)"). Files skipped as fine (D8: a
  sample, a copy no better) are logged at debug only, since the daily
  rescan would repeat them.
- Not changed: Manual Import's listing of a movie's folder stays unjudged,
  as Radarr's.
- Tests: two such files in a folder without a year are both refused and
  named; the one left is taken under its own name (failing without the
  stand-in); the message's wording and cut-off.
