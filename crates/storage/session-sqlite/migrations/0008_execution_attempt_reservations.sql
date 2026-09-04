CREATE TABLE session_execution_attempts (
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    PRIMARY KEY (session_id, request_id),
    FOREIGN KEY (session_id) REFERENCES session_metadata(session_id) ON DELETE CASCADE
) STRICT;
