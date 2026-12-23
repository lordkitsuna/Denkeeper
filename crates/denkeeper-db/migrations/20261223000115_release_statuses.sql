-- MusicBrainz's other release statuses and Unknown in every metadata
-- profile (D191, Lidarr #3731, #3741): Withdrawn (4), Expunged (5) and
-- Cancelled (6) not allowed; Unknown (7), a release with no status, as
-- the profile allows Official, which such releases counted as before.
UPDATE music_metadata_profiles p
SET release_statuses = p.release_statuses || COALESCE((
    SELECT jsonb_agg(jsonb_build_object(
               'id', s.id,
               'allowed', s.id = 7 AND EXISTS (
                   SELECT 1 FROM jsonb_array_elements(p.release_statuses) e
                   WHERE (e->>'id')::integer = 0 AND (e->>'allowed')::boolean))
               ORDER BY s.id DESC)
    FROM (VALUES (4), (5), (6), (7)) AS s (id)
    WHERE NOT EXISTS (
        SELECT 1 FROM jsonb_array_elements(p.release_statuses) e
        WHERE (e->>'id')::integer = s.id)
), '[]'::jsonb);
