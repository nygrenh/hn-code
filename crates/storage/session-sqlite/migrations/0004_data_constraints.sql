ALTER TABLE session_metadata RENAME TO session_metadata_legacy;
ALTER TABLE session_events RENAME TO session_events_legacy;
ALTER TABLE session_idempotency RENAME TO session_idempotency_legacy;

CREATE TABLE session_metadata (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    session_id BLOB NOT NULL UNIQUE CHECK (length(session_id) = 16),
    project_id BLOB NOT NULL CHECK (length(project_id) = 16),
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL CHECK (created_nanos BETWEEN 0 AND 999999999),
    status TEXT NOT NULL CHECK (status IN ('active', 'completed'))
);

CREATE TABLE session_events (
    session_ref INTEGER NOT NULL DEFAULT 1 CHECK (session_ref = 1),
    sequence INTEGER PRIMARY KEY NOT NULL CHECK (sequence >= 0),
    event_id BLOB NOT NULL UNIQUE CHECK (length(event_id) = 16),
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL CHECK (occurred_nanos BETWEEN 0 AND 999999999),
    previous_hash BLOB CHECK (previous_hash IS NULL OR length(previous_hash) = 32),
    event_hash BLOB NOT NULL CHECK (length(event_hash) = 32),
    kind TEXT NOT NULL CHECK (length(kind) BETWEEN 1 AND 64),
    body TEXT NOT NULL CHECK (length(body) <= 1048576),
    FOREIGN KEY (session_ref) REFERENCES session_metadata(singleton)
);

CREATE TABLE session_idempotency (
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    outcome TEXT NOT NULL CHECK (outcome = 'event'),
    event_sequence INTEGER NOT NULL CHECK (event_sequence >= 0),
    PRIMARY KEY (session_id, request_id),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id),
    FOREIGN KEY (event_sequence) REFERENCES session_events(sequence)
);

INSERT INTO session_metadata
    SELECT singleton, session_id, project_id, created_seconds, created_nanos, status
    FROM session_metadata_legacy;
INSERT INTO session_events
    SELECT session_ref, sequence, event_id, occurred_seconds, occurred_nanos,
           previous_hash, event_hash, kind, body
    FROM session_events_legacy;
INSERT INTO session_idempotency
    SELECT session_id, request_id, command_identity, outcome, event_sequence
    FROM session_idempotency_legacy;

DROP TABLE session_idempotency_legacy;
DROP TABLE session_events_legacy;
DROP TABLE session_metadata_legacy;

CREATE INDEX session_events_occurred_at
    ON session_events (occurred_seconds, occurred_nanos);
