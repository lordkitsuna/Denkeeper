-- Radarr's own indexer options (`ConfigService`; D134), beside the ones
-- the shows share, with Radarr's defaults.
ALTER TABLE indexer_config
    -- Days after a movie's minimum availability before it counts as available.
    ADD COLUMN availability_delay integer NOT NULL DEFAULT 0,
    ADD COLUMN prefer_indexer_flags boolean NOT NULL DEFAULT false,
    ADD COLUMN allow_hardcoded_subs boolean NOT NULL DEFAULT false,
    -- Comma-separated subtitle tags allowed anyway.
    ADD COLUMN whitelisted_hardcoded_subs text NOT NULL DEFAULT '';
