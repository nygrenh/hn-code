ALTER TABLE session_metadata RENAME TO session_metadata_legacy;
ALTER TABLE session_events RENAME TO session_events_legacy;
ALTER TABLE session_idempotency RENAME TO session_idempotency_legacy;
ALTER TABLE session_creation_idempotency RENAME TO session_creation_idempotency_legacy;

CREATE TABLE session_metadata (
    session_id BLOB PRIMARY KEY NOT NULL CHECK (length(session_id) = 16),
    project_id BLOB NOT NULL CHECK (length(project_id) = 16),
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL CHECK (created_nanos BETWEEN 0 AND 999999999),
    status TEXT NOT NULL CHECK (status IN ('active', 'completed'))
);

CREATE INDEX session_metadata_created_at
    ON session_metadata (created_seconds, created_nanos, session_id);

-- sequence is only unique per session now; the primary key is the
-- (session_ref, sequence) pair.
CREATE TABLE session_events (
    session_ref BLOB NOT NULL CHECK (length(session_ref) = 16),
    sequence INTEGER NOT NULL CHECK (sequence >= 1),
    event_id BLOB NOT NULL UNIQUE CHECK (length(event_id) = 16),
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL CHECK (occurred_nanos BETWEEN 0 AND 999999999),
    previous_hash BLOB CHECK (previous_hash IS NULL OR length(previous_hash) = 32),
    event_hash BLOB NOT NULL CHECK (length(event_hash) = 32),
    kind TEXT NOT NULL CHECK (length(kind) BETWEEN 1 AND 64),
    body TEXT NOT NULL CHECK (length(body) <= 1048576),
    PRIMARY KEY (session_ref, sequence),
    FOREIGN KEY (session_ref) REFERENCES session_metadata(session_id)
);

-- event_sequence's foreign key must reference a composite key now that
-- sequence alone is no longer unique across sessions.
CREATE TABLE session_idempotency (
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    outcome TEXT NOT NULL CHECK (outcome = 'event'),
    event_sequence INTEGER NOT NULL CHECK (event_sequence >= 1),
    PRIMARY KEY (session_id, request_id),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id),
    FOREIGN KEY (session_id, event_sequence) REFERENCES session_events(session_ref, sequence)
);

-- Keyed by request_id alone: a client may now issue CreateSession with
-- different request ids to create multiple distinct sessions, each
-- independently idempotent.
CREATE TABLE session_creation_idempotency (
    request_id BLOB PRIMARY KEY NOT NULL CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    session_id BLOB NOT NULL UNIQUE CHECK (length(session_id) = 16),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id)
);

INSERT INTO session_metadata
    SELECT session_id, project_id, created_seconds, created_nanos, status
    FROM session_metadata_legacy;

INSERT INTO session_events
    SELECT session_metadata_legacy.session_id AS session_ref, sequence, event_id,
           occurred_seconds, occurred_nanos, previous_hash, event_hash, kind, body
    FROM session_events_legacy
    JOIN session_metadata_legacy
        ON session_events_legacy.session_ref = session_metadata_legacy.singleton;

INSERT INTO session_idempotency
    SELECT session_id, request_id, command_identity, outcome, event_sequence
    FROM session_idempotency_legacy;

INSERT INTO session_creation_idempotency
    SELECT request_id, command_identity, session_id
    FROM session_creation_idempotency_legacy;

DROP TABLE session_creation_idempotency_legacy;
DROP TABLE session_idempotency_legacy;
DROP TABLE session_events_legacy;
DROP TABLE session_metadata_legacy;

CREATE INDEX session_events_occurred_at
    ON session_events (occurred_seconds, occurred_nanos);
