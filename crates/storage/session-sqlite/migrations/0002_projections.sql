-- Projections, all rebuildable from `events` by the projector in hn-code-session (S3-3 §3.2).
CREATE TABLE session_state (
  singleton            INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
  head_seq             INTEGER NOT NULL CHECK (head_seq >= 1),
  head_hash            BLOB NOT NULL CHECK (length(head_hash) = 32),
  title                TEXT NOT NULL DEFAULT '' CHECK (length(CAST(title AS BLOB)) <= 200),
  title_source         TEXT NOT NULL CHECK (title_source IN ('none','auto','user')),
  mode                 TEXT NOT NULL CHECK (mode IN ('ask','plan','agent')),
  default_profile_id   BLOB NULL CHECK (default_profile_id IS NULL OR length(default_profile_id) = 16),
  approval_timeout_ms  INTEGER NULL CHECK (approval_timeout_ms IS NULL OR approval_timeout_ms BETWEEN 30000 AND 86400000),
  active_leaf_turn_id  BLOB NULL REFERENCES turns(turn_id),
  status               TEXT NOT NULL CHECK (status IN ('idle','queued','running','awaiting_approval','error')),
  error_reason         TEXT NULL CHECK (error_reason IN ('failed','interrupted')),
  last_activity_at     INTEGER NOT NULL CHECK (last_activity_at >= 0),
  summary_version      INTEGER NOT NULL CHECK (summary_version >= 1),
  policy_revision      INTEGER NOT NULL CHECK (policy_revision >= 1),
  CHECK ((status = 'error') = (error_reason IS NOT NULL))
) STRICT;

CREATE TABLE allow_rules (
  rule_id         BLOB PRIMARY KEY NOT NULL CHECK (length(rule_id) = 16),
  tool_name       TEXT NOT NULL CHECK (length(CAST(tool_name AS BLOB)) BETWEEN 1 AND 64),
  effect          TEXT NOT NULL CHECK (effect IN ('read_workspace','write_workspace','run_process','network','external')),
  matcher         TEXT NOT NULL CHECK (matcher IN ('any','argv_prefix','path_glob')),
  pattern         TEXT NOT NULL CHECK (length(CAST(pattern AS BLOB)) <= 512),
  added_seq       INTEGER NOT NULL REFERENCES events(seq),
  removed_seq     INTEGER NULL REFERENCES events(seq),
  added_by_kind   TEXT NOT NULL CHECK (added_by_kind IN ('master','device')),
  added_by_device BLOB CHECK (added_by_device IS NULL OR length(added_by_device) = 32),
  CHECK ((matcher = 'any') = (pattern = '')),
  CHECK ((added_by_kind IS 'device') = (added_by_device IS NOT NULL))
) STRICT;
CREATE INDEX allow_rules_live ON allow_rules(tool_name) WHERE removed_seq IS NULL;

CREATE TABLE turns (
  turn_id             BLOB PRIMARY KEY NOT NULL CHECK (length(turn_id) = 16),
  item_id             BLOB NOT NULL UNIQUE REFERENCES work_items(item_id),
  parent_turn_id      BLOB NULL REFERENCES turns(turn_id),
  supersedes_turn_id  BLOB NULL REFERENCES turns(turn_id),
  origin              TEXT NOT NULL CHECK (origin IN ('new','regenerate','edit','retry')),
  depth               INTEGER NOT NULL CHECK (depth >= 0),
  state               TEXT NOT NULL CHECK (state IN ('running','completed','stopped','failed','interrupted')),
  profile_id          BLOB NULL CHECK (profile_id IS NULL OR length(profile_id) = 16),
  provider_kind       TEXT NOT NULL CHECK (length(CAST(provider_kind AS BLOB)) <= 32),
  model               TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) <= 128),
  mode                TEXT NOT NULL CHECK (mode IN ('ask','plan','agent')),
  failure_class       TEXT NULL,
  interrupted_effects TEXT NULL CHECK (interrupted_effects IN ('none','possible')),
  rounds              INTEGER NOT NULL DEFAULT 0 CHECK (rounds >= 0),
  usage_input         INTEGER NOT NULL DEFAULT 0,
  usage_output        INTEGER NOT NULL DEFAULT 0,
  usage_reasoning     INTEGER NOT NULL DEFAULT 0,
  usage_cache_read    INTEGER NOT NULL DEFAULT 0,
  usage_cache_write   INTEGER NOT NULL DEFAULT 0,
  usage_cost          INTEGER NULL CHECK (usage_cost >= 0),
  usage_upstream_cost INTEGER NULL CHECK (usage_upstream_cost >= 0),
  active_ms           INTEGER NULL CHECK (active_ms >= 0),
  started_seq         INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  finished_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  started_at          INTEGER NOT NULL CHECK (started_at >= 0),
  finished_at         INTEGER NULL CHECK (finished_at >= 0),
  CHECK ((origin = 'new') = (supersedes_turn_id IS NULL)),
  CHECK ((state = 'failed') = (failure_class IS NOT NULL)),
  CHECK ((state = 'interrupted') = (interrupted_effects IS NOT NULL)),
  CHECK ((state = 'running') = (finished_seq IS NULL))
) STRICT;
CREATE INDEX turns_by_parent ON turns(parent_turn_id, started_seq);
CREATE UNIQUE INDEX turns_one_running ON turns(state) WHERE state = 'running';

CREATE TABLE messages (
  message_id       BLOB PRIMARY KEY NOT NULL CHECK (length(message_id) = 16),
  turn_id          BLOB NOT NULL REFERENCES turns(turn_id),
  item_id          BLOB NOT NULL REFERENCES work_items(item_id),
  origin           TEXT NOT NULL CHECK (origin IN ('user','steer')),
  before_round     INTEGER NOT NULL CHECK (before_round >= 0),
  content_inline   TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob     BLOB NULL REFERENCES blobs(digest),
  content_preview  TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len      INTEGER NOT NULL CHECK (content_len >= 0),
  seq              INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  CHECK ((content_inline IS NULL) <> (content_blob IS NULL)),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL))
) STRICT;
CREATE INDEX messages_by_turn ON messages(turn_id, seq);

CREATE TABLE message_attachments (
  message_id  BLOB NOT NULL REFERENCES messages(message_id),
  ordinal     INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
  digest      BLOB NOT NULL REFERENCES blobs(digest),
  name        TEXT NOT NULL CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 255),
  PRIMARY KEY (message_id, ordinal)
) STRICT, WITHOUT ROWID;

CREATE TABLE blocks (
  block_id         BLOB PRIMARY KEY NOT NULL CHECK (length(block_id) = 16),
  turn_id          BLOB NOT NULL REFERENCES turns(turn_id),
  round            INTEGER NOT NULL CHECK (round >= 1),
  ordinal          INTEGER NOT NULL CHECK (ordinal >= 0),
  kind             TEXT NOT NULL CHECK (kind IN ('text','thinking')),
  state            TEXT NOT NULL CHECK (state IN ('open','completed','aborted')),
  partial          INTEGER NOT NULL DEFAULT 0 CHECK (partial IN (0,1)),
  content_inline   TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob     BLOB NULL REFERENCES blobs(digest),
  content_preview  TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len      INTEGER NULL CHECK (content_len >= 0),
  started_seq      INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  ended_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK (state = 'completed' OR (content_inline IS NULL AND content_blob IS NULL)),
  CHECK (state <> 'completed' OR ((content_inline IS NULL) <> (content_blob IS NULL))),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL)),
  CHECK ((state = 'open') = (ended_seq IS NULL)),
  UNIQUE (turn_id, ordinal)
) STRICT;
CREATE INDEX blocks_open ON blocks(turn_id) WHERE state = 'open';

CREATE TABLE model_calls (
  turn_id           BLOB NOT NULL REFERENCES turns(turn_id),
  round             INTEGER NOT NULL CHECK (round >= 1),
  profile_id        BLOB NOT NULL CHECK (length(profile_id) = 16),
  model             TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) <= 128),
  status            TEXT NULL CHECK (status IN ('ok','error','timed_out','cancelled','interrupted')),
  finish_reason     TEXT NULL,
  error_class       TEXT NULL,
  usage_input       INTEGER NULL,
  usage_output      INTEGER NULL,
  usage_reasoning   INTEGER NULL,
  usage_cache_read  INTEGER NULL,
  usage_cache_write INTEGER NULL,
  usage_cost        INTEGER NULL CHECK (usage_cost >= 0),
  usage_upstream_cost INTEGER NULL CHECK (usage_upstream_cost >= 0),
  latency_ms        INTEGER NULL CHECK (latency_ms >= 0),
  first_event_ms    INTEGER NULL CHECK (first_event_ms >= 0),
  served_model      TEXT NULL CHECK (length(CAST(served_model AS BLOB)) <= 128),
  served_provider   TEXT NULL CHECK (length(CAST(served_provider AS BLOB)) <= 64),
  replay_format     TEXT NULL CHECK (length(CAST(replay_format AS BLOB)) BETWEEN 1 AND 64),
  replay_inline     TEXT NULL CHECK (length(CAST(replay_inline AS BLOB)) <= 16384),
  replay_blob       BLOB NULL REFERENCES blobs(digest),
  context_bytes     INTEGER NOT NULL CHECK (context_bytes >= 0),
  started_seq       INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  completed_seq     INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((completed_seq IS NULL) = (status IS NULL)),
  CHECK (usage_input IS NOT NULL OR (usage_cost IS NULL AND usage_upstream_cost IS NULL)),
  CHECK (completed_seq IS NOT NULL OR (served_model IS NULL AND served_provider IS NULL
                                       AND replay_format IS NULL)),
  CHECK (replay_inline IS NULL OR replay_blob IS NULL),
  CHECK ((replay_format IS NULL) = (replay_inline IS NULL AND replay_blob IS NULL)),
  PRIMARY KEY (turn_id, round)
) STRICT, WITHOUT ROWID;

CREATE TABLE tool_calls (
  tool_call_id     BLOB PRIMARY KEY NOT NULL CHECK (length(tool_call_id) = 16),
  turn_id          BLOB NOT NULL REFERENCES turns(turn_id),
  round            INTEGER NOT NULL CHECK (round >= 1),
  ordinal          INTEGER NOT NULL CHECK (ordinal >= 0),
  provider_call_id TEXT NOT NULL CHECK (length(CAST(provider_call_id AS BLOB)) <= 128),
  tool_name        TEXT NOT NULL CHECK (length(CAST(tool_name AS BLOB)) BETWEEN 1 AND 64),
  effects          INTEGER NOT NULL CHECK (effects BETWEEN 0 AND 4294967295),
  args_inline      TEXT NULL CHECK (length(CAST(args_inline AS BLOB)) <= 16384),
  args_blob        BLOB NULL REFERENCES blobs(digest),
  args_preview     TEXT NULL CHECK (length(CAST(args_preview AS BLOB)) <= 2048),
  decision         TEXT NOT NULL CHECK (decision IN ('auto_allowed','rule_allowed','needs_approval','not_permitted')),
  matched_rule     BLOB NULL REFERENCES allow_rules(rule_id),
  state            TEXT NOT NULL CHECK (state IN ('requested','awaiting_approval','running','completed')),
  status           TEXT NULL CHECK (status IN ('ok','error','timed_out','cancelled','interrupted','not_permitted','denied','approval_timed_out','workspace_busy','resource_busy')),
  exit_code        INTEGER NULL,
  summary          TEXT NULL CHECK (length(CAST(summary AS BLOB)) <= 4096),
  output_blob      BLOB NULL REFERENCES blobs(digest),
  output_preview   TEXT NULL CHECK (length(CAST(output_preview AS BLOB)) <= 4096),
  output_truncated INTEGER NOT NULL DEFAULT 0 CHECK (output_truncated IN (0,1)),
  diff_blob        BLOB NULL REFERENCES blobs(digest),
  diff_files       INTEGER NULL CHECK (diff_files >= 0),
  diff_insertions  INTEGER NULL CHECK (diff_insertions >= 0),
  diff_deletions   INTEGER NULL CHECK (diff_deletions >= 0),
  duration_ms      INTEGER NULL CHECK (duration_ms >= 0),
  requested_seq    INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  started_seq      INTEGER NULL UNIQUE REFERENCES events(seq),
  completed_seq    INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((args_inline IS NULL) <> (args_blob IS NULL)),
  CHECK ((args_blob IS NULL) = (args_preview IS NULL)),
  CHECK ((decision = 'rule_allowed') = (matched_rule IS NOT NULL)),
  CHECK ((state = 'completed') = (status IS NOT NULL)),
  CHECK ((diff_blob IS NULL) = (diff_files IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_insertions IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_deletions IS NULL)),
  UNIQUE (turn_id, round, ordinal)
) STRICT;
CREATE INDEX tool_calls_by_turn ON tool_calls(turn_id, round, ordinal);

CREATE TABLE approvals (
  approval_id        BLOB PRIMARY KEY NOT NULL CHECK (length(approval_id) = 16),
  item_id            BLOB NOT NULL REFERENCES work_items(item_id),
  turn_id            BLOB NOT NULL REFERENCES turns(turn_id),
  tool_call_id       BLOB NOT NULL UNIQUE REFERENCES tool_calls(tool_call_id),
  tool_name          TEXT NOT NULL CHECK (length(CAST(tool_name AS BLOB)) BETWEEN 1 AND 64),
  effects            INTEGER NOT NULL CHECK (effects BETWEEN 0 AND 4294967295),
  args_preview       TEXT NOT NULL CHECK (length(CAST(args_preview AS BLOB)) <= 2048),
  args_blob          BLOB NULL REFERENCES blobs(digest),
  state              TEXT NOT NULL CHECK (state IN ('pending','approved','denied','timed_out','cancelled_by_stop','interrupted')),
  requested_at       INTEGER NOT NULL CHECK (requested_at >= 0),
  timeout_at         INTEGER NULL CHECK (timeout_at >= 0),
  requested_seq      INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  resolved_seq       INTEGER NULL UNIQUE REFERENCES events(seq),
  resolved_at        INTEGER NULL CHECK (resolved_at >= 0),
  resolved_by_kind   TEXT CHECK (resolved_by_kind IN ('master','device')),
  resolved_by_device BLOB CHECK (resolved_by_device IS NULL OR length(resolved_by_device) = 32),
  deny_reason        TEXT NULL CHECK (length(CAST(deny_reason AS BLOB)) <= 512),
  remember_rule_id   BLOB NULL REFERENCES allow_rules(rule_id),
  CHECK ((resolved_by_kind IS 'device') = (resolved_by_device IS NOT NULL)),
  CHECK ((state = 'pending') = (resolved_seq IS NULL)),
  CHECK ((resolved_seq IS NULL) = (resolved_by_kind IS NULL)),
  CHECK ((resolved_seq IS NULL) = (resolved_at IS NULL))
) STRICT;
CREATE UNIQUE INDEX approvals_one_pending ON approvals(item_id) WHERE state = 'pending';

CREATE TABLE workspace (
  singleton      INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
  state          TEXT NOT NULL CHECK (state IN ('absent','prepared')),
  branch         TEXT NULL CHECK (length(CAST(branch AS BLOB)) <= 255),
  base_revision  TEXT NULL CHECK (base_revision IS NULL OR (length(base_revision) IN (40,64) AND base_revision NOT GLOB '*[^0-9a-f]*')),
  head_revision  TEXT NULL CHECK (head_revision IS NULL OR (length(head_revision) IN (40,64) AND head_revision NOT GLOB '*[^0-9a-f]*')),
  prepared_seq   INTEGER NULL REFERENCES events(seq),
  CHECK ((state = 'prepared') = (branch IS NOT NULL AND base_revision IS NOT NULL AND prepared_seq IS NOT NULL))
) STRICT;

CREATE TABLE workspace_actions (
  item_id             BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id),
  action              TEXT NOT NULL CHECK (action IN ('execute','commit','apply')),
  attempt_id          BLOB NOT NULL UNIQUE REFERENCES execution_attempts(attempt_id),
  outcome             TEXT NULL CHECK (outcome IN ('succeeded','failed','stopped','interrupted')),
  failure_class       TEXT NULL,
  interrupted_effects TEXT NULL CHECK (interrupted_effects IN ('none','possible')),
  exit_code           INTEGER NULL,
  revision_before     TEXT NULL CHECK (revision_before IS NULL OR (length(revision_before) IN (40,64) AND revision_before NOT GLOB '*[^0-9a-f]*')),
  revision_after      TEXT NULL CHECK (revision_after IS NULL OR (length(revision_after) IN (40,64) AND revision_after NOT GLOB '*[^0-9a-f]*')),
  output_blob         BLOB NULL REFERENCES blobs(digest),
  output_preview      TEXT NULL CHECK (length(CAST(output_preview AS BLOB)) <= 4096),
  diff_blob           BLOB NULL REFERENCES blobs(digest),
  diff_files          INTEGER NULL CHECK (diff_files >= 0),
  diff_insertions     INTEGER NULL CHECK (diff_insertions >= 0),
  diff_deletions      INTEGER NULL CHECK (diff_deletions >= 0),
  duration_ms         INTEGER NULL CHECK (duration_ms >= 0),
  started_seq         INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  finished_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((finished_seq IS NULL) = (outcome IS NULL)),
  CHECK ((outcome IS 'failed') = (failure_class IS NOT NULL)),
  CHECK ((outcome IS 'interrupted') = (interrupted_effects IS NOT NULL)),
  CHECK ((diff_blob IS NULL) = (diff_files IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_insertions IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_deletions IS NULL))
) STRICT;
