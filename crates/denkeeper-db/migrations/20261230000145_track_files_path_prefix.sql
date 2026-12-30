-- The audit's P4 (D236): the folder queries on track files (an artist's
-- rescan, a move, the folder albums) test a path prefix. The b-tree on
-- `path` (its UNIQUE constraint) can't serve a prefix under the
-- database's collation, so each was a scan of every track file. An
-- SP-GiST index serves `^@` (`starts_with`'s operator), whatever the
-- collation and in a generic plan.
CREATE INDEX track_files_path_prefix ON track_files USING spgist (path);
