# Comparing with upstream Sonarr

Two scripts that time and measure the same reads on Sonarr (API v3) and
Denkeeper (API v5) against the same library. Results and method:
`docs/upstream-comparison.md`.

- `bench.py <name> <base-url> <api-key> <v3|v5> <series-path>`: 19 read
  queries, one warm-up then the median of 7; one JSON line per query with
  milliseconds and response bytes. The series is picked by its path, which
  both servers share after `--import-sonarr`.
- `mem.py <name> <base-url> <api-key> <v3|v5> <series-path> <app-pattern> [<db-pattern>]`:
  PSS (proportional set size, from `/proc/<pid>/smaps_rollup`; Linux only)
  sampled every 100 ms through four phases: idle 10 s, `bench.py` three
  times, 16 concurrent full-library requests (5 each), then settled
  (`MEM_SETTLE` seconds, default 10). Processes are found by matching
  `/proc/*/cmdline` against the patterns; pass `postgres` as `db-pattern`
  to count Denkeeper's PostgreSQL processes too (Sonarr's SQLite runs in
  its own process).

Run one server at a time on the same machine, with the same data:
Denkeeper on its import of the Sonarr database (`--import-sonarr`), and
Sonarr on a copy of that database with its indexers, download clients,
import lists and notifications turned off and its scheduled tasks marked
as just run, so neither reaches the network or starts work mid-run. Give
Sonarr a throwaway `ApiKey` in its `config.xml`.
