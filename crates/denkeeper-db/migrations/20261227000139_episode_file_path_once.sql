-- An episode file in a series' folder is the main version's or one extra
-- version's, never both (D186, D192), as movies' (migration 125): a path
-- `episode_version_files` records for a series can't be recorded in
-- `episode_files` too, nor the other way round, so no import, scan or
-- manual import can make a version's file a main one (or a main file a
-- version's) while the other still holds it. Rows already doubled are
-- left as they are.
CREATE FUNCTION episode_file_path_once() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'episode_files' THEN
        IF EXISTS (
            SELECT 1 FROM episode_version_files
            WHERE series_id = NEW.series_id AND relative_path = NEW.relative_path
        ) THEN
            RAISE EXCEPTION 'series %''s file % is an extra version''s', NEW.series_id, NEW.relative_path
                USING ERRCODE = 'unique_violation', CONSTRAINT = 'episode_file_path_once';
        END IF;
    ELSIF EXISTS (
        SELECT 1 FROM episode_files
        WHERE series_id = NEW.series_id AND relative_path = NEW.relative_path
    ) THEN
        RAISE EXCEPTION 'series %''s file % is the main version''s', NEW.series_id, NEW.relative_path
            USING ERRCODE = 'unique_violation', CONSTRAINT = 'episode_file_path_once';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER episode_files_path_once
    BEFORE INSERT OR UPDATE OF series_id, relative_path ON episode_files
    FOR EACH ROW EXECUTE FUNCTION episode_file_path_once();

CREATE TRIGGER episode_version_files_path_once
    BEFORE INSERT OR UPDATE OF series_id, relative_path ON episode_version_files
    FOR EACH ROW EXECUTE FUNCTION episode_file_path_once();
