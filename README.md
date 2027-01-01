# Denkeeper

TV series, movies and music in one program. Denkeeper does what Sonarr,
Radarr and Lidarr do: it watches your indexers, grabs releases, sends them
to your download client, imports and renames finished downloads, and keeps
your library's metadata current. It is written from scratch in Rust,
serves all three programs' APIs, and adds the features their users have
asked for for years.

- [Installing](docs/install.md)
- [Using it](docs/usage.md)
- [Configuration example](docs/config.example.toml)

## Why rewrite it?

Sonarr, Radarr and Lidarr are good programs, and Denkeeper copies their
behaviour closely. Their decision rules, parsers and test cases are
ported, so a release Sonarr would grab, Denkeeper grabs too. But they are
three separate installs of one shared codebase, each with its own
database, its own copy of every indexer and download client, and its own
long list of feature requests. Denkeeper is one program with three
libraries. It runs on PostgreSQL, keeps all of its state in the database,
and works through that list of requests.

## What it does that the originals don't

### One program for everything
- **Series, movies and music side by side**, each with its own root
  folders, profiles, custom formats, naming rules and import lists.
- **Indexers, download clients and connections set up once**, with a
  checkbox for each library they serve.
- **One settings page per topic.** Media Management, Profiles, Quality,
  Custom Formats and Import Lists each have a tab for Series, Movies and
  Music, and Media Management an All tab for the options the three
  share.
- **All three programs' APIs on one port and one API key**: Sonarr's v5
  at `/api/v5` and its v3 at `/sonarr/api/v3`, Radarr's v3 at `/api/v3`
  and Lidarr's v1 at `/api/v1`. Each is also under its program's prefix
  (`/sonarr`, `/radarr`, `/lidarr`), so a tool can be given
  `http://host:8989/sonarr` as its Sonarr. Tools that speak those APIs,
  such as Ombi, can talk to it.
- **Imports from existing Sonarr, Radarr and Lidarr databases.** They bring
  over the library, its files, profiles, custom formats, indexers,
  clients, connections and lists, from one page that tells them apart.
  Each import can first report what it would create, update or skip. The
  settings come at once and the library follows in the background, with
  a progress bar and what is being added. The old database is only read,
  never changed.

### More than one version of a series or movie
Keep a 4K and a 1080p copy, or a remux beside a smaller encode. Each
version has its own quality profile, searches, downloads, history and
files, and lives in the same folder with a ` - {name}` suffix. Sonarr's,
Radarr's and Lidarr's APIs still see only the main version, so other
tools aren't confused. This is the most-wanted request in all three
projects ([Sonarr#4551](https://github.com/Sonarr/Sonarr/issues/4551),
[Radarr#1910](https://github.com/Radarr/Radarr/issues/1910)).

### Shows whose numbering doesn't agree
Sonarr gives each series one numbering and expects every release and file
to follow it. That breaks on anime and on shows like Kim Possible, whose
files may follow a DVD or production order rather than the order they
aired. Denkeeper treats an episode as content and the numbers as labels:

- **Every ordering of a series is kept side by side:** TMDB's aired order,
  each of TMDB's episode groups (DVD, production, story or absolute
  order) and XEM's scene numbering. You pick which one the pages show.
  Changing it renames your files; it never re-matches them.
- **Releases and files are read in every ordering.** When the orderings
  disagree, an episode title in the name decides, then the numbering you
  picked on the series' Edit page. XEM's scene numbering can confirm the
  aired order's reading. A file named `S02E05` in DVD order lands on the
  right episode when its title says which one it is.
- **Episode titles in file names are checked.** A file whose number
  points at one episode while its name carries another's title waits
  for you instead of importing over the wrong one. Sonarr reads titles
  only for specials.
- **It doesn't guess with your files.** If two orderings read a file
  differently and nothing settles it, the import waits for you in Manual
  Import instead of overwriting the wrong episode.
- **Multi-part anime seasons** (`S01 Part 2`, `Cour 2`, `Vol 2`) map to that
  part of the season: a TMDB episode group that names the part, or else
  the season split at its breaks in air dates. Sonarr parses the part
  number and then rejects the pack.
- **Absolute numbers** come from TMDB's absolute order where it has one,
  and otherwise count episodes in aired order across seasons, as most
  anime is numbered. A `[Group] Show - 12` release matches episode 12
  even when the series isn't set to Anime; Sonarr matches it only in an
  Anime series.
- **What you choose in interactive search is kept.** When you grab a
  release and say which episodes it holds, that choice stays with the
  download and is used when it imports. Sonarr uses it only for the grab.

### Downloads that look after themselves
- **Stalled downloads are failed, blocklisted and searched again** after
  the minutes you choose. Time only counts while the client is reachable,
  so an outage, a restart or a paused queue doesn't fail anything.
  Torrents that Transmission holds stopped or checking never count. You no
  longer need Decluttarr, Cleanuparr or Swaparr for this
  ([Sonarr#958](https://github.com/Sonarr/Sonarr/issues/958)).
- **No more "already imported" downloads stuck in the queue.** Sonarr
  keeps re-importing a finished download until every episode its title
  promised has been imported. A pack missing an episode never gets there,
  so on the next poll it rejects its own files as "already imported" and
  the item stays blocked until you remove it. Denkeeper records each
  file's outcome (imported, skipped as a sample, extra or non-upgrade, or
  rejected) and lets the download leave the queue as soon as no file is
  left that needs you. Episodes the release didn't hold stay missing and
  are searched for as usual. Only a real problem, such as an unknown
  series, a file it can't parse or a permissions error, keeps a download
  in the queue. Movies and music work the same way.
- **Deleting a series, movie or artist removes its downloads from the
  client.** If you keep the files, downloads hardlinked to them are left
  seeding ([Radarr#3918](https://github.com/Radarr/Radarr/issues/3918)).
- **Downloads that weren't an upgrade wait for you.** When none of a
  finished download's files beats what the library has, Sonarr and
  Radarr call it imported and the client deletes it with its data, even
  a torrent a private tracker wants seeded. Denkeeper keeps it in the
  client, waiting for removal: import it anyway, remove it now, or remove
  it later, once the client's seed goal is met or after some days.
- **Download Cleanup** (Activity > Cleanup) lists what in your download
  folders no longer serves the library: upgraded, removed, never imported
  or not grabbed by Denkeeper. Before listing anything it checks for
  hardlinks into the library and for reflinks, including ones another
  tool made (on Btrfs, XFS and bcachefs). The list is paged and
  filtered by reason, and you pick what goes, a page at a time or all
  at once. A large cleanup runs in the background with a progress bar,
  and carries on after a restart.
- **Reflinks before hardlinks** (Btrfs, XFS, bcachefs, ZFS). A reflink
  takes no extra space, as a hardlink doesn't, but the library's copy is
  a file of its own, so retagging or rewriting it never touches the copy
  your client seeds. It's off by default, and one task turns the
  library's existing hardlinks into reflinks. Upstream has nothing like
  it.
- **Season packs replace a season's singles.** Trackers such as BTN merge
  a finished season's episodes into one pack, so a season that missed
  one single never completes. Optionally, once the season has aired and
  the wait you choose has passed (some hours, until the singles have
  seeded, or none), Denkeeper grabs the pack, never at a lower quality
  or custom format score, and imports it over the singles. The single
  downloads are removed only after they have seeded their goal plus a
  margin. A season's menu also has Replace with Season
  Pack, which shows where each single's seeding stands first.
- **Hardlinks Only:** an import fails rather than copying when a hardlink
  isn't possible ([Sonarr#6260](https://github.com/Sonarr/Sonarr/issues/6260)).

### Trying things safely
- **Dry run mode.** One switch restarts Denkeeper with the Linux kernel
  (Landlock) refusing every write to disk, proved by a test write at
  start. You can add a library, run
  imports and searches, and System > Dry Run lists every move, rename,
  delete and grab it would have made. A good first step after importing
  from Sonarr, Radarr or Lidarr.
- **A Recycle Bin page:** browse what was recycled, restore it or empty
  the bin ([Sonarr#1984](https://github.com/Sonarr/Sonarr/issues/1984)).
- **Pause all tasks and cancel the queued ones**, a panic button for
  when something is going wrong
  ([Sonarr#1194](https://github.com/Sonarr/Sonarr/issues/1194)).
- **Rename previews** before a mass rename from select mode.
- **A music library reset** (System > Library Reset) clears every music
  record after taking a backup, leaving the files where they are, so
  Library Import can start over.

### Searching and the library
- **Season packs before episodes.** A season search grabs the release
  that covers the season before any lone episode, even a better one, so
  a pilot listed beside the pack can't keep the pack from being grabbed.
  A pack isn't refused because a few of its episodes are already
  downloading.
- **Your own words in interactive search**, plus previous and next
  episode links on the search page. The page opens at once and fills in
  as the indexers answer.
- **Running tasks in the sidebar**, live: searches, RSS sync, imports
  and how many are queued.
- **Blocklist a release straight from the search results**
  ([Radarr#5911](https://github.com/Radarr/Radarr/issues/5911)).
- **A custom format condition on the indexer** a release came from
  ([Radarr#6697](https://github.com/Radarr/Radarr/issues/6697)).
- **RSS sync intervals up to a day.** Delayed releases still go when due,
  on their own 15-minute schedule.
- **RSS sync asks each feed only for what's new**, back to the last
  release it saw.
- **Custom filters with OR groups**, for series and movies
  ([Sonarr#4987](https://github.com/Sonarr/Sonarr/issues/4987)).
- **A movie's alternate or original title** for display, file names and
  new folders ([Radarr#1447](https://github.com/Radarr/Radarr/issues/1447)).
- **Media info from ffprobe**, when it's installed: a file's quality and
  language come from its video and audio streams as well as its name, as
  in Sonarr and Radarr. Without ffprobe nothing changes.
- **Health warnings you can dismiss or snooze**
  ([Radarr#7570](https://github.com/Radarr/Radarr/issues/7570)), and
  indexer warnings that say why the indexer is resting.
- **A warning before you leave a form you haven't saved.**

### Music
- **Music that was never in Lidarr, however it's sorted.** Music >
  Library Import walks a root folder for albums wherever they are: loose
  folders, disc folders, folders of albums, or the same album twice in
  two formats. It identifies each one as a MusicBrainz release from its
  tags, track list, durations and titles, plus audio fingerprints with
  an AcoustID key. You review the matches before anything is added. The
  album's files are then moved into an Artist/Album folder, renamed,
  tagged and given their cover. Where an album is there twice, the
  better copy is imported and the other is listed on Cleanup.
  MusicBrainz's busy spells are waited out, and WMA tags are read too.
- **Local albums** for releases MusicBrainz doesn't know (bootlegs, rips,
  your own recordings). They're added from their own tags and file names
  with their folder's cover, and are never refreshed, searched for or
  replaced. Lidarr can only leave them unmapped.
- **Single-file albums with a cue sheet are cut into FLAC tracks**,
  losslessly, tagged from the sheet and imported like any album. This is
  Lidarr's most-asked-for import feature
  ([Lidarr#515](https://github.com/Lidarr/Lidarr/issues/515)).
- **Audio fingerprints computed in Rust.** AcoustID identification needs
  no `fpcalc` binary.
- **Artist aliases used in indexer searches**
  ([Lidarr#3481](https://github.com/Lidarr/Lidarr/issues/3481)).
- **Monitoring by release type** on the artist page, and **MusicBrainz
  links pasted into Add New**.
- **The DSD quality**, the Unknown, Cancelled, Withdrawn and Expunged
  release statuses, and **your own MusicBrainz mirror**.
- **Naming tokens** for an album's primary and secondary types, and
  artist folders by sort name ("Beatles, The").

## Under the hood

- **PostgreSQL** is the only database. Integrity rules live in the schema,
  and backups can include a `pg_dump` that System > Backup restores.
- **State lives in the database.** Downloads, commands, imports and their
  outcomes are written before anything acts on them. After a restart or a
  crash it still knows every download and queued job.
- **A server-rendered web UI** with very little JavaScript. Simple
  buttons act in place, without reloading the page. It works at
  phone, tablet and desktop widths, in light and dark themes.
- **Built for a reverse proxy:** it listens on a Unix socket behind nginx,
  with TCP as the fallback. Sign-in uses argon2id passwords with a
  lockout, or is left to your proxy ("External", trusted only from the
  proxy).
- **Pure Rust**, with no .NET runtime and no C libraries: one binary.
  ffprobe, for media info, is an optional outside program.
- **A limited API key** that can read the library and queue searches,
  and nothing else, for a media server checking for gaps before it
  plays the next episode.
- **Small and fast.** On the same 528-series library, Sonarr 4 used
  166 MiB at idle and Denkeeper 16 MiB (68 MiB with its PostgreSQL
  processes). The whole-library API call took 139 ms on Sonarr and 14 ms on
  Denkeeper. These are early measurements, from before movies and music
  were added; details are in
  [docs/upstream-comparison.md](docs/upstream-comparison.md).
- **Metadata from TMDB** for series and movies, on your own free API key,
  and from MusicBrainz for music. It doesn't use Sonarr's own metadata
  service, which exists for Sonarr.

## What it doesn't do

Be sure these are acceptable before you switch:

- **Sonarr's API v3 needs the `/sonarr` base URL**, because Radarr's v3
  has the plain `/api/v3`. It is tested against the calls Ombi makes;
  other tools that speak it (Overseerr and Jellyseerr, Prowlarr's app
  sync, Recyclarr) may work but haven't been checked.
- **Linux only**, and **PostgreSQL 19 or newer**. You build it from source
  with stable Rust; there are no packages or container images yet.
- **No TVDB.** Series metadata comes from TMDB, which needs your own API
  key.
- **Fewer integrations.** Indexers are Newznab and Torznab (Jackett or
  Prowlarr in front of anything else). Download clients are qBittorrent,
  Transmission, Deluge, rTorrent, SABnzbd, NZBGet and the torrent and
  usenet blackholes. Connections are Discord, Telegram, Emby / Jellyfin
  and webhooks.
- **Young.** It runs a real library every day and has a large test suite,
  but it has far fewer users than the programs it replaces. Keep your old
  install, or its database, until you're happy, and try dry run mode
  first.

## Getting started

1. Install PostgreSQL 19 and build Denkeeper:
   `cargo build --release --locked -p denkeeper-server`.
2. Create its database, write a config file (a TMDB key, the listen
   socket or port) and run it under systemd behind nginx. The
   [install guide](docs/install.md) has every step, with example
   [config](docs/config.example.toml), [service](docs/denkeeper.example.service)
   and [nginx](docs/nginx.example.conf) files.
3. Sign in with the account printed in the log at first start. Then
   either import your Sonarr, Radarr or Lidarr database, or add root
   folders, indexers and a download client by hand. The
   [usage guide](docs/usage.md) explains each part.

## For contributors

Start with [AGENTS.md](AGENTS.md). It is written for coding agents and
the people directing them, and its rules apply to human contributors too.
It covers the fixed decisions, the files to read, how to make a change and
the checks to run before each commit. Other useful files:

- [docs/code-map.md](docs/code-map.md): where everything is.
- [docs/dev-environment.md](docs/dev-environment.md): the toolchain, the
  test database and the upstream sources.
- [docs/DECISIONS.md](docs/DECISIONS.md): every design decision and why it
  was made.
- `STYLE.md`: the Rust style guide.
- `PLAN.md`, `PROGRESS.md` and `HISTORY.md`: the roadmap, where it stands,
  and what each step built.

## License and credits

GPL-3.0-only (see `LICENSE`). Behaviour, parsers and test cases are
ported from [Sonarr](https://github.com/Sonarr/Sonarr),
[Radarr](https://github.com/Radarr/Radarr) and
[Lidarr](https://github.com/Lidarr/Lidarr), all GPLv3. Thanks to their
authors. Denkeeper is not affiliated with or endorsed by any of those
projects. It is the sister project of Foxden, a Rust rewrite of Jellyfin.
Denkeeper was formerly called sonarr-rs.
