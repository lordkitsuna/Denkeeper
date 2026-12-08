-- The health issues connections were last told about (D37), so `CheckHealth`
-- can tell new and resolved issues apart: health itself is computed on
-- request and not stored (D36).
CREATE TABLE health_notified (
    source    text PRIMARY KEY,
    kind      text NOT NULL CHECK (kind IN ('warning', 'error')),
    message   text NOT NULL,
    wiki_url  text
);
