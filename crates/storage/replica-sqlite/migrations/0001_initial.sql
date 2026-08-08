CREATE TABLE replica_metadata (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    session_id BLOB NOT NULL UNIQUE
);

CREATE TABLE replica_events (
    replica_ref INTEGER NOT NULL DEFAULT 1,
    sequence INTEGER PRIMARY KEY NOT NULL,
    event_id BLOB NOT NULL UNIQUE,
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL,
    previous_hash BLOB,
    event_hash BLOB NOT NULL,
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    FOREIGN KEY (replica_ref) REFERENCES replica_metadata(singleton)
);
