# Installing Denkeeper

Denkeeper manages TV series, movies and music in one program: it does what
Sonarr, Radarr and Lidarr do, serves their APIs (Sonarr's v5 at `/api/v5` and
its v3 at `/sonarr/api/v3`, Radarr's v3 at `/api/v3`, Lidarr's v1 at
`/api/v1`) and has its own web UI.
This guide sets it up on a Linux server behind nginx. For what each setting
does once it runs, see [usage.md](usage.md).

## What you need

- **Linux.** Denkeeper is built and tested on Linux. Dry run mode's kernel
  sandbox needs Landlock (see [Dry run mode](usage.md#dry-run-mode)).
- **PostgreSQL 19 or newer.** It is the only database Denkeeper supports;
  Denkeeper refuses to start against an older server.
- **Rust, the latest stable release** (1.100 or newer), to build it.
  Everything is pure Rust: no OpenSSL or other C libraries to install.
- **A TMDB API key** for series and movies (free for non-commercial use:
  your TMDB account settings, under API). Music uses MusicBrainz and needs
  no key.
- Optional:
  - `sqlite3`, to import a Sonarr, Radarr or Lidarr database;
  - `zstd`, for well-compressed log archives;
  - `pg_dump`, `pg_restore` and `psql` from PostgreSQL 19, for backups that
    include the database and for restoring them;
  - nginx (or another reverse proxy) for TLS and HTTP/2.
  - `ffprobe` (part of FFmpeg), to read the resolution and audio languages
    of video files as they're imported, as Sonarr and Radarr do. Denkeeper
    looks for it on `PATH` when it starts.
  - a fanart.tv key (artist images) and an AcoustID key (identifying music
    by its audio fingerprint).

## 1. Build

```sh
git clone <this repository> denkeeper
cd denkeeper
cargo build --release --locked -p denkeeper-server
sudo install -m 0755 target/release/denkeeper /usr/local/bin/denkeeper
denkeeper --version
```

The build needs no database: the SQL queries are checked against the
offline data committed in `.sqlx/`.

## 2. Create the database

As the PostgreSQL superuser:

```sh
sudo -u postgres psql <<'SQL'
CREATE ROLE denkeeper LOGIN PASSWORD 'choose-a-password';
CREATE DATABASE denkeeper OWNER denkeeper;
SQL
```

Denkeeper creates its tables itself on first start and upgrades them on
every later start (migrations run before it serves). The role must own the
database's `public` schema, which a database it owns does.

**Several PostgreSQL versions installed?** Each server has its own socket
folder and port, and `psql` without options talks to the default one,
which may not be 19. Point the commands at the right server and check its
version first:

```sh
sudo -u postgres psql -h /run/postgresql19 -p 5433 -c 'SELECT version();'
sudo -u postgres psql -h /run/postgresql19 -p 5433 <<'SQL'
CREATE ROLE denkeeper LOGIN PASSWORD 'choose-a-password';
CREATE DATABASE denkeeper OWNER denkeeper;
SQL
```

(`export PGHOST=/run/postgresql19 PGPORT=5433` does the same for every
command in that shell.)

A local Unix socket connection works too. In the URL, the socket folder
and everything else go in the query, after `?`, not between `@` and `/`:

```text
postgres:///denkeeper?host=/run/postgresql
postgres:///denkeeper?host=/run/postgresql19&port=5433&user=denkeeper&password=secret
```

The port still counts over a socket: it names the socket's file
(`.s.PGSQL.5433`). With peer or trust authentication for that role in
`pg_hba.conf`, leave the password out. A password with `@ & / # % + ?` or
spaces in it is percent-encoded (`@` is `%40`, `&` is `%26`, `/` is `%2F`,
`#` is `%23`, `%` is `%25`, `+` is `%2B`).

## 3. Create a user and folders

```sh
sudo useradd --system --home /var/lib/denkeeper --create-home denkeeper
sudo install -d -o denkeeper -g denkeeper -m 0750 /etc/denkeeper
```

The `denkeeper` user needs to read and write your media folders (the root
folders you add later) and to read the download clients' completed
folders. Give it a group shared with your download client, or run the
download client as the same user.

## 4. Configure

Copy [config.example.toml](config.example.toml) to
`/etc/denkeeper/config.toml` and set at least:

```toml
[server]
socket_path = "/run/denkeeper/denkeeper.sock"
url_base = ""            # or "/sonarr" etc. when served under a sub-path

[log]
directory = "/var/lib/denkeeper/log"
```

The file is TOML: text, network ranges included, goes in quotes, so a list
of proxies is `trusted_networks = ["10.0.3.0/24", "10.0.4.0/24"]`.

Give the log folder as an absolute path. A relative one, like the default
`log`, is inside the working folder, which is `/` for a systemd service
without `WorkingDirectory=`; Denkeeper then can't make it and logs only to
the journal (the example unit sets the working folder to
`/var/lib/denkeeper`).

Keep secrets out of the file where you can and pass them as environment
variables instead (systemd's `EnvironmentFile=` with a file only root can
read). The config file is rewritten by Settings > General (comments kept)
and keeps its permissions, so if you do put secrets in it, make it private:

```sh
sudo chown denkeeper:denkeeper /etc/denkeeper/config.toml
sudo chmod 0600 /etc/denkeeper/config.toml
```

The settings that usually go in the environment:

| Variable | What |
| --- | --- |
| `DENKEEPER_DATABASE_URL` | `postgres://denkeeper:password@127.0.0.1:5432/denkeeper` |
| `DENKEEPER_TMDB_API_KEY` | your TMDB key (v3 key or v4 read token) |
| `DENKEEPER_FANART_API_KEY` | optional, artist images |
| `DENKEEPER_ACOUSTID_API_KEY` | optional, music fingerprints |
| `DENKEEPER_INITIAL_USERNAME`, `DENKEEPER_INITIAL_PASSWORD` | the first web UI account (otherwise `denkeeper` with a generated password) |

Every key in the example file has an environment variable, named in its
comment; an empty variable counts as unset. `denkeeper --help` lists the
command-line options.

## 5. Run it with systemd

Copy [denkeeper.example.service](denkeeper.example.service) to
`/etc/systemd/system/denkeeper.service`. Add your environment file to its
`[Service]` section:

```ini
EnvironmentFile=/etc/denkeeper/env
```

with `/etc/denkeeper/env` owned by root, mode `0600`, holding the variables
above. Then:

```sh
sudo systemctl daemon-reload
sudo systemctl enable --now denkeeper
journalctl -u denkeeper -f
```

The unit puts the socket in `/run/denkeeper/` (a setgid directory owned by
the `denkeeper` group) and works in `/var/lib/denkeeper`, which systemd
makes for the `denkeeper` user. If your PostgreSQL's unit isn't called
`postgresql.service` (several versions installed, say), name yours in its
`After=` line. Denkeeper starts even before the database is up: it
waits for it, then runs the migrations.

**Without nginx**, listen on TCP instead: set `tcp_bind = "0.0.0.0:8989"`
(or `127.0.0.1:8989`) and leave `socket_path` unset. Plain HTTP on a LAN
is fine; anything reachable from outside should go through a proxy with
TLS.

## 6. nginx

[nginx.example.conf](nginx.example.conf) is a complete site: TLS, HTTP/2,
the Unix socket upstream with keep-alive, and the forwarded headers
Denkeeper needs. Let nginx reach the socket:

```sh
sudo usermod -aG denkeeper www-data    # nginx's user; "http" on Arch
sudo systemctl restart nginx
```

Denkeeper believes `X-Forwarded-*` headers only from the Unix socket, from
loopback and from networks in `trusted_networks`. A proxy on another
machine must be listed there, or Denkeeper sees every request as coming
from the proxy. For [External sign-in](usage.md#signing-in) through a
proxy reaching Denkeeper over TCP rather than the socket, also list the
name it serves Denkeeper under in `allowed_hosts`.

## 7. First start

1. Find the web UI account: if you didn't set
   `DENKEEPER_INITIAL_PASSWORD`, the generated password is in the log of
   the first start (`journalctl -u denkeeper | grep -i password`). Lost it?
   `sudo -u denkeeper denkeeper --config /etc/denkeeper/config.toml
   --reset-password` prints a new one.
2. Open the site and sign in. Change the username and password in
   Settings > General.
3. The API key for other programs is on Settings > General too, or
   `denkeeper --print-api-key`.
4. Then follow [First steps](usage.md#first-steps): root folders, quality
   profiles, indexers, download clients.

Coming from Sonarr, Radarr or Lidarr? Import their database instead of
setting everything up again: see [Importing](usage.md#importing-from-sonarr-radarr-and-lidarr).
Try it with dry run mode on first.

## Upgrading

1. Take a backup (System > Backup > Backup Now), with the database dump on
   (`[backup] database_dump = true`).
2. Build the new version and install the binary over the old one.
3. `sudo systemctl restart denkeeper`. Migrations run at start, before it
   serves.

Going back to an older binary after its migrations ran isn't supported:
restore the backup instead.

## Backups and restoring

System > Backup lists backups and takes one on demand; Settings > General
sets the folder, how often and how many are kept. A backup always holds
the config file; with `database_dump = true` it also holds a `pg_dump` of
the database (custom format).

Restoring (System > Backup > Restore, or uploading a backup) puts the
config file back at once and loads the database dump at the next start,
in one transaction: the database is emptied and filled from the dump, or
left as it was if anything fails, `pg_restore` included (System > Status
then says why). A backup whose dump `pg_restore` can't read is refused
when it is restored or uploaded, as is a backup with only a config file
when Denkeeper runs without one. If another connection holds the
database's locks, the restore gives up after 30 seconds and changes
nothing. Old backups are deleted only after a new one is written, and
while database dumps are on the newest backup holding the database is
always kept. Two restores sent at once take turns, and the later one is
applied. A restore cut short by a crash is undone or finished at the next
start. It needs
`pg_restore` and `psql` with the CVE-2025-8714 fix (PostgreSQL 13.22,
14.19, 15.14, 16.10, 17.6, 18 or later). Only restore backups you trust: a
dump's SQL runs as Denkeeper's database role. While dry run mode is on, a
staged restore waits: it's loaded at the first start after the mode is
turned off.

## Uninstalling

```sh
sudo systemctl disable --now denkeeper
sudo rm /etc/systemd/system/denkeeper.service /usr/local/bin/denkeeper
sudo -u postgres dropdb denkeeper && sudo -u postgres dropuser denkeeper
```

Your media folders are left as they are.
