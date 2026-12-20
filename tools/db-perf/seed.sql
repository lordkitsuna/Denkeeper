-- A synthetic library for measuring queries at scale (PLAN.md step 10, D34).
-- Not shipped and never run against a real database: it expects an empty,
-- freshly migrated one. tools/db-perf/run.sh creates that and runs this.
--
-- Sizes are past a big real library: 3,000 series, about 200,000 episodes
-- numbered by two orderings each, 150,000 files, 1,000,000 history rows,
-- 20,000 blocklist rows, 50,000 commands and 300 tracked downloads.
-- Everything is deterministic (no random()) so runs compare.

\set ON_ERROR_STOP on
SET synchronous_commit = off;

BEGIN;

INSERT INTO root_folders (path) VALUES ('/tv'), ('/anime');
INSERT INTO tags (label) SELECT 'tag' || n FROM generate_series(1, 20) n;

-- 3,000 series; every tenth is anime. Episode counts vary from 12 to 120.
INSERT INTO series (title, sort_title, clean_title, title_slug, status, overview, network,
                    year, runtime, first_aired, metadata_provider, path, series_type,
                    monitored, quality_profile_id, images, genres)
SELECT 'Series ' || n, 'series ' || lpad(n::text, 5, '0'), 'series' || n, 'series-' || n,
       (ARRAY['continuing', 'ended', 'ended', 'upcoming'])[1 + n % 4],
       repeat('An overview of a show. ', 8), 'Network ' || (n % 40),
       1990 + n % 37, 20 + (n % 5) * 10, make_date(1990 + n % 37, 1 + n % 12, 1 + n % 28),
       'tmdb', CASE WHEN n % 10 = 0 THEN '/anime/' ELSE '/tv/' END || 'Series ' || n,
       CASE WHEN n % 10 = 0 THEN 'anime' ELSE 'standard' END,
       n % 7 <> 0, 1 + n % 4,
       jsonb_build_array(jsonb_build_object('coverType', 'poster', 'remoteUrl',
                                            'https://image.example/' || n || '.jpg')),
       ARRAY['Drama', 'Comedy']
FROM generate_series(1, 3000) n;

INSERT INTO series_tags (series_id, tag_id)
SELECT s.id, 1 + (s.id + k) % 20 FROM series s, generate_series(0, 1) k WHERE s.id % 3 = 0;

INSERT INTO series_external_ids (series_id, provider, external_id)
SELECT id, p, (CASE p WHEN 'tmdb' THEN 100000 WHEN 'tvdb' THEN 200000 ELSE 300000 END + id)::text
FROM series, unnest(ARRAY['tmdb', 'tvdb', 'tvmaze']) p;

INSERT INTO alternate_titles (series_id, title, clean_title)
SELECT id, 'Alt ' || id || '-' || k, 'alt' || id || k FROM series, generate_series(1, 3) k;

-- Episodes: seasons of 6 to 24, numbered from 1. Air dates run a week
-- apart from the series' first air date, so some are in the future.
CREATE TEMP TABLE shape AS
SELECT s.id AS series_id, 12 + (s.id * 37) % 109 AS episodes, 6 + (s.id * 7) % 19 AS per_season,
       s.first_aired
FROM series s;

INSERT INTO episodes (series_id, title, overview, air_date, runtime, monitored)
SELECT sh.series_id, 'Episode ' || k, 'What happens in it.',
       sh.first_aired + (k - 1) * 7, 30, (sh.series_id + k) % 11 <> 0
FROM shape sh, generate_series(1, sh.episodes) k
ORDER BY sh.series_id, k;

CREATE TEMP TABLE numbered AS
SELECT e.id AS episode_id, e.series_id,
       row_number() OVER (PARTITION BY e.series_id ORDER BY e.id) AS k
FROM episodes e;

INSERT INTO episode_external_ids (episode_id, provider, external_id)
SELECT episode_id, 'tvdb', (5000000 + episode_id)::text FROM numbered;

-- Two orderings per series: the official display one, and DVD (or
-- absolute for anime).
INSERT INTO orderings (series_id, provider, kind, name, is_display)
SELECT id, 'tmdb', 'official', 'Aired', true FROM series;
INSERT INTO orderings (series_id, provider, kind, provider_ref, name, is_display)
SELECT id, 'tvdb', CASE WHEN series_type = 'anime' THEN 'absolute' ELSE 'dvd' END, 'second',
       'Second', false
FROM series;

INSERT INTO ordering_seasons (ordering_id, season_number)
SELECT DISTINCT o.id, 1 + (n.k - 1) / sh.per_season
FROM numbered n JOIN shape sh USING (series_id)
JOIN orderings o ON o.series_id = n.series_id;

INSERT INTO ordering_entries (ordering_id, episode_id, series_id, season_number,
                              episode_number, absolute_number)
SELECT o.id, n.episode_id, n.series_id, 1 + (n.k - 1) / sh.per_season,
       1 + (n.k - 1) % sh.per_season,
       CASE WHEN o.kind = 'absolute' THEN n.k END
FROM numbered n JOIN shape sh USING (series_id)
JOIN orderings o ON o.series_id = n.series_id;

-- Files for three episodes in four (those in the past), one per episode;
-- qualities spread over common ids.
INSERT INTO episode_files (series_id, relative_path, size, release_group, quality, date_added)
SELECT n.series_id, 'Season ' || (1 + (n.k - 1) / sh.per_season) || '/E' || n.episode_id || '.mkv',
       300000000 + (n.episode_id % 1000) * 1000000, 'GRP' || (n.episode_id % 30),
       jsonb_build_object('quality', jsonb_build_object('id', (ARRAY[1, 4, 5, 3, 6, 9])[1 + n.episode_id % 6]),
                          'revision', jsonb_build_object('version', 1, 'real', 0)),
       now() - (n.episode_id % 3000) * interval '1 hour'
FROM numbered n JOIN shape sh USING (series_id)
JOIN episodes e ON e.id = n.episode_id
WHERE n.episode_id % 4 <> 0 AND e.air_date < current_date;

INSERT INTO episode_file_coverage (episode_file_id, episode_id, series_id)
SELECT f.id, substring(f.relative_path FROM '/E([0-9]+)\.mkv$')::int, f.series_id
FROM episode_files f;

-- History: 1,000,000 events over three years, about 95 s apart.
INSERT INTO history (series_id, episode_id, source_title, quality_id, date, event_type, download_id, data)
SELECT n.series_id, n.episode_id, 'Series.' || n.series_id || '.E' || n.episode_id || '.1080p-GRP',
       3, now() - (1000000 - h) * interval '95 seconds',
       ((ARRAY['grabbed', 'downloadFolderImported', 'grabbed', 'downloadFolderImported',
              'downloadFailed', 'episodeFileDeleted', 'episodeFileRenamed'])[1 + h % 7])::history_event_type,
       'HASH' || (h / 2), '{"indexer": "Jackett"}'::jsonb
FROM generate_series(1, 1000000) h
JOIN numbered n ON n.episode_id = 1 + (h::bigint * 7919) % (SELECT max(episode_id) FROM numbered)
-- Appended in date order, as a real history is.
ORDER BY h;

INSERT INTO blocklist (series_id, episode_ids, source_title, quality, date, protocol, torrent_info_hash)
SELECT n.series_id, ARRAY[n.episode_id], 'Blocked.' || b, '{"quality": {"id": 3}}'::jsonb,
       now() - b * interval '1 hour', 'torrent', md5(b::text)
FROM generate_series(1, 20000) b
JOIN numbered n ON n.episode_id = 1 + (b::bigint * 104729) % (SELECT max(episode_id) FROM numbered);

INSERT INTO commands (name, status, result, trigger, queued_at, started_at, ended_at, state_changed_at)
SELECT (ARRAY['RssSync', 'RefreshMonitoredDownloads', 'RefreshSeries', 'Housekeeping'])[1 + c % 4],
       'completed', 'successful', 'scheduled',
       now() - c * interval '1 minute', now() - c * interval '1 minute',
       now() - c * interval '1 minute' + interval '2 seconds', now() - c * interval '1 minute'
FROM generate_series(1, 50000) c;

INSERT INTO download_clients (name, implementation, config_contract, protocol, library)
VALUES ('Transmission', 'Transmission', 'TransmissionSettings', 'torrent', 'series');

INSERT INTO tracked_downloads (download_client_id, download_id, protocol, title, output_path,
                               total_size, remaining_size, client_status, series_id, state)
SELECT 1, 'HASH' || d, 'torrent', 'Download ' || d, '/downloads/' || d, 1000, d % 2 * 500,
       CASE WHEN d % 2 = 0 THEN 'completed' ELSE 'downloading' END, 1 + d * 9 % 3000,
       CASE WHEN d % 2 = 0 THEN 'imported' ELSE 'downloading' END
FROM generate_series(1, 300) d;

INSERT INTO tracked_download_episodes (tracked_download_id, episode_id, position)
SELECT t.id, n.episode_id, 0
FROM tracked_downloads t
JOIN LATERAL (SELECT episode_id FROM numbered WHERE series_id = t.series_id LIMIT 1) n ON true;

COMMIT;

-- What ArchiveHistory does with the default `archive_after_days` (182).
SELECT history_archive_move(now() - interval '182 days') AS archived;

VACUUM ANALYZE;

SELECT (SELECT count(*) FROM series) AS series, (SELECT count(*) FROM episodes) AS episodes,
       (SELECT count(*) FROM ordering_entries) AS ordering_entries,
       (SELECT count(*) FROM episode_files) AS files, (SELECT count(*) FROM history) AS history;
