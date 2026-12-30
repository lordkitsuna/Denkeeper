-- What a music library reset (D217) and Library Import's walk leave
-- behind for later, each kept until the user, or the work it waits for,
-- takes it back.
--
-- `music_import_lists.paused_by_reset`: the reset switches off every
-- music import list with automatic add on and marks it, so a list sync
-- doesn't add the artists again and search for their albums while
-- Library Import is still listing the albums on disk. Music > Library
-- Import turns the marked lists back on with one button; nothing turns
-- them on by itself. A list turned on by hand loses the mark, so a list
-- marked is always one that is off.
ALTER TABLE music_import_lists
    ADD COLUMN paused_by_reset boolean NOT NULL DEFAULT false,
    ADD CONSTRAINT music_import_lists_paused_is_off
        CHECK (NOT (paused_by_reset AND enable_automatic_add));

-- `download_files.unlinked_by_reset`: a downloaded file whose track file
-- the reset forgot. Its link is gone (the foreign key's SET NULL), but
-- its file most likely still is in the library, so Activity > Cleanup
-- counts it as in the library rather than offer the download as removed
-- from it. Importing the download again records the file anew and
-- clears the mark.
ALTER TABLE download_files
    ADD COLUMN unlinked_by_reset boolean NOT NULL DEFAULT false;

-- `music_root_folders.unreadable_folders`: the folders under the root
-- that Library Import's last walk couldn't read whole (permissions, a
-- failing disk). The albums listed at or under them were kept as they
-- were rather than forgotten; Music > Library Import names them.
ALTER TABLE music_root_folders
    ADD COLUMN unreadable_folders text[] NOT NULL DEFAULT '{}';
