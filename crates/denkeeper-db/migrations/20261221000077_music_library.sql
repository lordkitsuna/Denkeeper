-- Music (D177): Lidarr's library is the third. Every table kept per
-- library takes 'music' beside 'series' and 'movies'.
ALTER TABLE root_folders DROP CONSTRAINT root_folders_library_check,
    ADD CONSTRAINT root_folders_library_check CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE custom_formats DROP CONSTRAINT custom_formats_library_check,
    ADD CONSTRAINT custom_formats_library_check CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE indexers DROP CONSTRAINT indexers_library_check,
    ADD CONSTRAINT indexers_library_check CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE download_clients DROP CONSTRAINT download_clients_library_check,
    ADD CONSTRAINT download_clients_library_check CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE connections DROP CONSTRAINT connections_library_check,
    ADD CONSTRAINT connections_library_check CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE metadata_consumers DROP CONSTRAINT metadata_consumers_library_check,
    ADD CONSTRAINT metadata_consumers_library_check
        CHECK (library IN ('series', 'movies', 'music'));
ALTER TABLE auto_tags DROP CONSTRAINT auto_tags_library_check,
    ADD CONSTRAINT auto_tags_library_check CHECK (library IN ('series', 'movies', 'music'));
