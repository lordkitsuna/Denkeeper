-- Migration 3's UNIQUE (series_id, provider, kind, provider_ref) let a series get
-- two `official` orderings: their provider_ref is NULL, and NULLs count as
-- distinct. NULLS NOT DISTINCT (PostgreSQL 15+) treats them as equal.
ALTER TABLE orderings
    DROP CONSTRAINT orderings_series_id_provider_kind_provider_ref_key;
ALTER TABLE orderings
    ADD CONSTRAINT orderings_one_per_source
    UNIQUE NULLS NOT DISTINCT (series_id, provider, kind, provider_ref);
