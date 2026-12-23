-- The command queue paused by the user (D191): nothing new starts while
-- it is; running commands finish. One row.
CREATE TABLE command_queue_state (
    id     smallint PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    paused boolean NOT NULL DEFAULT false
);
INSERT INTO command_queue_state (id) VALUES (1);
