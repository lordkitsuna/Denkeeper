-- The indexer a file was grabbed from (D191), for the Indexer custom
-- format condition: a file scores as its release did, so the format
-- can't make each release from that indexer look like an upgrade.
-- NULL when unknown (disk scans, imports without a grab, older files).
ALTER TABLE episode_files ADD COLUMN indexer text;
ALTER TABLE episode_version_files ADD COLUMN indexer text;
ALTER TABLE movie_files ADD COLUMN indexer text;
ALTER TABLE movie_version_files ADD COLUMN indexer text;
