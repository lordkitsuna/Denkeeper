-- The notification outbox (D37): an event is written in the same
-- transaction as what caused it, with one delivery per connection that
-- wants it, so a restart or an unreachable service never loses one.
CREATE TABLE notification_events (
    id          bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- `Grab`, `Download`, ... (the connection event names, D37).
    event       text NOT NULL,
    -- What the message says, captured when it happened (sonarr-notifications'
    -- `Notice`).
    notice      jsonb NOT NULL CHECK (jsonb_typeof(notice) = 'object'),
    created_at  timestamptz NOT NULL DEFAULT now()
);
CREATE INDEX notification_events_created ON notification_events (created_at);

CREATE TABLE notification_deliveries (
    event_id         bigint NOT NULL REFERENCES notification_events (id) ON DELETE CASCADE,
    connection_id    integer NOT NULL REFERENCES connections (id) ON DELETE CASCADE,
    attempts         integer NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    -- When to try next; NULL once sent or given up.
    next_attempt_at  timestamptz DEFAULT now(),
    sent_at          timestamptz,
    last_error       text,
    PRIMARY KEY (event_id, connection_id),
    CHECK (sent_at IS NULL OR next_attempt_at IS NULL)
);
CREATE INDEX notification_deliveries_due ON notification_deliveries (next_attempt_at)
    WHERE next_attempt_at IS NOT NULL;
CREATE INDEX notification_deliveries_connection ON notification_deliveries (connection_id);
