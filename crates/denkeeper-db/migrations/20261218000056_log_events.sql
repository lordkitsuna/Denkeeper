-- Upstream's database log (D3, D124): what System > Events and
-- `/api/v5/log` show. Info and above, kept seven days; in their own schema
-- as D3 planned, apart from the library.
CREATE SCHEMA logs;

CREATE TABLE logs.events (
    id        bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    time      timestamptz NOT NULL,
    -- Upstream's NLog level names, lower case as the API shows them.
    level     text NOT NULL CHECK (level IN ('trace', 'debug', 'info', 'warn', 'error', 'fatal')),
    logger    text NOT NULL,
    message   text NOT NULL,
    exception      text,
    exception_type text
);

-- Trimming by age.
CREATE INDEX events_time ON logs.events (time);
