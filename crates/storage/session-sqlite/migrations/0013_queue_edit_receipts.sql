CREATE TABLE queue_edit_receipts (
    request_id BLOB PRIMARY KEY NOT NULL CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    change_sequence INTEGER NOT NULL CHECK (change_sequence >= 1),
    FOREIGN KEY (change_sequence) REFERENCES queue_changes(change_sequence)
) STRICT;
