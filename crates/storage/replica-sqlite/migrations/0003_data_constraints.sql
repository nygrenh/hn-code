ALTER TABLE replica_metadata RENAME TO replica_metadata_legacy;
ALTER TABLE replica_events RENAME TO replica_events_legacy;

CREATE TABLE replica_metadata (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    session_id BLOB NOT NULL UNIQUE CHECK (length(session_id) = 16)
);

CREATE TABLE replica_events (
    replica_ref INTEGER NOT NULL DEFAULT 1 CHECK (replica_ref = 1),
    sequence INTEGER PRIMARY KEY NOT NULL CHECK (sequence >= 0),
    event_id BLOB NOT NULL UNIQUE CHECK (length(event_id) = 16),
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL CHECK (occurred_nanos BETWEEN 0 AND 999999999),
    previous_hash BLOB CHECK (previous_hash IS NULL OR length(previous_hash) = 32),
    event_hash BLOB NOT NULL CHECK (length(event_hash) = 32),
    kind TEXT NOT NULL CHECK (length(kind) BETWEEN 1 AND 64),
    body TEXT NOT NULL CHECK (length(body) <= 1048576),
    FOREIGN KEY (replica_ref) REFERENCES replica_metadata(singleton)
);

INSERT INTO replica_metadata
    SELECT singleton, session_id FROM replica_metadata_legacy;
INSERT INTO replica_events
    SELECT replica_ref, sequence, event_id, occurred_seconds, occurred_nanos,
           previous_hash, event_hash, kind, body
    FROM replica_events_legacy;

DROP TABLE replica_events_legacy;
DROP TABLE replica_metadata_legacy;

CREATE INDEX replica_events_occurred_at
    ON replica_events (occurred_seconds, occurred_nanos);
