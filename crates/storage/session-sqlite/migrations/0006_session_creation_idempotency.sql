CREATE TABLE session_creation_idempotency (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    request_id BLOB NOT NULL UNIQUE,
    command_identity BLOB NOT NULL,
    session_id BLOB NOT NULL UNIQUE,
    FOREIGN KEY (singleton) REFERENCES session_metadata(singleton),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id)
);
