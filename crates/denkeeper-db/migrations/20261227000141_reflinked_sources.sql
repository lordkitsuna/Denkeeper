-- The library files Denkeeper made by a reflink (D216), on import or by
-- ConvertHardlinksToReflinks, each with the identity of the file it was
-- cloned from: that file, the download's, keeps its device and inode.
-- A reflink shares no inode with its source, so Activity > Cleanup,
-- which keeps a download whose file is hardlinked into the library,
-- reads these rows to keep a reflinked one too. The size guards against
-- an inode number used again by another file.
--
-- `library_path` is the library file's absolute path when it was made,
-- and `library_dev`/`library_ino` the reflink's own identity, which a
-- rename or a move within its filesystem keeps: a row protects while a
-- library file has that identity (or its path can't be read). Device and
-- inode are the bits of the kernel's unsigned 64-bit numbers. A row
-- whose library file is gone protects nothing; the cleanup's removal
-- deletes it, and an import placing another file at the path replaces
-- it.

CREATE TABLE reflinked_sources (
    library_path text PRIMARY KEY,
    source_dev bigint NOT NULL,
    source_ino bigint NOT NULL,
    source_size bigint NOT NULL CHECK (source_size >= 0),
    library_dev bigint NOT NULL,
    library_ino bigint NOT NULL,
    recorded_at timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX reflinked_sources_source ON reflinked_sources (source_dev, source_ino);
