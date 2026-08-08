CREATE TABLE session_idempotency (
    session_id BLOB NOT NULL,
    request_id BLOB NOT NULL,
    command_identity BLOB NOT NULL,
    outcome TEXT NOT NULL CHECK (outcome = 'event'),
    event_sequence INTEGER NOT NULL,
    PRIMARY KEY (session_id, request_id),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id),
    FOREIGN KEY (event_sequence) REFERENCES session_events(sequence)
);
