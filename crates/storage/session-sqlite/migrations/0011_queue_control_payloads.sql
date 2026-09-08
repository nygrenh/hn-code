-- Extend queue payload storage for session-control commands. The table is
-- rebuilt because SQLite cannot alter the existing kind CHECK constraint.
ALTER TABLE queue_items RENAME TO queue_items_old;

CREATE TABLE queue_items (
    item_id BLOB PRIMARY KEY NOT NULL CHECK (length(item_id) = 16),
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL UNIQUE CHECK (length(request_id) = 16),
    command_identity BLOB NOT NULL CHECK (length(command_identity) = 32),
    submitter_fingerprint TEXT CHECK (submitter_fingerprint IS NULL OR length(submitter_fingerprint) BETWEEN 1 AND 256),
    kind TEXT NOT NULL CHECK (kind IN ('message', 'execute', 'create_checkpoint', 'complete_session', 'select_model_profile')),
    message_content TEXT CHECK (message_content IS NULL OR length(message_content) BETWEEN 1 AND 262144),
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
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'unknown')),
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
        (kind = 'message' AND message_content IS NOT NULL AND checkpoint_label IS NULL AND profile_name IS NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL AND execute_program IS NULL
            AND execute_arguments IS NULL AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR (kind = 'execute' AND message_content IS NULL AND checkpoint_label IS NULL AND profile_name IS NULL
            AND execute_workspace IS NOT NULL AND execute_revision IS NOT NULL AND execute_program IS NOT NULL
            AND execute_arguments IS NOT NULL AND execute_environment IS NOT NULL AND execute_timeout_ms IS NOT NULL
            AND execute_output_limit IS NOT NULL)
        OR (kind = 'create_checkpoint' AND message_content IS NULL AND checkpoint_label IS NOT NULL AND profile_name IS NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL AND execute_program IS NULL
            AND execute_arguments IS NULL AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR (kind = 'complete_session' AND message_content IS NULL AND checkpoint_label IS NULL AND profile_name IS NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL AND execute_program IS NULL
            AND execute_arguments IS NULL AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
        OR (kind = 'select_model_profile' AND message_content IS NULL AND checkpoint_label IS NULL AND profile_name IS NOT NULL
            AND execute_workspace IS NULL AND execute_revision IS NULL AND execute_program IS NULL
            AND execute_arguments IS NULL AND execute_environment IS NULL AND execute_timeout_ms IS NULL
            AND execute_output_limit IS NULL)
    ),
    CHECK ((state = 'running' AND worker_id IS NOT NULL AND lease_fence IS NOT NULL AND lease_until_seconds IS NOT NULL AND lease_until_nanos IS NOT NULL)
        OR (state != 'running' AND worker_id IS NULL AND lease_fence IS NULL AND lease_until_seconds IS NULL AND lease_until_nanos IS NULL)),
    CHECK ((state IN ('queued', 'running') AND terminal_event_sequence IS NULL AND failure_class IS NULL)
        OR state IN ('succeeded', 'failed', 'cancelled', 'unknown')),
    CHECK (state != 'succeeded' OR terminal_event_sequence IS NOT NULL)
) STRICT;

INSERT INTO queue_items (
    item_id, session_id, request_id, command_identity, submitter_fingerprint, kind,
    message_content, execute_workspace, execute_revision, execute_program, execute_arguments,
    execute_directory, execute_environment, execute_timeout_ms, execute_output_limit,
    checkpoint_label, profile_name, position, state, item_revision,
    created_seconds, created_nanos, updated_seconds, updated_nanos,
    worker_id, lease_fence, lease_until_seconds, lease_until_nanos,
    terminal_event_sequence, failure_class
)
SELECT item_id, session_id, request_id, command_identity, submitter_fingerprint, kind,
    message_content, execute_workspace, execute_revision, execute_program, execute_arguments,
    execute_directory, execute_environment, execute_timeout_ms, execute_output_limit,
    NULL, NULL, position, state, item_revision,
    created_seconds, created_nanos, updated_seconds, updated_nanos,
    worker_id, lease_fence, lease_until_seconds, lease_until_nanos,
    terminal_event_sequence, failure_class
FROM queue_items_old;

DROP TABLE queue_items_old;
CREATE INDEX queue_items_claim_path ON queue_items (state, position, item_id);

-- Migration 0010 created the feed with the original two-kind constraint.
ALTER TABLE queue_changes RENAME TO queue_changes_old;

CREATE TABLE queue_changes (
    change_sequence INTEGER PRIMARY KEY NOT NULL CHECK (change_sequence >= 1),
    item_id BLOB NOT NULL CHECK (length(item_id) = 16),
    session_id BLOB NOT NULL CHECK (length(session_id) = 16),
    request_id BLOB NOT NULL CHECK (length(request_id) = 16),
    kind TEXT NOT NULL CHECK (kind IN ('message', 'execute', 'create_checkpoint', 'complete_session', 'select_model_profile')),
    state TEXT NOT NULL CHECK (state IN ('queued', 'running', 'succeeded', 'failed', 'cancelled', 'unknown')),
    position INTEGER NOT NULL CHECK (position >= 1),
    item_revision INTEGER NOT NULL CHECK (item_revision >= 1),
    queue_revision INTEGER NOT NULL CHECK (queue_revision >= 1),
    created_seconds INTEGER NOT NULL,
    created_nanos INTEGER NOT NULL CHECK (created_nanos BETWEEN 0 AND 999999999),
    updated_seconds INTEGER NOT NULL,
    updated_nanos INTEGER NOT NULL CHECK (updated_nanos BETWEEN 0 AND 999999999),
    terminal_event_sequence INTEGER CHECK (terminal_event_sequence IS NULL OR terminal_event_sequence >= 1)
) STRICT;

INSERT INTO queue_changes
SELECT change_sequence, item_id, session_id, request_id, kind, state, position,
       item_revision, queue_revision, created_seconds, created_nanos,
       updated_seconds, updated_nanos, terminal_event_sequence
FROM queue_changes_old;
DROP TABLE queue_changes_old;
