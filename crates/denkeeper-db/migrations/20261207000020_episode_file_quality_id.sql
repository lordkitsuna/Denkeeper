-- The file's quality id as a typed column (D34: values queries filter or
-- join on get their own column). Cutoff unmet joins files to the
-- below-cutoff qualities of each profile on it, and filters by it.
-- Same reading as `profile_specs::file_quality`: `quality.id`, or a bare
-- number in `quality`; anything else (no file quality we know) is NULL.
ALTER TABLE episode_files ADD COLUMN quality_id integer GENERATED ALWAYS AS (
    CASE
        WHEN quality -> 'quality' ->> 'id' ~ '^-?[0-9]{1,9}$'
            AND jsonb_typeof(quality -> 'quality' -> 'id') = 'number'
            THEN (quality -> 'quality' ->> 'id')::integer
        WHEN quality ->> 'quality' ~ '^-?[0-9]{1,9}$'
            AND jsonb_typeof(quality -> 'quality') = 'number'
            THEN (quality ->> 'quality')::integer
    END
) STORED;

-- Wanted > Cutoff Unmet walks episodes with files by air time.
CREATE INDEX episodes_with_file ON episodes (aired_at, id)
    WHERE episode_file_id IS NOT NULL AND display_season_number IS NOT NULL;
