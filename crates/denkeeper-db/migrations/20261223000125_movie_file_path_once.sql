-- A file in a movie's folder is the main version's or one extra
-- version's, never both (D186, D192): a path `movie_version_files`
-- records for a movie can't be recorded in `movie_files` too, nor the
-- other way round, so no import, scan or manual import can make a
-- version's file the main one (or the main file a version's) while the
-- other still holds it. Rows already doubled are left as they are.
CREATE FUNCTION movie_file_path_once() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF TG_TABLE_NAME = 'movie_files' THEN
        IF EXISTS (
            SELECT 1 FROM movie_version_files
            WHERE movie_id = NEW.movie_id AND relative_path = NEW.relative_path
        ) THEN
            RAISE EXCEPTION 'movie %''s file % is an extra version''s', NEW.movie_id, NEW.relative_path
                USING ERRCODE = 'unique_violation', CONSTRAINT = 'movie_file_path_once';
        END IF;
    ELSIF EXISTS (
        SELECT 1 FROM movie_files
        WHERE movie_id = NEW.movie_id AND relative_path = NEW.relative_path
    ) THEN
        RAISE EXCEPTION 'movie %''s file % is the main version''s', NEW.movie_id, NEW.relative_path
            USING ERRCODE = 'unique_violation', CONSTRAINT = 'movie_file_path_once';
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER movie_files_path_once
    BEFORE INSERT OR UPDATE OF movie_id, relative_path ON movie_files
    FOR EACH ROW EXECUTE FUNCTION movie_file_path_once();

CREATE TRIGGER movie_version_files_path_once
    BEFORE INSERT OR UPDATE OF movie_id, relative_path ON movie_version_files
    FOR EACH ROW EXECUTE FUNCTION movie_file_path_once();
