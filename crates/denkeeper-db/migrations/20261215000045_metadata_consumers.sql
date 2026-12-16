-- Metadata consumers (upstream's `Metadata` providers; D70): files for
-- media servers (Kodi and Emby/Jellyfin NFOs and images) written into
-- series folders. As upstream, one definition per implementation exists
-- from the start, off; the user turns it on and picks what to write.
CREATE TABLE metadata_consumers (
    id              integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name            text NOT NULL CHECK (name <> ''),
    implementation  text NOT NULL CHECK (implementation <> ''),
    config_contract text NOT NULL,
    settings        jsonb NOT NULL DEFAULT '{}'::jsonb CHECK (jsonb_typeof(settings) = 'object'),
    enable          boolean NOT NULL DEFAULT false
);
CREATE UNIQUE INDEX metadata_consumers_name_unique ON metadata_consumers (lower(name));

CREATE TABLE metadata_consumer_tags (
    metadata_consumer_id integer NOT NULL REFERENCES metadata_consumers (id) ON DELETE CASCADE,
    tag_id               integer NOT NULL REFERENCES tags (id),
    PRIMARY KEY (metadata_consumer_id, tag_id)
);
CREATE INDEX metadata_consumer_tags_tag ON metadata_consumer_tags (tag_id);

-- Upstream's `XbmcMetadataSettings` defaults.
INSERT INTO metadata_consumers (name, implementation, config_contract, settings)
VALUES ('Kodi (XBMC) / Emby', 'XbmcMetadata', 'XbmcMetadataSettings',
        '{"seriesMetadata": true, "seriesMetadataEpisodeGuide": false,
          "seriesMetadataUrl": false, "episodeMetadata": true,
          "episodeImageThumb": false, "seriesImages": true, "seasonImages": true,
          "episodeImages": true}'::jsonb);
