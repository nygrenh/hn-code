-- Append-only, bounded change feed. Each row is a compact snapshot of the
-- item summary as it stood immediately after the committing operation, so
-- resumable listeners can replay it without joining back to `queue_items`
-- (whose row may have moved on further by the time it is replayed).
CREATE TABLE queue_changes (
    change_sequence INTEGER PRIMARY KEY NOT NULL CHECK (change_sequence >= 1),
    item_id BLOB NOT NULL CHECK (length(item_id) = 16),
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    kind TEXT NOT NULL CHECK (kind IN ('message', 'execute', 'create_checkpoint', 'complete_session', 'select_model_profile')),
    state TEXT NOT NULL
        CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'unknown')),
    position INTEGER NOT NULL CHECK (position >= 1),
    item_revision INTEGER NOT NULL CHECK (item_revision >= 1),
    queue_revision INTEGER NOT NULL CHECK (queue_revision >= 1),
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL CHECK (created_nanos BETWEEN 0 AND 999999999),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 999999999),
    terminal_event_sequence INTEGER CHECK (terminal_event_sequence IS NULL OR terminal_event_sequence >= 1)
) STRICT;
