-- Web UI sign-in (docs/DECISIONS.md D29).

-- Upstream v5's `AuthenticationMethod` (forms, external) and
-- `AuthenticationRequired` (enabled, disabledForLocalAddresses).
ALTER TABLE host_settings
    ADD COLUMN authentication_method text NOT NULL DEFAULT 'forms'
        CHECK (authentication_method IN ('forms', 'external')),
    ADD COLUMN authentication_required text NOT NULL DEFAULT 'enabled'
        CHECK (authentication_required IN ('enabled', 'disabledForLocalAddresses'));

-- The account (upstream keeps one). `password_hash` is an argon2id PHC string.
CREATE TABLE users (
    id            integer GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    username      text NOT NULL CHECK (username <> ''),
    password_hash text NOT NULL,
    created_at    timestamptz NOT NULL DEFAULT now()
);
CREATE UNIQUE INDEX users_username ON users (lower(username));

-- Signed-in browsers. The cookie holds a random token; only its SHA-256 is
-- kept, so a database dump can't be replayed as a session.
CREATE TABLE sessions (
    token_hash bytea PRIMARY KEY CHECK (octet_length(token_hash) = 32),
    user_id    integer NOT NULL REFERENCES users (id) ON DELETE CASCADE,
    -- "Remember me": the cookie outlives the browser and slides with the row.
    persistent boolean NOT NULL,
    created_at timestamptz NOT NULL DEFAULT now(),
    expires_at timestamptz NOT NULL
);
CREATE INDEX sessions_expires_at ON sessions (expires_at);
