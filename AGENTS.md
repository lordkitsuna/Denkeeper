# AGENTS.md

Instructions for coding agents, and the people directing them, working
on Denkeeper. Human contributors: the same rules apply to you.

Denkeeper rewrites Sonarr in Rust and also does Radarr's and Lidarr's
jobs: TV, movies and music in one program. Its stack is axum, askama
templates rendered on the server, PostgreSQL 19 through sqlx, and tokio.
It serves Sonarr's API v5 (`/api/v5`), Radarr's API v3 (`/api/v3`) and
Lidarr's API v1 (`/api/v1`). `README.md` says what it is for and how it
differs from the originals.

## Fixed decisions

These are settled. A pull request does not reopen them; open an issue to
discuss one. Their reasons are in `docs/DECISIONS.md`.

- **Sonarr's API v5**, and its v3 under `/sonarr/api/v3` for clients that
  need it (D2, D230, D232). Radarr's v3 and Lidarr's v1 are those programs' current APIs.
- **PostgreSQL 19 is the only database.** Integrity rules live in the schema
  (constraints, foreign keys, triggers), not in housekeeping jobs.
- **State is persistent and explicit.** Anything that must survive a
  restart is written to PostgreSQL in a transaction before anything acts
  on it. Memory holds only caches that can be rebuilt.
- **The web UI is rendered on the server** (D29), with minimal
  JavaScript.
- **Deployment is behind a reverse proxy** on a Unix socket, with TCP
  HTTP/1.1 as the fallback.
- **Pure Rust.** Use rustls, not OpenSSL. No C libraries unless a decision
  records why. `unsafe` is denied workspace-wide; its one use (FIEMAP,
  D221) is recorded, and any other needs a decision first.
- **Metadata** comes from TMDB on the user's own key, and from
  MusicBrainz (D13). Never use Sonarr's Skyhook.
- **Latest stable Rust only.** Never nightly or unstable features (D31).

## Files and when to read them

- `STYLE.md`: the Rust style guide. Read it before your first code edit,
  and again for the review before each commit.
- `docs/code-map.md`: where everything is, crate by crate and module by
  module. Search it before starting in an area. Keep it current: a change
  that adds, moves or removes a module, test file or route file updates
  its line.
- `docs/DECISIONS.md`: every design decision (`D1`, `D2`, ...) and lasting
  gotcha (`G1`, ...), with reasons. Search it for your area. A number in a
  code comment (`D186`) points there.
- `docs/dev-environment.md`: the toolchain, the test database, the
  database suites, migrations and `.sqlx/`, and cloning the upstream
  sources.
- `FINDINGS.md`: upstream behaviour with `file:line` evidence.
- `PLAN.md`: the roadmap, in steps. Read only the section for the step
  you're working on. `PROGRESS.md` is where it stands (`## State` and
  `## Next` only). `HISTORY.md` has one entry per finished step: search
  it, don't read it whole.
- `docs/install.md` and `docs/usage.md`: the user's guides. Update them
  when a change alters what a user sees or sets.
- `docs/feature-research.md`: what upstream users ask for, with links.

Crates, by role:
- `denkeeper-server`: the binary, routes, UI and services.
- `denkeeper-db`: PostgreSQL access and the migrations.
- `denkeeper-api`: the API resources and the vendored OpenAPI specs.
- `denkeeper-parser`: the release and file name parsers, ported, pure.
- `denkeeper-matching`: from a parsed release to library items, pure.
- `denkeeper-profiles`: qualities, profiles and custom formats.
- `denkeeper-organizer`: naming.
- `denkeeper-metadata`: TMDB, MusicBrainz, XEM and AcoustID.
- `denkeeper-indexers`: Newznab and Torznab.
- `denkeeper-download`: the download clients.
- `denkeeper-notifications`: connections.
- `denkeeper-importlists`: import lists.
- `denkeeper-provider`: provider settings as field lists.
- `denkeeper-http`: shared outbound HTTP settings.

`docs/code-map.md` has the details.

## Upstream references

Behaviour comes from upstream's `develop` branches at fixed commits. The
API contracts are vendored in `crates/denkeeper-api/openapi/`.
- Sonarr (series, API v5): `03f822c78293981e6e1459fbce59d11476b2107f`
  (2026-11-22). Contract `src/Sonarr.Api.V5/openapi.json`.
- Radarr (movies, API v3; D98): `6aaf5d3880c5a8bf090c00e437ac3b313c8f2425`
  (2026-12-14). Contract `src/Radarr.Api.V3/openapi.json`.
- Lidarr (music, API v1; D177): `f6025269321d67784e22215ec97e108a37d8099c`
  (2026-12-20). Contract `src/Lidarr.Api.V1/openapi.json`.

Clone them read-only outside this repository (`docs/dev-environment.md`).
Never vendor their trees. All three are GPLv3, as is Denkeeper, so
porting logic and test cases is allowed. Keep upstream's copyright
notices on anything ported nearly verbatim, and say in the commit body
what was ported from where.

## Working notes

Agent sessions get compacted and lose detail; files don't. Keep these
notes in `.agent-tmp/`. It is gitignored, so the notes survive restarts but
never reach a commit. Keep them current: they let a session, or the
person directing it, see what was asked, what was checked and what is
only guessed.
- `TASK.md`: at the start of a session, copy the instructions that started
  it word for word. Never edit it afterwards.
- `WORK.md`: working memory for the current change. Keep the goal, a
  checklist with status, the facts the change depends on, the files
  touched, background jobs, things not to touch and the next action.
  Update it at each milestone. Once the change is committed, replace the
  whole file with one line naming it and its commit.
- `NOTES.md`: research notes. Record what you read, and for each
  conclusion whether it was confirmed (by a test, a run, the code) or only
  inferred. Move lasting conclusions into `docs/` with the change.
- After a compaction, read `WORK.md`, then `TASK.md`, before anything else.
  If they and the summary disagree, ask the person directing you instead
  of guessing.

## Making a change

- Larger changes start as an issue: new features, new dependencies,
  changes to behaviour clients see.
- Work on a branch (in a fork) and open a pull request against `main`,
  unless the maintainer has told you to commit to `main` directly. Make
  one logical change per pull request, with no unrelated reformatting,
  refactors or renames.
- Match upstream on the API: paths, query names, JSON field names and
  casing, enum strings and status codes follow the vendored specs.
  Internal types may differ; convert at the edge. Behind the API, a
  better design is welcome.
- A design decision gets an entry in `docs/DECISIONS.md` (the next `D`
  number, the existing entries' layout). A step of `PLAN.md` also updates
  `PROGRESS.md` and adds a `HISTORY.md` entry.
- Tests come with the change. Unit tests go beside the code (`mod tests`);
  cross-crate and HTTP tests go in `tests/`. Tests use the fakes and
  fixtures in the repository, never a real outside service and never your
  own library or media. Never weaken or delete a test to get a pass.
- Your memory of Rust crates and language features is out of date. Get
  third-party API facts from the crate's source on disk
  (`~/.cargo/registry/src/`), not from memory.
- Dependency upgrades are separate changes with their own test plan.
- Commit titles are conventional commits (`feat(api): ...`,
  `fix(music): ...`). The body says what changed and why.

Before every commit, run:
```
cargo fmt --all --check
SQLX_OFFLINE=true cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
SQLX_OFFLINE=true cargo test --workspace --locked
```
Run the database suites as well when your change touches the database,
imports, the API or the UI (`docs/dev-environment.md`). After adding a
migration, touch `crates/denkeeper-db/src/database.rs` (G5). After
changing a query or a migration, regenerate and commit `.sqlx/`. After
changing a migration, also refresh `crates/denkeeper-db/schema.sql`
(`docs/dev-environment.md`). Never hand-edit `.sqlx/` or `schema.sql`.

The pull request says what changed and why, and how it was tested: which
checks ran, and whether the database suites ran. It also says how AI was
used, if it was: which parts it wrote or reviewed.

Never:
- force-push `main` or rewrite its history;
- commit or print secrets: API keys, tokens, passwords, connection
  strings, `.env` files;
- put personal or machine details into commits, code, tests or docs:
  names, email addresses, home folders, host names, IP addresses other
  than documentation examples, or the titles in your library;
- let a test reach a real indexer, download client, TMDB, MusicBrainz or
  any other outside service;
- work around a blocked command or permission: report it instead.

## Rust style and project conventions

Follow `STYLE.md`. Its **[lint]** rules are enforced through
`[workspace.lints]` in `Cargo.toml` and `clippy.toml`. Review the rest by
hand against your staged diff before each commit, a few files at a time;
clippy can't check everything the guide asks for. Don't silence a lint
with `#[allow(...)]`; restructure instead. Project additions:
- Errors: `thiserror` enums in library crates, `anyhow` only at the
  binary's top level.
- Async: tokio. No blocking calls on the runtime: use `spawn_blocking` for
  filesystem walks, decoding and other blocking or heavy work.
- SQL goes through the checked `sqlx` macros, with the offline data
  committed.
- Logging: `tracing` with structured fields. Never log secrets.
- `lib.rs` and `mod.rs` files only declare modules and re-export.
- Doc comments (a review rule, not a lint): document an item when its
  name and type leave something out, such as units, invariants, why it
  exists, how it maps to upstream, edge cases, what it does on failure, or
  when it panics. Every module gets a `//!` line, and public functions
  with real behaviour get a `///`. Delete docs that only restate the name.

Project notes:
- `crates/denkeeper-parser/src/patterns.rs` is generated by
  `crates/denkeeper-parser/tools/generate_patterns.py` from upstream's
  parser. Don't edit it by
  hand.
- Upstream's parser test cases are JSON under
  `crates/denkeeper-parser/corpus/` (Radarr's in `corpus/radarr/`,
  Lidarr's in `corpus/lidarr/`; `corpus/convert.py` re-converts them).
  `corpus/DIFFERENCES.md` lists every case that doesn't run and why.
- `crates/denkeeper-server/tests/api_v5/` checks responses against the
  spec. The `ROUTES` list in its `main.rs` must name every served route.
  `api_v3/` and `api_v1/` do the same for Radarr's and Lidarr's APIs,
  `api_sonarr_v3/` for Sonarr's v3.
- Libraries share providers. Indexers, download clients and connections
  are stored once per library and linked (D129 to D131): a change to one
  library's copy must say what happens to the others.
- Dry run mode (D178) runs the whole process sandboxed. File operations go
  through the helpers that plan them (`crate::dry_run`), never straight
  to `std::fs` in a path that acts on the library or downloads.
