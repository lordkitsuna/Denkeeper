-- Scene numbering from TheXEM (D77) is an ordering of its own (D14:
-- provider 'scene'). Each entry says where its number came from:
-- 'mapped' (XEM's), 'extrapolated' (upstream's `ExtrapolateMappings`,
-- shown as unverified) or 'fallback' (TMDB's aired number, for episodes
-- XEM doesn't map, so the ordering reads every release). NULL in every
-- other ordering.
ALTER TABLE ordering_entries ADD COLUMN scene_source text
    CHECK (scene_source IN ('mapped', 'extrapolated', 'fallback'));
