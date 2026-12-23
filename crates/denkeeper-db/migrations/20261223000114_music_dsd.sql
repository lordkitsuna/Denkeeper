-- DSD (`.dsf`, `.dff`) as music quality 38, after Lidarr's own ids
-- (D191, Lidarr #4655): its definition, and a place in every quality
-- profile, not allowed, as Lidarr adds a new quality to profiles.
ALTER TABLE music_quality_definitions
    DROP CONSTRAINT music_quality_definitions_quality_check,
    ADD CONSTRAINT music_quality_definitions_quality_check CHECK (quality BETWEEN 0 AND 38);

INSERT INTO music_quality_definitions (quality, title, weight, min_size, max_size, preferred_size)
VALUES (38, 'DSD', 25, 0, NULL, 895);

UPDATE music_quality_profiles
SET items = items || '[{"id":0,"name":null,"quality":38,"items":[],"allowed":false}]'::jsonb
WHERE NOT jsonb_path_exists(items, '$.** ? (@.quality == 38)');
