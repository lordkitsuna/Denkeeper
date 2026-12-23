-- MusicBrainz's other release statuses and Unknown in every metadata
-- profile (D191, Lidarr #3731, #3741): Withdrawn (4), Expunged (5) and
-- Cancelled (6) not allowed; Unknown (7), a release with no status, as
-- the profile allows Official, which such releases counted as before.
-- Each list is rebuilt in Lidarr's order, by name descending, keeping
-- what the profile said of the statuses it had.
UPDATE music_metadata_profiles p
SET release_statuses = (
    SELECT jsonb_agg(jsonb_build_object(
               'id', s.id,
               'allowed', COALESCE(
                   (SELECT (e->>'allowed')::boolean
                    FROM jsonb_array_elements(p.release_statuses) e
                    WHERE (e->>'id')::integer = s.id
                    LIMIT 1),
                   s.id = 7 AND EXISTS (
                       SELECT 1 FROM jsonb_array_elements(p.release_statuses) e
                       WHERE (e->>'id')::integer = 0 AND (e->>'allowed')::boolean)))
           ORDER BY s.position)
    FROM (VALUES (4, 1), (7, 2), (3, 3), (1, 4), (0, 5), (5, 6), (6, 7), (2, 8))
        AS s (id, position)
);
