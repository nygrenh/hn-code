-- Singleton counters for the master-wide command queue. `next_change_sequence`
-- is stored as the last-assigned value (starting at 0) so the next assignment
-- is always `value + 1`, matching the domain invariant that a real
-- QueueChangeSequence is never zero (`0` means "before the first change").
-- `revision` starts at 1, matching QueueRevision::INITIAL: a freshly created,
-- still-empty queue is already at a valid, never-zero revision, and each
-- committed change bumps it from there.
CREATE TABLE queue_metadata (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    revision INTEGER NOT NULL CHECK (revision >= 1),
    next_position INTEGER NOT NULL CHECK (next_position >= 0),
    next_change_sequence INTEGER NOT NULL CHECK (next_change_sequence >= 0)
) STRICT;

INSERT INTO queue_metadata (singleton, revision, next_position, next_change_sequence)
VALUES (1, 1, 0, 0);

-- One row per queue item. Payload columns are split by kind rather than
-- stored as one opaque JSON blob, so a row can never be read back into an
-- executable request without the exact validated fields `QueueExecutePayload`
-- requires. SQLite requires every table-level CHECK to follow all column
-- definitions, so those constraints are grouped at the end.
CREATE TABLE queue_items (
    item_id BLOB PRIMARY KEY NOT NULL CHECK (length(item_id) = 16),
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL UNIQUE CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    -- Nullable: the `QueueRepository::enqueue_or_load` port carries no
    -- submitter fingerprint (no domain `PeerFingerprint` type exists yet).
    -- The column exists for a future caller that supplies one explicitly.
    submitter_fingerprint TEXT CHECK (submitter_fingerprint IS NULL OR length(submitter_fingerprint) BETWEEN 1 AND 256),

    kind TEXT NOT NULL CHECK (kind IN ('message', 'execute', 'create_checkpoint', 'complete_session', 'select_model_profile')),
    message_content TEXT
        CHECK (message_content IS NULL OR length(message_content) BETWEEN 1 AND 262144),
    execute_workspace TEXT CHECK (execute_workspace IS NULL OR length(execute_workspace) BETWEEN 1 AND 4096),
    execute_revision TEXT CHECK (execute_revision IS NULL OR length(execute_revision) BETWEEN 1 AND 4096),
    execute_program TEXT CHECK (execute_program IS NULL OR length(execute_program) BETWEEN 1 AND 4096),
    execute_arguments TEXT,
    execute_directory TEXT CHECK (execute_directory IS NULL OR length(execute_directory) BETWEEN 1 AND 4096),
    execute_environment TEXT,
    execute_timeout_ms INTEGER CHECK (execute_timeout_ms IS NULL OR execute_timeout_ms >= 1),
    execute_output_limit INTEGER CHECK (execute_output_limit IS NULL OR execute_output_limit >= 1),
    checkpoint_label TEXT CHECK (checkpoint_label IS NULL OR length(checkpoint_label) BETWEEN 1 AND 128),
    profile_name TEXT CHECK (profile_name IS NULL OR length(profile_name) BETWEEN 1 AND 128),

    position INTEGER NOT NULL CHECK (position >= 1),
    state TEXT NOT NULL
        CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'unknown')),
    item_revision INTEGER NOT NULL CHECK (item_revision >= 1),

    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL CHECK (created_nanos BETWEEN 0 AND 999999999),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 999999999),

    worker_id TEXT CHECK (worker_id IS NULL OR length(worker_id) BETWEEN 1 AND 256),
    lease_fence INTEGER CHECK (lease_fence IS NULL OR lease_fence >= 1),
    lease_until_seconds INTEGER,
    lease_until_nanos INTEGER CHECK (lease_until_nanos IS NULL OR lease_until_nanos BETWEEN 0 AND 999999999),

    terminal_event_sequence INTEGER CHECK (terminal_event_sequence IS NULL OR terminal_event_sequence >= 1),
    failure_class TEXT CHECK (failure_class IS NULL OR failure_class IN ('safe', 'uncertain')),

    CHECK (
        (kind = 'message' AND message_content IS NOT NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL
            AND execute_program IS NULL AND execute_arguments IS NULL
            AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR
        (kind = 'execute' AND message_content IS NULL
            AND execute_workspace IS NOT NULL AND execute_revision IS NOT NULL
            AND execute_program IS NOT NULL AND execute_arguments IS NOT NULL
            AND execute_environment IS NOT NULL AND execute_timeout_ms IS NOT NULL
            AND execute_output_limit IS NOT NULL)
        OR
        (kind = 'create_checkpoint' AND message_content IS NULL
            AND checkpoint_label IS NOT NULL AND profile_name IS NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL
            AND execute_program IS NULL AND execute_arguments IS NULL
            AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR
        (kind = 'complete_session' AND message_content IS NULL
            AND checkpoint_label IS NULL AND profile_name IS NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL
            AND execute_program IS NULL AND execute_arguments IS NULL
            AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR
        (kind = 'select_model_profile' AND message_content IS NULL
            AND checkpoint_label IS NULL AND profile_name IS NOT NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL
            AND execute_program IS NULL AND execute_arguments IS NULL
            AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
    ),
    CHECK (
        (state = 'running'
            AND worker_id IS NOT NULL AND lease_fence IS NOT NULL
            AND lease_until_seconds IS NOT NULL AND lease_until_nanos IS NOT NULL)
        OR
        (state != 'running' AND worker_id IS NULL AND lease_fence IS NULL
            AND lease_until_seconds IS NULL AND lease_until_nanos IS NULL)
    ),
    CHECK (
        (state IN ('queued', 'running') AND terminal_event_sequence IS NULL AND failure_class IS NULL)
        OR
        (state IN ('succeeded', 'failed', 'cancelled', 'unknown'))
    ),
    CHECK (state != 'succeeded' OR terminal_event_sequence IS NOT NULL)
) STRICT;

-- Serves the claim path: the smallest `(position, item_id)` among queued
-- items.
CREATE INDEX queue_items_claim_path ON queue_items (state, position, item_id);
