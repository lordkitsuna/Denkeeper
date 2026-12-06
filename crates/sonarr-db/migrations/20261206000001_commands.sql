-- Persistent command queue (docs/DECISIONS.md D6).
--
-- Mirrors Sonarr's CommandModel so /api/v5/command can be served from it, plus
-- the columns that make the queue survive restarts: a lease (owner and expiry)
-- for started commands and an attempt count.
-- Enum-like columns hold the API v5 strings so no translation layer can drift.

CREATE TABLE commands (
    id                      integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    name                    text        NOT NULL CHECK (name <> ''),
    -- Command-specific arguments only; the generic ones are columns below.
    body                    jsonb       NOT NULL DEFAULT '{}'::jsonb
                                        CHECK (jsonb_typeof(body) = 'object'),
    -- Sonarr's CommandPriority: low = -1, normal = 0, high = 1.
    priority                smallint    NOT NULL DEFAULT 0 CHECK (priority IN (-1, 0, 1)),
    trigger                 text        NOT NULL DEFAULT 'unspecified'
                                        CHECK (trigger IN ('unspecified', 'manual', 'scheduled')),
    status                  text        NOT NULL DEFAULT 'queued'
                                        CHECK (status IN ('queued', 'started', 'completed', 'failed',
                                                          'aborted', 'cancelled', 'orphaned')),
    result                  text        NOT NULL DEFAULT 'unknown'
                                        CHECK (result IN ('unknown', 'successful', 'unsuccessful',
                                                          'indeterminate')),
    message                 text,
    exception               text,
    requires_disk_access    boolean     NOT NULL DEFAULT false,
    is_exclusive            boolean     NOT NULL DEFAULT false,
    is_long_running         boolean     NOT NULL DEFAULT false,
    send_updates_to_client  boolean     NOT NULL DEFAULT false,
    update_scheduled_task   boolean     NOT NULL DEFAULT true,
    client_user_agent       text,
    queued_at               timestamptz NOT NULL DEFAULT now(),
    started_at              timestamptz,
    ended_at                timestamptz,
    state_changed_at        timestamptz NOT NULL DEFAULT now(),
    attempts                integer     NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    max_attempts            integer     NOT NULL DEFAULT 2 CHECK (max_attempts >= 1),
    lease_owner             uuid,
    lease_expires_at        timestamptz,

    -- A started command always has a lease; nothing else has one.
    CONSTRAINT commands_lease_iff_started CHECK (
        (status = 'started') = (lease_owner IS NOT NULL AND lease_expires_at IS NOT NULL)
        AND (lease_owner IS NULL) = (lease_expires_at IS NULL)
    ),
    -- Only queued and started commands are unfinished.
    CONSTRAINT commands_ended_iff_finished CHECK (
        (status IN ('queued', 'started')) = (ended_at IS NULL)
    ),
    -- Everything but queued and cancelled-while-queued has run.
    CONSTRAINT commands_started_at_set CHECK (
        status IN ('queued', 'cancelled') OR started_at IS NOT NULL
    ),
    CONSTRAINT commands_queued_not_started CHECK (
        status <> 'queued' OR started_at IS NULL
    )
);

-- One queued-or-running command per name and arguments: pushing a duplicate
-- returns the existing one. jsonb text is canonical for object key order;
-- callers sort lists whose order doesn't matter.
CREATE UNIQUE INDEX commands_one_active_per_body
    ON commands (name, md5(body::text))
    WHERE status IN ('queued', 'started');

-- Claim order.
CREATE INDEX commands_queued_order
    ON commands (priority DESC, queued_at, id)
    WHERE status = 'queued';

CREATE INDEX commands_started_lease
    ON commands (lease_expires_at)
    WHERE status = 'started';

CREATE INDEX commands_ended_at
    ON commands (ended_at)
    WHERE ended_at IS NOT NULL;

-- state_changed_at follows status, whoever writes it.
CREATE FUNCTION commands_touch_state() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    IF NEW.status IS DISTINCT FROM OLD.status THEN
        NEW.state_changed_at := now();
    END IF;
    RETURN NEW;
END;
$$;

CREATE TRIGGER commands_touch_state
    BEFORE UPDATE ON commands
    FOR EACH ROW EXECUTE FUNCTION commands_touch_state();

-- Wakes workers (and later the UI's live updates) on every new command and
-- every status change. Payload: {"id": <id>, "status": "<status>"}.
CREATE FUNCTION commands_notify() RETURNS trigger
LANGUAGE plpgsql AS $$
BEGIN
    PERFORM pg_notify(
        'sonarr_commands',
        json_build_object('id', NEW.id, 'status', NEW.status)::text
    );
    RETURN NULL;
END;
$$;

CREATE TRIGGER commands_notify_insert
    AFTER INSERT ON commands
    FOR EACH ROW EXECUTE FUNCTION commands_notify();

CREATE TRIGGER commands_notify_status
    AFTER UPDATE OF status ON commands
    FOR EACH ROW
    WHEN (OLD.status IS DISTINCT FROM NEW.status)
    EXECUTE FUNCTION commands_notify();
