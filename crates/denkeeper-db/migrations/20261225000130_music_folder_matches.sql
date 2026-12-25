-- Music > Library Import (D196, step 22h): a music root folder's folders
-- that no artist has, each with the artists MusicBrainz offers for it,
-- kept for the user to review before anything is added.
--
-- `IdentifyMusicFolders` lists a root folder's unmapped folders here as
-- pending, then reads a few files' tags in each and asks MusicBrainz,
-- writing each folder's candidates as it goes; a restart goes on from
-- those still pending. The user confirms, corrects or leaves out each;
-- `AddMusicFolders` adds the queued ones one after another, with the
-- root folder's defaults and the folder as the artist's path. Nothing
-- is added that the user didn't confirm.

CREATE TABLE music_folder_matches (
    id             bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    root_folder_id integer     NOT NULL
                               REFERENCES music_root_folders (root_folder_id) ON DELETE CASCADE,
    -- The folder's name under the root folder, and its full path.
    name           text        NOT NULL CHECK (name <> ''),
    path           text        NOT NULL UNIQUE CHECK (path <> ''),
    -- pending: not identified yet; proposed: one artist fits; guessed:
    -- the best offered, to check; unmatched: none chosen (various artists,
    -- nothing found); error: MusicBrainz failed, tried again by the next
    -- identification; confirmed and skipped: the user's; queued, adding,
    -- added, failed: the add.
    status         text        NOT NULL DEFAULT 'pending'
                               CHECK (status IN ('pending', 'proposed', 'guessed', 'unmatched',
                                                 'error', 'confirmed', 'skipped', 'queued',
                                                 'adding', 'added', 'failed')),
    -- What the candidates were found by; NULL until identified.
    basis          text        CHECK (basis IN ('tag-id', 'tags', 'folder', 'search')),
    -- The name searched for, or the id looked up.
    term           text,
    -- MusicBrainz's artists, best first (`music_library_import::folder_identity::FolderCandidate`).
    candidates     jsonb       NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(candidates) = 'array'),
    -- The MusicBrainz id of the artist the folder is taken for.
    chosen         text        CHECK (chosen <> ''),
    -- Why the folder needs the user, or what adding it did.
    message        text,
    artist_id      integer     REFERENCES artists (id) ON DELETE SET NULL,
    updated_at     timestamptz NOT NULL DEFAULT now(),
    CHECK (status NOT IN ('proposed', 'guessed', 'confirmed', 'queued', 'adding', 'added', 'failed')
           OR chosen IS NOT NULL)
);

CREATE INDEX music_folder_matches_root ON music_folder_matches (root_folder_id, status);
CREATE INDEX music_folder_matches_to_add ON music_folder_matches (lower(name), id)
    WHERE status IN ('queued', 'adding');
CREATE INDEX music_folder_matches_artist ON music_folder_matches (artist_id);

CREATE TRIGGER music_folder_matches_ui_notify
    AFTER INSERT OR UPDATE OR DELETE ON music_folder_matches
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('musicfolders');
