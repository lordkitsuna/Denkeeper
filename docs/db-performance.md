# Database performance (D34, PLAN.md step 10)

How the schema is measured, and what each measurement found. Newest
results first in each table; the baseline stays for comparison.

## How to measure
`tools/db-perf/run.sh` seeds a throwaway database with a synthetic library
(`tools/db-perf/seed.sql`: 3,000 series, 197,986 episodes numbered by two
orderings each, 145,205 files, 1,000,000 history rows, 20,000 blocklist
rows, 50,000 commands, 300 tracked downloads) and runs
`crates/denkeeper-server/tests/db_bench.rs` (`db-bench` feature). The bench
sends each request through the real API router, or calls the `denkeeper-db`
function the server calls, once to warm up and then seven times; the
median counts. Budgets: 50 ms for a page read, 20 ms for what the download
poll and RSS sync read every run. `PERF_EXPLAIN=1` turns on
`auto_explain` for the seeded database, so the server log holds the plan
of every statement over 15 ms.

The numbers below come from a cloud session (release build, PostgreSQL
19 with default settings, a few cores). They compare runs on the same
machine; they aren't a promise about other machines.

## 10i: history archive (2026-12-08)
Migration 24 adds `history_archive`: history older than
`[history] archive_after_days` (182 by default) packed per series and UTC
year into one jsonb array, which PostgreSQL compresses (lz4) once it
passes about 2 kB, with no per-row indexes. The daily `ArchiveHistory`
command moves rows (`history_archive_move`); grabs of downloads still
tracked stay in the table, since the queue, imports and failed-download
handling look them up; since migration 137 (D207) so do their imports,
failures and ignores, and every open grab (no later outcome for its
download id), which a lost download is rebuilt from. Totals per event type include archived rows;
deleting an episode or series deletes its archived events too.

Readers return the same rows as before archiving (a db-test compares
every reader across filters, pages and both directions). The newest
archived date is the boundary: table rows after it page by index as
before; archived rows and the few kept grabs at or before it are merged,
unpacking only the series asked for, or only the years a page falls in
(from each chunk's counts).

| | before | after |
|---|---:|---:|
| 834k events older than 6 months | about 240 MB (rows and their index share) | 39 MB |
| moving them the first time | | 18 s |
| a series' whole history | 15.6 ms | 16.8 ms |
| history page 10,000 (deep in the archive) | 3 ms | 410 ms |
| oldest first, page 1 | 1 ms | 64 ms |

Archived pages get a 500 ms budget in the bench. The first move leaves
the history table's file at its old size: deleted rows' space is reused
by new ones; PostgreSQL 19's `REPACK history` returns it at once.

## 10h: slimmer history rows (2026-12-08)
Migration 23 rebuilds `history`: the event type is an enum
(`history_event_type`), the quality is its id and the revision's three
fields, and fixed-width columns come first so they pack without padding.
The quality JSON readers get is rebuilt from `qualities`, upstream's fixed
quality table (`history_quality_json`); writers still pass JSON.

| before | after | what |
|---:|---:|---|
| 489 MB | 292 MB | history, 1M rows, with indexes |
| 512 B | 305 B | per row |
| 81 MB | 39 MB | `history_event_date` index |

The seed stores a minimal quality JSON (about 60 bytes); real rows carry
the full model (about 160), so they shrink more. Reads stay within
budget; a series' whole history (about 650 rows) rebuilds each JSON and
went from 4 to 16 ms.

## 10g: cutoff unmet from episodes alone (2026-12-08)
Migration 22 keeps the covering file's quality id on the episode row too
(`episode_file_quality_id`, written by `episode_display_refresh`, now also
when a file's quality changes), so cutoff unmet no longer joins every
file.

| before | after | case |
|---:|---:|---|
| 72.7 ms | 23.7 ms | `GET /api/v5/wanted/cutoff` page 1 |

Every bench case is now within budget.

## 10f: the series list (2026-12-08)
Migration 21 keeps `season_statistics` (per display season) and
`ordering_statistics` (seasons and episode count per ordering), written
only by statement triggers on episodes, file updates and ordering
entries. Figures that depend on today aren't stored: the episode count
subtracts the monitored, unfiled episodes airing after today, next airing
comes from those episodes (new `air_date` index), and previous airing is
the stored latest monitored air date unless that is today or later.
`series_views` joins grouped tags and external ids instead of nine
lookups per series, and the API hands each series its own rows of the
season lists (filtering whole lists per series was quadratic: about 230
ms of the 379).

| before | after | case |
|---:|---:|---|
| 925 ms | 150 ms | `GET /api/v5/series` (3,000 series, 11 MB) |

The whole-library list gets its own 200 ms budget in the bench: the SQL
is about 60 ms, and building and serializing 11 MB of JSON is the rest.

## 10e: Wanted lists in SQL (2026-12-07)
Missing and cutoff unmet filter, sort and page in SQL instead of loading
every candidate into Rust. Cutoff gets the below-cutoff `(profile,
quality)` pairs from Rust (quality only, as upstream's
`QualitiesBelowCutoff`) and joins them to files on a typed, generated
`episode_files.quality_id` (migration 20). Missing counts and pages in two
statements; cutoff in one, with the total counted over a window: as two,
the planner multiplied rows through the pairs join and sorted 480,000 of
them for one page.

| before | after | case |
|---:|---:|---|
| 92 ms | 16.9 ms | `GET /api/v5/wanted/missing` page 1 |
| 85 ms | 15.9 ms | `GET /api/v5/wanted/missing` unmonitored |
| 431 ms | 72.7 ms | `GET /api/v5/wanted/cutoff` page 1 |

Cutoff stayed over budget here: the exact total joined every file of a
below-cutoff quality (50,000 in the seed) to its episode and series.
10g fixed it.

## 10d: display numbers and file on the episode row (2026-12-07)
Migration 19 keeps each episode's display season, episode and absolute
numbers and its covering file on its row, written only by statement
triggers on ordering entries, orderings and coverage, plus a generated
`aired_at`. The library views, Wanted candidates, calendar and monitoring
read the columns instead of `LATERAL` lookups per row.

| before | after | case |
|---:|---:|---|
| 1687 ms | 860 ms | `GET /api/v5/series` |
| 972 ms | 92 ms | `GET /api/v5/wanted/missing` page 1 |
| 1345 ms | 431 ms | `GET /api/v5/wanted/cutoff` page 1 |
| 19.2 ms | 3.2 ms | `GET /api/v5/calendar` one week |
| 1.9 ms | 0.9 ms | `GET /api/v5/episode?seriesId=` |

Still over: the series list (statistics for every season, 11 MB of
JSON) and the Wanted lists, which still filter and page in Rust.

## 10c: history paging (2026-12-07)
Two fixed sort orders instead of a `CASE` expression; the page's ids come
from an index-only walk of the new `(date, id)`, `(series_id, date, id)`
and `(event_type, date, id)` indexes, then only those rows are read.
Totals not filtered by series, episode or download come from
`history_counts`, kept by statement triggers (migration 18). The seed
now appends history in date order, as a real one is.

| before | after | case |
|---:|---:|---|
| 48.2 ms | 1.2 ms | `GET /api/v5/history` page 1 |
| 176 ms | 3.6 ms | `GET /api/v5/history` page 2,000 |
| 151 ms | 1.0 ms | `GET /api/v5/history` by event type |

## 10b: custom plans, foreign key indexes (2026-12-07)
Connections plan every run (G4), migration 17 indexes the foreign keys
that had none plus `ordering_entries(series_id)`, and `series_identities`
groups external ids and alternate titles once instead of per series.

| before | after | case |
|---:|---:|---|
| 12.0 ms | 3.7 ms | `GET /api/v5/series/{id}` |
| 9.5 ms | 1.5 ms | `GET /api/v5/episode?seriesId=&seasonNumber=1` |
| 10.3 ms | 0.9 ms | `GET /api/v5/episode/{id}` |
| 64.3 ms | 17.5 ms | `GET /api/v5/calendar` one week |
| 101 ms | 32.7 ms | `GET /api/v5/queue` |
| 873 ms | 14.2 ms | `series_identities` |
| 11.1 ms | 1.7 ms | `series_library` |

Unchanged and still over budget: the series list, the Wanted lists and
history's deep or filtered pages (the next fixes).

## Baseline (2026-12-07, main at bcdbcc4)

| median | case |
|---:|---|
| 1709 ms | `GET /api/v5/series` (11.3 MB) |
| 12.0 ms | `GET /api/v5/series/{id}` |
| 2.1 ms | `GET /api/v5/episode?seriesId=` |
| 9.5 ms | `GET /api/v5/episode?seriesId=&seasonNumber=1` |
| 10.3 ms | `GET /api/v5/episode/{id}` |
| 1071 ms | `GET /api/v5/wanted/missing` page 1 |
| 1027 ms | `GET /api/v5/wanted/missing` unmonitored |
| 1411 ms | `GET /api/v5/wanted/cutoff` page 1 |
| 64.3 ms | `GET /api/v5/calendar` one week |
| 29.0 ms | `GET /api/v5/history` page 1 |
| 159 ms | `GET /api/v5/history` page 2,000 |
| 143 ms | `GET /api/v5/history` filtered by event type |
| 3.8 ms | `GET /api/v5/history/series` |
| 20.5 ms | `GET /api/v5/blocklist` page 1 |
| 22.6 ms | `GET /api/v5/blocklist` by series title |
| 101 ms | `GET /api/v5/queue` |
| 873 ms | `series_identities` (RSS sync, poll matching) |
| 11.1 ms | `series_library` (episode matching) |
| 4.4 ms | `tracked_downloads_of_client` (poll) |

What the plans showed:
- **Generic plans and optional filters.** Most reads take optional filters
  as `($1 IS NULL OR column = ANY($1))`. sqlx prepares statements, and
  after five runs PostgreSQL may switch to a generic plan, which can't use
  an index for such a filter: `episode_views` for the queue's 150 episodes
  scans all 198,000 (67 ms of the queue's 101). Same shape in history,
  blocklist and the library views.
- **Missing indexes on foreign keys.** `alternate_titles(series_id)`:
  `series_identities` scans the table once per series (890 ms).
  `ordering_entries(series_id)`: `series_library` scans 400,000 entries
  (17 ms) for one series.
- **Statistics on every series list.** `season_statistics` for the whole
  library takes 1.5 s: a `LATERAL` lookup of each episode's display number
  and file, then a window function and grouping over 198,000 rows.
  `season_type_views` adds 213 ms (grouping all ordering entries).
- **Wanted lists in Rust.** `wanted_candidates` loads every episode with or
  without a file (1.47 s for 145,000 with files) for the API to filter,
  sort and page.
- **History paging.** The sort is a `CASE` expression (ascending or
  descending chosen by a parameter), so no index serves it: page 2,000
  sorts a million rows. The event-type filter has no index either.
