CREATE TABLE session_creation_idempotency (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    request_id BLOB NOT NULL UNIQUE CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    session_id BLOB NOT NULL UNIQUE CHECK (length(session_id) = 16),
    FOREIGN KEY (singleton) REFERENCES session_metadata(singleton),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id)
);
