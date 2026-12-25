-- Album-first music (D198, step 23): Library Import identifies album
-- folders as MusicBrainz releases, or adds them as local albums, then
-- moves their files into the library; copies left behind are listed on
-- Activity > Cleanup.

-- Local artists and albums: built from the files' own tags, not
-- MusicBrainz's. Their ids (and their releases' and tracks') are
-- Denkeeper's, `local-` and a UUID, so the columns stay unique and
-- non-empty; a refresh never asks MusicBrainz about them nor removes
-- them, and searches leave them out. A local album may belong to an
-- artist from MusicBrainz.
ALTER TABLE artist_metadata ADD COLUMN local boolean NOT NULL DEFAULT false;
ALTER TABLE artist_metadata ADD CONSTRAINT artist_metadata_local_id
    CHECK (local = starts_with(foreign_artist_id, 'local-'));
ALTER TABLE albums ADD COLUMN local boolean NOT NULL DEFAULT false;
ALTER TABLE albums ADD CONSTRAINT albums_local_id
    CHECK (local = starts_with(foreign_album_id, 'local-'));

-- The artist-first review (D196) gives way to an album-first one: its
-- rows named artists, which no longer apply. The artists it added stay.
DROP TABLE music_folder_matches;

-- Each group of audio files Library Import found in a music root
-- folder: an album folder's files (its disc folders' included), or one
-- of several albums in it, or one format's copy of an album the folder
-- holds twice. Kept for the user to review before anything is added,
-- so progress and choices survive a restart.
CREATE TABLE music_folder_albums (
    id             bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    root_folder_id integer     NOT NULL
                               REFERENCES music_root_folders (root_folder_id) ON DELETE CASCADE,
    -- The album folder's full path, and as shown: relative to the root.
    folder         text        NOT NULL CHECK (folder <> ''),
    name           text        NOT NULL CHECK (name <> ''),
    -- Tells the folder's groups apart (`''` for a folder of one).
    group_key      text        NOT NULL DEFAULT '',
    -- The group's audio files, full paths.
    files          text[]      NOT NULL CHECK (cardinality(files) > 0),
    -- What the files' tags (else names) say: for the review, and a local
    -- album's makings.
    tag_album      text,
    tag_artist     text,
    tag_year       integer,
    -- pending: not identified yet; proposed: one release fits closely;
    -- guessed: the best offered, to check; local: nothing fits, to be
    -- added as a local album; error: MusicBrainz failed, tried again by
    -- the next identification; confirmed and skipped: the user's;
    -- queued, adding, added, failed: the add.
    status         text        NOT NULL DEFAULT 'pending'
                               CHECK (status IN ('pending', 'proposed', 'guessed', 'local',
                                                 'error', 'confirmed', 'skipped', 'queued',
                                                 'adding', 'added', 'failed')),
    -- What the candidates were found by; NULL until identified.
    basis          text        CHECK (basis IN ('tag-id', 'tags', 'folder', 'fingerprint',
                                                'search', 'none')),
    -- The search made, or the id looked up.
    term           text,
    -- MusicBrainz's releases, closest first
    -- (`music_library_import::album_identity::AlbumCandidate`).
    candidates     jsonb       NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(candidates) = 'array'),
    -- The MusicBrainz release the group is taken for, or `local`.
    chosen         text        CHECK (chosen <> ''),
    -- Why the group needs the user, or what adding it did.
    message        text,
    album_id       integer     REFERENCES albums (id) ON DELETE SET NULL,
    updated_at     timestamptz NOT NULL DEFAULT now(),
    UNIQUE (folder, group_key),
    CHECK (status NOT IN ('proposed', 'guessed', 'local', 'confirmed', 'queued', 'adding',
                          'added', 'failed')
           OR chosen IS NOT NULL)
);

CREATE INDEX music_folder_albums_root ON music_folder_albums (root_folder_id, status);
CREATE INDEX music_folder_albums_to_add ON music_folder_albums (lower(name), id)
    WHERE status IN ('queued', 'adding');
CREATE INDEX music_folder_albums_album ON music_folder_albums (album_id);

CREATE TRIGGER music_folder_albums_ui_notify
    AFTER INSERT OR UPDATE OR DELETE ON music_folder_albums
    FOR EACH STATEMENT EXECUTE FUNCTION ui_notify('musicfolders');

-- Audio files Library Import left where they were because the library
-- already has the track in a better copy (a folder's FLAC and Opus of
-- one album): listed on Activity > Cleanup for the user to remove or
-- keep. Nothing removes them by itself; a row whose file is gone is
-- dropped when the list is read.
CREATE TABLE music_library_leftovers (
    id         bigint      GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    path       text        NOT NULL UNIQUE CHECK (path <> ''),
    -- Bytes, when listed.
    size       bigint      NOT NULL CHECK (size >= 0),
    -- The album that has the better copy.
    album_id   integer     REFERENCES albums (id) ON DELETE SET NULL,
    reason     text        NOT NULL CHECK (reason <> ''),
    added      timestamptz NOT NULL DEFAULT now()
);

-- A metadata profile that keeps every album type and release status,
-- for the artists Library Import adds: their soundtracks, compilations,
-- EPs and singles show.
INSERT INTO music_metadata_profiles (name, primary_album_types, secondary_album_types, release_statuses) VALUES
    ('Everything',
     '[{"id":2,"allowed":true},{"id":4,"allowed":true},{"id":1,"allowed":true},{"id":3,"allowed":true},{"id":0,"allowed":true}]',
     '[{"id":0,"allowed":true},{"id":3,"allowed":true},{"id":2,"allowed":true},{"id":7,"allowed":true},{"id":9,"allowed":true},{"id":6,"allowed":true},{"id":4,"allowed":true},{"id":8,"allowed":true},{"id":10,"allowed":true},{"id":1,"allowed":true},{"id":11,"allowed":true}]',
     '[{"id":4,"allowed":true},{"id":7,"allowed":true},{"id":3,"allowed":true},{"id":1,"allowed":true},{"id":0,"allowed":true},{"id":5,"allowed":true},{"id":6,"allowed":true},{"id":2,"allowed":true}]')
-- A profile of that name the user made is theirs, and is used as it is.
ON CONFLICT (name) DO NOTHING;
