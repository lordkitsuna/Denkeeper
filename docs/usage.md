# Using Denkeeper

Denkeeper keeps three libraries side by side: **Series** (as Sonarr),
**Movies** (as Radarr) and **Music** (as Lidarr). Each has its own root
folders, quality and metadata profiles, custom formats, naming and import
lists; indexers, download clients and connections are shared, with a
checkbox per library. Installing it: [install.md](install.md).

## First steps

1. **Root folders.** Settings > Media Management, on its Series, Movies
   and Music tabs: the folders the library lives in.
   Denkeeper's user must be able to write them. Each library's folders
   are its own: a series, movie or artist can't be moved into another
   library's folders, and the recycle bin (Media Management's All tab)
   can't be a library folder or a download client's folder, or hold one.
2. **Quality.** Settings > Profiles, with a tab per library, holds the
   quality profiles; the defaults are upstream's.
   Custom formats and scores, delay profiles and release profiles are next
   to them.
3. **Indexers.** Settings > Indexers: Newznab and Torznab. Tick the
   libraries each one serves. Unticking a library removes the copy the
   form showed. A new one with the same name and connection settings as
   another library's existing copy is linked to that copy (as Prowlarr
   adds one to each app), which is kept, ticked or not; the page says
   so. The same holds for download clients and connections.
4. **Download clients.** Settings > Download Clients: qBittorrent,
   Transmission, Deluge, rTorrent, SABnzbd, NZBGet and the torrent and
   usenet blackholes. Tick the libraries each serves; give each library its
   own category so finished downloads are imported into the right one. If
   the client sees the files under another path than Denkeeper (a
   container, another machine), add a remote path mapping. A client an
   indexer sends its grabs to can't be deleted until the indexer names
   another client or none. Saved passwords and API keys show as
   `********`; changing a client's, indexer's or connection's host or URL
   asks for them again, so they never go to the new address unseen.
5. **Add something.** Series > Add New, Movies > Add New, Music > Add New
   search TMDB (series, movies) and MusicBrainz (artists, albums). Existing
   folders: Series > Library Import, Music > Library Import (below), or
   the Manual Import pages.

From then on Denkeeper refreshes metadata, watches the indexers' RSS
feeds (every 15 minutes), searches for what's missing when asked, sends
releases to the download clients, polls them every minute and imports
finished downloads, renaming them by the naming settings.

## Importing from Sonarr, Radarr and Lidarr

Settings > Import (`/settings/import`) reads the old program's database
(`sonarr.db`, `radarr.db` or `lidarr.db`; say which program it's from)
and brings over the library, its files, tags, root folders, profiles,
custom formats, indexers, download clients, connections, import lists
and more. The old database is only read, never changed, and one from
another program than the one chosen is refused. Dry Run first reports
what would be created, updated or skipped without changing anything
(unrelated to dry run mode below); import once that looks right.

The import writes the settings at once and then adds the library in the
background, a few series, movies or artists at a time, each fetched from
TMDB or MusicBrainz; they appear in the library as they're done. The page
shows the stage, how many are added (as a bar), which ones are being
added now and what failed, and updates itself; it says so if nothing has
moved for a few minutes. Adding goes on after a restart, each item from
where it stopped; if it ever stops, the page's Continue starts it again.
An item that failed after it was added (TMDB or MusicBrainz failing
during its refresh, say) is listed as failed; the next import of the
same program finishes it, with its monitoring and files, on the series,
movie or artist already added. Another import of the same program waits
until the library is in. Recent imports stay listed on the page for 30
days.

The report names, as `WARNING` lines, values that couldn't come as the
old program had them and what was done instead: a language or quality
Denkeeper doesn't know, a priority outside 1 to 50, a custom format or
auto tagging condition with no type. A file that couldn't be stored is a
failure; the rescan after the item's refresh finds it on disk.

The same from a shell (this adds the library before it returns, one item
after another):

```sh
denkeeper --config /etc/denkeeper/config.toml --import-sonarr /path/to/sonarr.db --dry-run
denkeeper --config /etc/denkeeper/config.toml --import-sonarr /path/to/sonarr.db
```

(`--import-radarr`, `--import-lidarr` likewise.) The imports need the
`sqlite3` program; series and movies need a TMDB key, since every item is
fetched again from TMDB (and artists from MusicBrainz). Stop the old
program first, or copy its database, so it isn't written while read.

Turn on [dry run mode](#dry-run-mode) before the first import to see what
Denkeeper would then do with your files before it does any of it.

## Dry run mode

Settings > General > Dry Run. Turning it on restarts Denkeeper so that it
**can't change anything on disk**, and records instead what it would have
done: imports, renames, moves, deletions, grabs sent to download clients,
removals from them, tag and metadata writes, backups, and movies a list
sync's clean would remove from the library. System > Dry Run
lists the plans; every page shows a banner while it's on. Its own
database (the library, settings) still changes normally, so you can add
libraries and edit settings and see what follows; only the records of
files on disk stay as they were.

Nothing is lost by it: downloads stay in the client and pending, held
releases stay held, and turning the mode off (the same switch; another
restart) lets everything go ahead.

How it holds: a supervisor process starts the real server as a child
restricted by **Landlock**, the kernel's sandbox, which then refuses
making, changing or deleting files anywhere but the log folder. Denkeeper
also checks every write itself, so the mode holds without Landlock too;
System > Dry Run says which applies:

- **Full:** Linux 6.2 or newer with Landlock enabled (most distribution
  kernels; check `cat /sys/kernel/security/lsm` lists `landlock`).
- **Partial:** Linux 5.13 to 6.1: Landlock without some rules (truncating
  files), Denkeeper's own checks cover the rest.
- **Unavailable:** no Landlock; only Denkeeper's own checks.

The kernel's answer isn't simply believed: before the server starts, the
sandbox is made to try a write it must refuse (a file in a fresh folder
in the temporary folder). If that write goes through, the mode counts as
Unavailable and the log says why.

## The web UI

- **Series, Movies, Music:** the libraries, each with its index, details
  pages, editing, Add New and Manual Import; Series and Music also have
  Library Import for folders already on disk, Movies has Collections
  and Discover. Interactive search opens its page at once and fills in
  the results when the indexers answer; without JavaScript, Show the
  results runs the search. Sorted by title, the series index has an A–Z
  bar that jumps to each letter's first series.
- **Calendar:** episodes, movies and albums by date; an iCal feed per
  library for calendar programs, in the calendar's iCal Feeds menu (`/feed/v5/calendar/sonarr.ics`,
  `/feed/v3/calendar/radarr.ics`, `/feed/v1/calendar/lidarr.ics`, with
  `?apikey=`, the limited key when one is set).
- **Activity:** the queue (with removal, blocklisting, manual import of
  blocked downloads), history, the blocklist, and Cleanup, which lists
  every library's finished downloads Denkeeper is done with (superseded,
  removed from the library, never imported, not grabbed by Denkeeper)
  and leftovers in the download folders, and the music copies Library
  Import left because the library has a better one, for you to pick and
  remove. Anything with a file hardlinked into the library stays off it,
  and so does a root folder, or any folder holding one or a library
  file, that sits inside a download folder; downloads Denkeeper didn't grab are listed only from a client with
  a category, label or directory set for that library. Leftovers are
  looked for only in a folder the category has to itself (a category
  without its own save path or folder has none), and removed leftovers
  go to the recycle bin when one is set. The
  list comes 50 to a page and can be narrowed to one reason; Pick All on
  This Page checks a page's items, and Clean All takes every item the
  list (or the chosen reason) shows, on every page, to the same
  confirmation before anything goes. Up to ten items are removed at
  once; more are removed in the background, and the page shows how far
  it is. You can leave the page: the removal goes on, after a restart
  too, and the sidebar's activity shows it.
- **Wanted:** missing and cutoff-unmet items, searched from there.
- **Settings:** as above; Settings > General holds sign-in, the account,
  the API key and the limited API key, the proxy, backups and dry run mode; Settings > UI the
  theme; Settings > Import the Sonarr, Radarr and Lidarr imports.
- **System:** status and health, scheduled tasks, backups, Library
  Reset (the music library's records cleared, files kept), the recycle
  bin, events, dry run's plans, log files.

While a search or another task runs, the foot of the sidebar names it
(with its message, if it has one) and counts the tasks waiting, on every
page, and links to System > Tasks; it updates as tasks start and end
(in a background tab it waits, and catches up when you come back).
Frequent housekeeping (download checks, health checks, scheduled import
list syncs and the like) is left out, and an idle queue shows nothing.

## Music already on disk

Music > Library Import adds the albums already in a music root folder,
as they are on disk. Pick the root folder and click "Look at the
folders": Denkeeper walks it for album folders (a folder of tracks, or a
folder of disc folders such as `Disc 1` and `Disc 2`; folders of albums,
such as an artist's, are looked inside), reads the files' tags and asks
MusicBrainz which release each album is, comparing the track list,
durations and titles. With an AcoustID key it also tries the files'
fingerprints. MusicBrainz allows about one request a second, so a large
library takes a while; the page fills in as it goes, 50 albums a page,
and the work goes on after a restart. When MusicBrainz is busy, the
work pauses and tries the same album again, for up to about 18
minutes, before it stops; "Go on" then picks it up. WMA files' tags and
durations are read like any other's, though tags are never written into
WMA files. A root folder that is empty or
missing (a share not mounted yet) is not looked at: the albums listed
for it and your choices stay as they were. A folder inside it that can't
be read (its permissions, a failing disk) is passed over and named at
the top of the page; the albums listed under it, and your choices for
them, are kept until it can be read again. A link pointing nowhere is
simply passed over. A search you start while the work waits for a busy
MusicBrainz is the one the album is identified by.

Adding the confirmed albums waits out a busy MusicBrainz too: the same
album is tried again after a pause, for up to about 55 minutes. If
MusicBrainz is still busy then, adding stops and the albums not added
yet stay queued, not failed. They're added at the next start, or when
you press Add again.

Each album shows the release Denkeeper takes it for and how well its
tracks fit. "Match" means it is sure; "Check" means look before
confirming; "Local" means MusicBrainz has nothing close, so it would be
added as a local album, made from its own tags and file names with the
folder's own cover. For each one you can confirm it, pick another
release, search MusicBrainz yourself, add it as a local album, or leave
it out. "Confirm the sure matches" and "Confirm the local albums"
confirm those at once; "Add confirmed albums" adds them in the
background:
- The album is added with its artist (new artists have no other album
  monitored and the Everything metadata profile, so their soundtracks,
  compilations, EPs and singles show), and nothing is searched for.
- Its files are moved into the artist's folder and renamed by Settings
  > Media Management > Music > Naming (even when renaming is off there), then tagged, with
  the cover embedded. Files already at those names (an album organized
  before a reset) are recorded where they are, and tagged.
- The folder's scans, artwork, logs, cue sheets and notes go with them;
  old playlists, checksum files and Windows' `desktop.ini` and
  thumbnails don't. A `cover.jpg` is left in the album's folder, and the
  old folder is removed once nothing else is left in it.
- Where a folder holds an album twice (FLAC and Opus), the better copy
  is imported. The other copy's files of the tracks it brought are listed
  on Activity > Cleanup as "A better copy is in the library", for you to
  remove or keep; files of tracks it lacks stay where they are. Files the
  library already had are listed as "The library already has this
  track". Removing them sends them to the recycle bin when one is set.

Local albums are never refreshed from MusicBrainz, searched for or
upgraded. Music's View menu switches between Artists and Albums: Albums
shows every album with files as a cover, searchable and paged, with
local ones marked. An artist's page can show only the albums with files.

Artists added by the earlier, artist-first Library Import keep their
folders as their paths, and their albums aren't listed again. To start
over, use System > Library Reset, then Music > Library Import:
1. System > Library Reset shows what goes (artists, albums, track file
   records, extra and metadata file records, music history, Library
   Import's albums and leftovers, held releases, the music blocklist)
   and what stays: every file on disk (nothing is moved, deleted or
   recycled), music root folders, profiles, naming, import lists and
   their exclusions, tags, settings, indexers and download clients.
   Downloads stay in their clients; tracked music downloads only lose
   their link to an artist or album, and Activity > Cleanup keeps
   counting their files as in the library. Every music import list with
   automatic add on is paused, so a list sync doesn't add the artists
   back and search for their albums meanwhile. Music only, for now.
2. Type `RESET MUSIC` and click Reset Music Library. The reset waits for
   running tasks, takes a manual backup first (with the database when
   `[backup] database_dump` is on; without it the backup holds only the
   config file, and the page warns), then clears the records in one go.
   If the backup fails, nothing is reset and System > Tasks says why.
   It is refused in dry run mode (the backup can't be written) and
   while Library Import is adding albums.
3. On Music > Library Import, look at each music root folder again and
   add the albums as above. Once they are added, click "Turn them back
   on" on the notice there: it turns on exactly the import lists the
   reset paused (nothing turns them on by itself; a list you turn on in
   the Music section of Settings > Import Lists is no longer counted).

## Season packs before episodes

A season search (Search Season, a series or missing search, an anime
season) grabs a release that covers the season's wanted episodes before
any single episode, even a single of better quality or a higher custom
format score; singles only fill episodes no pack covers, and a better
one can still come later as an upgrade. A pack isn't refused because a
few of its episodes are already downloading as singles: it's grabbed
for the episodes it brings, and the singles finish. RSS, episode
searches and interactive search keep Sonarr's order.

## A season missing an episode its tracker merged into a pack

Some trackers merge a season's single episodes into a season pack once
the season ends. If one single was missed (Denkeeper was off, or it
never showed in the feed), the episode can then only come in the pack,
which Sonarr refuses: an episode search turns packs down, and the pack
upgrades too few of the season's files. Settings > Media Management >
Series > Options > Season Packs > Replace a Season Missing Episodes
moves such a season onto its pack, searching each season at most once
a day:

- **After the wait below**: once the missing episode aired Wait Before
  Replacing hours ago (24 by default), giving the single time to turn
  up.
- **Once the season's downloads have seeded**: once every single the
  season's files came from has seeded its goal (below).
- **As soon as the pack is found**.

The pack must be the whole season (not its extras or a part) and at
least as good as every file it replaces: quality and revision (a repack
isn't traded for the original), custom format score, and every language
the file is known to have. A season is searched once a day, at most five
seasons an hour, and moved once: a pack that left an episode missing
isn't followed by another. Before it is grabbed, the season's single
downloads are noted; its import then replaces the season's files of the
same quality or better, the old ones going to the recycle bin as with
any upgrade (a file worse than the season's, judged at import, is
skipped and its episode keeps its file). A replacement whose pack fails,
leaves its client, imports nothing or never shows up in the client
within a day ends, its singles left alone.

Each single stays in its client until it has seeded its indexer's seed
time plus Extra Seed Time (7 days by default, as a tracker's count can
lag the client's), and is then removed with its data. A single that was
itself a season pack waits for the longer of the indexer's seed time and
its season pack seed time. A single a library file still comes from (an
episode the pack didn't replace) stays. A single whose files another
torrent in the same category shares (a cross-seed) is removed without
its data; Denkeeper sees only its own category, so a cross-seed in
another category isn't seen, and the same goes for a client's post-import
category: singles moved there are left alone. A single whose indexer
sets no seed time, or whose client doesn't report seed time (Deluge,
rTorrent), is never removed on its own: it shows on Activity > Cleanup
once nothing in the library links to it.

A season's menu on the series page also has **Replace with Season Pack**,
whatever the option says, for any season with files. Its page lists
each download the season's files came from with its seed time, its
indexer's goal and whether it has seeded the goal plus the margin, and
the shortest seed time so far, for a download with no goal set. Search
for Season Packs lists the packs that lose nothing against the season's
files; Replace Season grabs the one picked, and the rest goes as above.

## Custom formats by indexer

Besides upstream's conditions, a series or movie custom format can test
the indexer: the Indexer condition is a regular expression on the
indexer's name. A file remembers the indexer it was grabbed from, so it
scores as its release did; files found by a scan or imported from
another program don't know theirs and never match.

## Albums in one file with a cue sheet

A download (or a folder given to Downloaded Albums Scan) holding a
whole album in one FLAC, WAV or AIFF file, with the `.cue` sheet that
says where each track starts, is cut into one FLAC file per track
before the import. Nothing is lost (the tracks hold exactly the image's
audio), and each track is tagged from the sheet so the album is
identified as usual. The cut tracks are made in a `.denkeeper-split`
folder beside the image and moved into the library. The image and its
sheet stay where they were, so a torrent can keep seeding. Images in
Monkey's Audio (`.ape`), WavPack or TTA, or in a lossy format, are left
whole. Manual Import doesn't cut images yet. In dry run mode the cuts
are only planned.

## Media management options

Settings > Media Management has a tab per library and an All tab. The
All tab holds the options the libraries share: importing, hardlinks and
reflinks, propers, analysing video files, the recycle bin and
permissions. Each library's tab has its root folders, a Naming button
(the series' naming is on the tab itself) and an Options button for its
own options:
- **Series:** Create Empty Series Folders, Episode Title Required,
  Unmonitor Deleted Episodes, Change File Date, the season pack upgrade
  and Season Packs.
- **Movies:** Create Empty Movie Folders (a disk scan makes the missing
  movie folders) and Unmonitor Deleted Movies.
- **Music:** Create Empty Artist Folders, Unmonitor Deleted Tracks (RSS
  sync passes over an album whose track files went missing from disk),
  Allow Fingerprinting (always, for new imports only or never; it needs
  an AcoustID key) and Change File Date (none, or the album's release
  date).

Profiles, Quality, Custom Formats and Import Lists have a tab per
library in the same way. The movies' certification country and the
music's audio tag writing are on Settings > Metadata, beside the
metadata files.

**Analyse video files** needs `ffprobe` installed (System > Status
says whether Denkeeper found it). With it, a video's own resolution
settles its quality, and its audio tracks' languages its languages, as
the file is imported or found by a scan. A download's files are always
read; files already in the library only with this option on.

Radarr's movie file date and Lidarr's Watch Root Folders for file
changes aren't on the page, as Denkeeper doesn't act on them yet; what
Radarr's and Lidarr's APIs set for them is kept.

### Reflinks

**Use Reflinks** (off by default; Denkeeper's own, so it isn't in the
Sonarr, Radarr or Lidarr API resources, and a client saving them leaves
it as it is) makes a reflink of each file that would be hardlinked or
copied into the library: a torrent's files and their extra files,
whether Use Hardlinks instead of Copy is on or off, and a usenet
download that can't simply be moved. A reflink is a file of its own that shares the
download's data blocks: it takes no extra space until one of the two
copies changes, and retagging or otherwise rewriting the library's file
never touches the copy the client seeds. Where no reflink can be made,
the import goes on as before: a hardlink, else a copy (with Hardlinks
Only on, a hardlink or the import fails).

Reflinks need both files on one filesystem that makes them: Btrfs, XFS
made with `reflink=1` (the default since xfsprogs 5.1), bcachefs, and
ZFS 2.2 or later with block cloning turned on. ext4, tmpfs and most
network shares (NFS, SMB) don't, unless the server behind the share
does and passes reflinks through.

While the option is on, the page has a **Replace hardlinked library
files with reflinks** button. It queues a task (System > Tasks) that
goes through every recorded episode, movie and track file, extra
versions' files included, and replaces each one that has another hard
link (the download's) by a reflink of itself, with the same contents,
permissions, dates and extended attributes (an ACL among them; a file
whose ACL can't be kept is left as it is); the download's file isn't
touched. A file on a filesystem without reflinks is left as it is, and
the rest of that filesystem is skipped. A file Btrfs won't clone on its
own (one with copy-on-write turned off, `chattr +C`, beside files with
it on) counts as failed and the others are still tried. The reflinks
are recorded a few files at a time as the task goes, so a task stopped
part way (a restart) leaves at most its last few unrecorded, and running
it again skips the files already converted.
The task's message says how many files were converted, skipped (and on
how many filesystems) and failed; System > Events names each one that
failed and why. In dry run mode each conversion is only planned.

**Warning:** tools that decide what a torrent client may delete by
looking for hardlinks, such as qbit_manage's `noHL` tag or cross-seed
setups that do the same, see a reflinked file as not linked into the
library, and may remove the torrent (and its data) or treat it as
unused. Leave Use Reflinks off, and don't use the button, if you rely on
such a tool. Denkeeper's own Activity > Cleanup knows the reflinks
Denkeeper made, on import and by the button's task, and keeps those
downloads off its list as it keeps hardlinked ones, through renames and
moves within the same filesystem. It also keeps a download whose file
shares blocks on the disk with a library file, as a reflink another tool
made does: it asks the filesystem where the middle of each file sits,
which Btrfs, XFS and bcachefs answer (ZFS doesn't, so there such a
download is listed like any other; removing it leaves the library's file
whole). A plain copy shares no blocks and is listed. The first time the
list finds a download that shares blocks, it reads every library file's,
so that page load takes longer.

## Recycle bin

With a recycle bin set (Media Management's All tab), deleted
and replaced files wait there. System > Recycle Bin lists them: Restore
puts a file back in its series', movie's or artist's folder and rescans
it, Delete removes one for good, and Empty Recycle Bin removes them all.
Files of a deleted series, movie or artist can't be restored there, as
nothing in the library has their folder any more. If the stored
recycle bin setting can't be read, nothing is deleted or recycled (and
the bin isn't cleaned up) until Media Management is saved with a bin
again; it is never taken as "no bin". System > Status warns about it,
and System > Recycle Bin says the bin is unknown. The settings form
shows the bin empty then, and saving it is refused until it names a
bin's path; "no bin" can be chosen once the setting reads again.

## Health issues

System > Status lists every library's health issues. Hide one with
Snooze a day, Snooze a week or Dismiss: it leaves the page, the APIs'
health lists and the connections' health notices until it is restored
from Hidden issues below, the snooze runs out, or its message changes.

## Custom filters

The Series and Movies lists' Filter menus end in Custom Filters…,
where a filter is built from rows (a field, a test, a value). Rows
joined by "and" must all match; "or" starts a new group, and an item
matches when every row of any one group does: *A and B or C* means
(A and B) or C. Saved filters appear in the Filter menu.

## Stalled downloads

Settings > Download Clients > Options > Fail Stalled Downloads After
fails a download Denkeeper grabbed once it hasn't moved for that many
minutes: it is blocklisted, removed from the client and, if Redownload
Failed is on, searched for again, as a download the client failed
would be. Queued and paused downloads don't count, and the clock
starts again when they resume. 0 (the default) leaves stalled
downloads alone.

## Downloads waiting for removal

Sometimes a show or movie download finishes and none of its files is an
upgrade of what the library has. Its quality might be lower, it might be
an older revision, or its custom format score might be lower. Sonarr and
Radarr call such a download imported, and with Remove Completed on the
client then deletes it with its data. That can be a release you grabbed
yourself, or a torrent a private tracker still wants seeded. Denkeeper
imports nothing from it and keeps it in the client, waiting for removal.
It is never removed on its own unless you choose a removal for it.
Samples and extras don't count. A pack that imported some of its files
is done as before, even if the rest weren't upgrades. Music downloads
never wait.

The APIs' queues show such a download as `importBlocked`, with each
file's reason in its status messages. Activity > Queue lists every
library's waiting downloads in their own section above the queue, and
each has three actions:

- **Import anyway** imports its files without the not-an-upgrade
  checks. Every other check still applies. Each file replaces the
  library's file as an upgrade would: the old one goes to the recycle
  bin, and history and connections hear of it.
- **Remove now** removes it from the client, with its data or without.
- **Remove later** removes it, with its data, at the first poll after
  one of these:
  - its client's seed goal is met;
  - a number of days has passed.

  "Never" goes back to waiting until you act. The seed goal is the one
  the client reports for removing completed downloads, whether or not
  Remove Completed is on, and a later removal happens either way. A
  torrent blackhole with Read Only on has none: another client seeds
  from its watch folder, so Denkeeper never removes anything from it,
  even with Remove Completed on.

Settings > Download Clients > Options > "Downloads not imported as
upgrades: remove after the client's seed goal" gives every new waiting
download the seed goal removal. It is off by default.

A download that has waited more than 7 days shows on System > Status as
a health warning that names it. The warning's Queue link opens
Activity > Queue.

## Episode numbering

TMDB numbers a show in its aired order, and many shows also have
episode groups: other numberings people add to TMDB, such as an anime's
seasons or cours where the aired order has one long season. A series'
Edit page has **Episode Numbering** when it has more than one: pick the
numbering your files follow, and the seasons, episodes and new file names
follow it. Existing files keep their names until Organize renames them.

When two numberings read a file name differently (`S03E01` is episode
49 in one group and 25 in another), the numbering you picked here
decides it, the aired order included, and scans and imports link the
file. Picking one scans the series. Until you pick one (**Not picked**,
the aired order shown), such a file is left alone instead of guessed:
scans leave it unmatched, unless the series' scene numbering (XEM)
reads it as the aired order does, which settles it. Manual Import on the series page lists the
series folder's files: such a file comes unchecked, with the episodes
the aired order reads it as filled in and what each numbering reads it
as, so you check them and import. Files already stored come unchecked
too.

Changing the numbering scans the series. Files linked to the episodes
another numbering reads their names as move to the episodes the new one
reads them as, so files matched before the change follow it. Only the
links change: no file is renamed or moved on disk. A file you placed on
episodes its name doesn't point to stays where you put it, also when
another numbering would read its name that way: Manual Import marks it,
and scans leave a marked file alone until you place it again where its
name puts it, or it is replaced. When two
files would end up on one episode, neither moves; Manual Import settles
them.

## When TMDB changes a series

A refresh takes what TMDB says now, but it doesn't lose what you have:

- An episode TMDB re-creates under a new id at the same season and
  episode number (anime restructures do this) stays the same episode,
  with its history, monitoring and file.
- When TMDB withdraws the episode group a series is displayed in
  (Season Type), another group of the same kind is displayed if TMDB has
  one, else TMDB's aired order; a later rename of the files uses its
  numbers. The log warns which ordering replaced which.
- A season TMDB answers with no episodes, or a series it answers with no
  episodes at all, is taken for a bad answer, not a removal: those
  episodes stay as they were. The log warns. Everything else from that refresh still applies.
- A series TMDB no longer has (its page answers "not found") is marked
  Deleted, as Sonarr does, and its refresh fails; its episodes and files
  stay. If TMDB has it again later, the next refresh sets its status
  back. An episode group TMDB lists but can't find is skipped, its
  ordering kept as it was, and the rest of the refresh goes on.

## Deleting a series, movie or artist

Deleting one also removes its downloads from the download client, with
their data, finished or not, as Activity > Cleanup would remove them.
Only downloads Denkeeper grabbed for it go: one someone else added to
the client, even under Denkeeper's category and named for the deleted
item, stays. A download with a file still hardlinked into the library
stays. To
keep seeding them (private trackers' seeding rules), turn off
Settings > Download Clients > Options > Remove Downloads of Deleted
Items; they then wait on Activity > Cleanup's list.

## Several versions of a series or movie

A series or movie can keep extra versions beside the main one, such as
a 2160p copy next to a 1080p one, or a dub next to the original. Add
them in the Versions section of the series' or movie's page: each has
a name and its own quality profile, and can be monitored or not.

- A version's files sit in the same folder as the main ones, named as
  the main file would be with ` - name` at the end
  (`Movie (2020) - 2160p.mkv`). Name a file so by hand and a rescan
  takes it as the version's. A version can't be named as a quality
  (`WEBDL-1080p`): a naming format ending in ` - {Quality Title}`
  would make main files read as the version's.
- Automatic searches and RSS sync judge what they find for each
  monitored version too, so one search serves them all; a version's
  row also has its own Search and Interactive search (by season for a
  series).
- A version's downloads, history and failures are its own; the
  blocklist is shared. Renaming the whole series or movie renames its
  versions' files.
- Versions get no extras or metadata files, and connections hear only
  of the main version's files. Programs using the Sonarr or Radarr
  API, and manual import, see only the main version: manual import
  leaves a version's files out and won't take one as a main file.
- A series' Manual Import page has a Version column for a series with
  versions: pick a version to import a file into it instead of the
  main version (a download grabbed for a version starts on that
  version). The file is named with the version's ending and replaces
  only that version's file. A file already in the series folder can't
  be imported into a version: rename it with the version's ending and
  rescan instead.
- Removing a version sends its files to the recycle bin. Music has no
  versions.

## Signing in

Settings > General > Security:

- **Forms** (the default): the sign-in page. Five failed attempts from
  one address (an IPv6 /64) lock it out for five minutes.
- **Disabled for local addresses:** private-network addresses skip the
  form, but only when they ask for Denkeeper by an IP address, by
  `localhost` or by a name listed in `allowed_hosts` in the config (this
  stops DNS rebinding). Add the LAN names you use, such as
  `allowed_hosts = ["denkeeper.lan"]`. A client that saves Allowed Hosts
  in the general settings writes this list to the config file; like
  the other config file settings, it applies after a restart. Behind a
  proxy on the same machine, the proxy must set `X-Forwarded-For` (nginx:
  `proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;`):
  without it every visitor arrives from the proxy's loopback address and
  counts as local. An address there that can't be read counts as not
  local.
- **External:** a proxy in front (Authelia, Authentik, oauth2-proxy) does
  the signing in. Requests through the Unix socket are let in this way.
  So are requests from loopback or `trusted_networks` over TCP, but only
  when every host name they carry (`Host`, `X-Forwarded-Host`) is an IP
  address, `localhost` or listed in `allowed_hosts`: add the name the
  proxy serves Denkeeper under. Anything else gets the form. Over TCP
  Denkeeper can't tell the proxy from any other program on a trusted
  address, so with External anyone who can reach the port from loopback
  or a `trusted_networks` address is let in: use the Unix socket, or
  keep the port closed to everything but the proxy, and list in
  `trusted_networks` only the proxy's own address. A client on a trusted
  address can also set `X-Forwarded-For` to any address (for "Disabled
  for local addresses").

## Other programs

Programs that talk to Sonarr, Radarr or Lidarr can talk to Denkeeper with
its API key (`X-Api-Key` header or `?apikey=`):

- Sonarr's **API v5** at `/api/v5`;
- Sonarr's **API v3** at `/sonarr/api/v3`: give a program that speaks
  Sonarr v3 (Ombi) the base URL `http://host:8989/sonarr`, so it asks
  for `/sonarr/api/v3/...`;
- Radarr's **API v3** at `/api/v3`;
- Lidarr's **API v1** at `/api/v1`.

Each is also under its program's prefix: `/sonarr/api/v5`,
`/radarr/api/v3` and `/lidarr/api/v1` are the same as the plain paths,
so a program can be given `http://host:8989/sonarr`, `/radarr` or
`/lidarr` as its base URL. Sonarr's v3 is tested against the calls Ombi
makes; other programs that speak it may work but haven't been checked.

All three share one API key and one library database. With `url_base`
set, the paths start with it, and the program prefixes come after it:
with `url_base = "/sonarr"`, Sonarr's v3 is `/sonarr/sonarr/api/v3` (give
Ombi the base URL `/sonarr/sonarr`), while `/sonarr/api/v3` is Radarr's.

A **limited API key** (Settings > General, Make Key) is for a program
that only needs to look, such as the Foxden media server: it reads
series, episodes, movies, artists, albums, tracks, their files,
calendars, Wanted, the queue and system status, and can start searches
(for episodes, seasons, series, movies, albums and artists). It can't
see or change settings, indexers, download clients, connections,
backups or logs; those answer 403. New Key replaces it and Remove
takes it away, both at once.

## Logs and troubleshooting

- Log files: the `[log] directory`, one file a day, older days packed into
  `archive.log.zst` (`zstdcat` reads it); also System > Log Files and
  System > Events. `level = "debug"` or `RUST_LOG` for more.
- System > Status shows health problems: unreachable clients and
  indexers, missing root folders, failed backups or restores.
- `GET /ping` answers without the API key: for monitoring.
- Forgot the password: `denkeeper --reset-password`.
- A download that won't import: the queue says why. Symbolic links inside
  a download are left out of its import (one could point anywhere);
  Manual Import and library scans still follow them, into linked folders
  too (a folder on another disk linked into a root folder is scanned
  with the rest). A download whose
  import hit a database error shows "Import failed" and is tried again
  at the next poll.
- Writing tags into music files (Settings > Metadata) writes a copy and puts
  it in place of the file: a track hardlinked to a download stops sharing
  it, so the copy the client seeds is never changed.
- "Database not reachable" at start: Denkeeper keeps retrying; check
  `DENKEEPER_DATABASE_URL` and that the server is PostgreSQL 19 or newer.
