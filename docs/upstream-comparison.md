# sonarr-rs compared with Sonarr

Measured 2026-12-08 on the owner's library: Sonarr 4.0.17.2952 on its
real database (528 series, 18,146 episodes, 17,293 history rows; secrets
removed, indexers and clients off), sonarr-rs on its `--import-sonarr`
of the same database (no history: it isn't imported). Both in the same
Linux VM (Ubuntu 22.04, 4 cores, 3 GB) on an Apple Silicon MacBook Pro,
one server at a time; PostgreSQL 19 in the same VM over loopback TCP.
Scripts and how to run them: `tools/compare/`.

## Speed

Median of 7 after a warm-up, the same series (the largest, 393 episodes).

| Query | Sonarr (v3) | sonarr-rs (v5) |
|---|---|---|
| Whole library (2.4 MB / 1.7 MB) | 139.0 ms | 14.4 ms |
| One series | 1.6 ms | 1.4 ms |
| All its episodes | 4.1 ms | 1.6 ms |
| One season | 0.9 ms | 0.4 ms |
| One episode | 1.1 ms | 0.4 ms |
| Missing, page 1 | 6.0 ms | 2.4 ms |
| Missing, unmonitored | 13.9 ms | 2.7 ms |
| Cutoff unmet, page 1 | 37.0 ms | 3.2 ms |
| Calendar week | 41.4 ms | 0.7 ms |
| History pages and filters | 18–31 ms | not comparable (empty) |
| Blocklist, queue, commands, tasks | 0.4–0.9 ms | 0.3–1.1 ms |

v3 and v5 responses differ in shape, so sizes differ; Sonarr reads SQLite
in-process, sonarr-rs PostgreSQL over TCP.

## Memory

PSS in MiB, sampled every 100 ms. Sonarr's SQLite is inside its process;
for sonarr-rs the process alone and with its PostgreSQL processes.

| Phase | Sonarr | sonarr-rs | sonarr-rs + PostgreSQL |
|---|---|---|---|
| Idle after start | 166 | 16 | 68 |
| The 19 queries ×3, peak | 384 | 37 | 110 |
| 16 concurrent full-library requests, peak | 805 | 95 | 160 |
| Settled 10 s later | 779 | 101 | 191 |

Neither gives memory back after the burst. For sonarr-rs it is glibc's
allocator, not a leak or a cache: the growth is in the per-thread heaps
(about 4 to 89 MiB), held as fragmentation, and it stays put when
PostgreSQL connections are closed. A pool idle timeout doesn't help
either: sqlx reuses idle connections first in, first out, and the
background worker keeps every one of them busy enough never to idle out.
glibc's own settings do help (after the same burst; burst time in
brackets):

| `GLIBC_TUNABLES` | Resident after the burst |
|---|---|
| (default) | 104 MiB (481 ms) |
| `glibc.malloc.arena_max=2:glibc.malloc.trim_threshold=131072` | 64 MiB (641 ms) |
| `glibc.malloc.mmap_threshold=131072` | 78 MiB (500 ms) |
| all three | 71 MiB (618 ms) |

`docs/sonarr-rs.example.service` sets the first. A C allocator
(jemalloc, mimalloc) or calling `malloc_trim` would need a decision
first (no C libraries, no `unsafe`). Building the full-library response
in fewer, larger allocations would lower the peak itself.
