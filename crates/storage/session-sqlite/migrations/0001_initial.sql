CREATE TABLE session_metadata (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    session_id BLOB NOT NULL UNIQUE,
    project_id BLOB NOT NULL,
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL,
    status TEXT NOT NULL CHECK (status IN ('active', 'completed'))
);

CREATE TABLE session_events (
    session_ref INTEGER NOT NULL DEFAULT 1,
    sequence INTEGER PRIMARY KEY NOT NULL,
    event_id BLOB NOT NULL UNIQUE,
    occurred_seconds INTEGER NOT NULL,
    occurred_nanos INTEGER NOT NULL,
    previous_hash BLOB,
    event_hash BLOB NOT NULL,
    kind TEXT NOT NULL,
    body TEXT NOT NULL,
    FOREIGN KEY (session_ref) REFERENCES session_metadata(singleton)
);
