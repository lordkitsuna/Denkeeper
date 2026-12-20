-- Download clients per library (D130), as the indexers (D129): each
-- library has its own copy, so `/api/v5/downloadclient` and Radarr's
-- `/api/v3/downloadclient` each list exactly upstream's record. Copies of
-- one client share a link id; the shared fields are kept in step by the
-- code that saves them.
CREATE SEQUENCE download_client_links AS integer;

ALTER TABLE download_clients
    ADD COLUMN library text NOT NULL DEFAULT 'series' CHECK (library IN ('series', 'movies')),
    ADD COLUMN link_id integer NOT NULL DEFAULT nextval('download_client_links');
ALTER SEQUENCE download_client_links OWNED BY download_clients.link_id;
-- Every insert names its library.
ALTER TABLE download_clients ALTER COLUMN library DROP DEFAULT;

-- Names are unique within a library, ignoring case.
DROP INDEX download_clients_name_unique;
CREATE UNIQUE INDEX download_clients_name_unique ON download_clients (library, lower(name));
-- One copy per library in a link.
ALTER TABLE download_clients
    ADD CONSTRAINT download_clients_link_library_key UNIQUE (link_id, library);

-- An indexer's client is one of its own library's. The movies' indexers
-- (D129) could only name the shows' clients so far: such a choice moves
-- to the movies' copy of that client, or to any client without one.
ALTER TABLE download_clients ADD CONSTRAINT download_clients_id_library_key UNIQUE (id, library);
UPDATE indexers i
SET download_client_id = (
    SELECT m.id
    FROM download_clients s
    JOIN download_clients m ON m.link_id = s.link_id AND m.library = 'movies'
    WHERE s.id = i.download_client_id)
WHERE i.library = 'movies' AND i.download_client_id IS NOT NULL;
ALTER TABLE indexers DROP CONSTRAINT indexers_download_client_id_fkey;
ALTER TABLE indexers
    ADD CONSTRAINT indexers_download_client_fkey
    FOREIGN KEY (download_client_id, library) REFERENCES download_clients (id, library)
    ON DELETE SET NULL (download_client_id);
