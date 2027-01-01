-- D257: a season moved onto its season pack. The row is written before
-- the pack is grabbed, with the single downloads the season's files came
-- from, so a restart knows what the pack's import replaces and which
-- downloads go once they have seeded.
CREATE TABLE season_replacements (
    id integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    series_id integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    -- Displayed numbering.
    season_number integer NOT NULL CHECK (season_number >= 0),
    -- grabbing: written, the grab not yet answered; grabbed: the pack is
    -- in its client (download_id); imported: the pack replaced the
    -- season's files; failed: the grab or the import didn't happen.
    state text NOT NULL DEFAULT 'grabbing'
        CHECK (state IN ('grabbing', 'grabbed', 'imported', 'failed')),
    -- automatic (the season pack option) or manual (the season's menu).
    started_by text NOT NULL CHECK (started_by IN ('automatic', 'manual')),
    release_title text NOT NULL CHECK (release_title <> ''),
    download_id text CHECK (download_id <> ''),
    message text,
    created_at timestamp with time zone NOT NULL DEFAULT now(),
    updated_at timestamp with time zone NOT NULL DEFAULT now(),
    CHECK ((state IN ('grabbed', 'imported')) <= (download_id IS NOT NULL))
);

-- One replacement under way per season.
CREATE UNIQUE INDEX season_replacements_one_active
    ON season_replacements (series_id, season_number)
    WHERE state IN ('grabbing', 'grabbed');

CREATE INDEX season_replacements_download
    ON season_replacements (download_id)
    WHERE state = 'grabbed';

-- The single downloads a replacement removes once each has seeded.
CREATE TABLE season_replacement_downloads (
    replacement_id integer NOT NULL REFERENCES season_replacements (id) ON DELETE CASCADE,
    tracked_download_id integer NOT NULL REFERENCES tracked_downloads (id) ON DELETE CASCADE,
    -- Removed from its client, or found gone.
    removed_at timestamp with time zone,
    PRIMARY KEY (replacement_id, tracked_download_id)
);

CREATE INDEX season_replacement_downloads_tracked
    ON season_replacement_downloads (tracked_download_id);

-- When a season missing episodes was last searched for its season pack,
-- found or not: the automatic fill searches a season at most once a day,
-- as trackers limit how often they may be asked.
CREATE TABLE season_pack_searches (
    series_id integer NOT NULL REFERENCES series (id) ON DELETE CASCADE,
    season_number integer NOT NULL,
    searched_at timestamp with time zone NOT NULL DEFAULT now(),
    PRIMARY KEY (series_id, season_number)
);
