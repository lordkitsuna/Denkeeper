-- More of TMDB's data, for metadata files that are all a player reads
-- (D73): the series' cast, season posters and episode stills and ratings.

-- Upstream's `Actor`s: [{"name", "character", "images": [MediaCover]}],
-- in TMDB's billing order.
ALTER TABLE series ADD COLUMN actors jsonb NOT NULL DEFAULT '[]'::jsonb
    CHECK (jsonb_typeof(actors) = 'array');

-- API v5 `MediaCover`s: a season's poster (TMDB's own seasons only).
ALTER TABLE ordering_seasons ADD COLUMN images jsonb NOT NULL DEFAULT '[]'::jsonb
    CHECK (jsonb_typeof(images) = 'array');

-- API v5 `Ratings`; the episode's `images` (migration 1) now get TMDB's
-- still as a `screenshot`.
ALTER TABLE episodes ADD COLUMN ratings jsonb;
