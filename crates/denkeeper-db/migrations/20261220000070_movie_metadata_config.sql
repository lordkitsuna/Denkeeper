-- Radarr's metadata settings (D155): the country whose certification a
-- movie shows, one row (id 1), Radarr's default `us`. Radarr's
-- `TMDbCountryCode` names, lower case as its API writes them.
CREATE TABLE movie_metadata_config (
    id                    integer PRIMARY KEY CHECK (id = 1),
    certification_country text NOT NULL CHECK (certification_country IN
        ('au', 'br', 'ca', 'fr', 'de', 'gb', 'in', 'ie', 'it', 'nz', 'ro', 'es', 'us'))
);

INSERT INTO movie_metadata_config VALUES (1, 'us');
