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
  status               TEXT NOT NULL CHECK (status IN ('idle','queued','running','awaiting_approval','awaiting_choice','error')),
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
  environment     BLOB NULL CHECK (environment IS NULL OR length(environment) = 32),
  added_seq       INTEGER NOT NULL REFERENCES events(seq),
  removed_seq     INTEGER NULL REFERENCES events(seq),
  added_by_kind   TEXT NOT NULL CHECK (added_by_kind IN ('master','device')),
  added_by_device BLOB CHECK (added_by_device IS NULL OR length(added_by_device) = 32),
  CHECK ((matcher = 'any') = (pattern = '')),
  CHECK (environment IS NULL OR effect = 'run_process'),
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
  state               TEXT NOT NULL CHECK (state IN ('running','completed','stopped','failed','interrupted','cut_off')),
  profile_id          BLOB NULL CHECK (profile_id IS NULL OR length(profile_id) = 16),
  provider_kind       TEXT NOT NULL CHECK (length(CAST(provider_kind AS BLOB)) <= 32),
  model               TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) <= 128),
  mode                TEXT NOT NULL CHECK (mode IN ('ask','plan','agent')),
  -- What the first request started from, and what a follow-up starts from.
  entry_root_id       BLOB NULL REFERENCES context_roots(root_id),
  entry_hold          INTEGER NOT NULL DEFAULT 0 CHECK (entry_hold IN (0,1)),
  exit_root_id        BLOB NULL REFERENCES context_roots(root_id),
  exit_hold           INTEGER NOT NULL DEFAULT 0 CHECK (exit_hold IN (0,1)),
  plan_id             BLOB NULL REFERENCES plans(plan_id),
  failure_class       TEXT NULL,
  ending_effects TEXT NULL CHECK (ending_effects IN ('none','possible')),
  rounds              INTEGER NOT NULL DEFAULT 0 CHECK (rounds >= 0),
  usage_input         INTEGER NOT NULL DEFAULT 0,
  usage_output        INTEGER NOT NULL DEFAULT 0,
  usage_reasoning     INTEGER NOT NULL DEFAULT 0,
  usage_cache_read    INTEGER NOT NULL DEFAULT 0,
  usage_cache_write   INTEGER NOT NULL DEFAULT 0,
  usage_cost          INTEGER NULL CHECK (usage_cost >= 0),
  usage_upstream_cost INTEGER NULL CHECK (usage_upstream_cost >= 0),
  store_manifest      BLOB NULL REFERENCES blobs(digest),
  manifest_media_type TEXT NULL CHECK (length(manifest_media_type) BETWEEN 3 AND 127),
  -- What the branch saw of the project's files; `lost` when a script was cut off since.
  seen_files          BLOB NULL REFERENCES blobs(digest),
  seen_media_type     TEXT NULL CHECK (length(seen_media_type) BETWEEN 3 AND 127),
  seen_lost           INTEGER NOT NULL DEFAULT 0 CHECK (seen_lost IN (0,1)),
  active_ms           INTEGER NULL CHECK (active_ms >= 0),
  started_seq         INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  finished_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  started_at          INTEGER NOT NULL CHECK (started_at >= 0),
  finished_at         INTEGER NULL CHECK (finished_at >= 0),
  CHECK ((store_manifest IS NULL) = (manifest_media_type IS NULL)),
  CHECK ((seen_files IS NULL) = (seen_media_type IS NULL)),
  CHECK ((origin = 'new') = (supersedes_turn_id IS NULL)),
  CHECK ((state = 'failed') = (failure_class IS NOT NULL)),
  CHECK ((state IN ('failed','stopped','interrupted')) = (ending_effects IS NOT NULL)),
  CHECK ((state = 'running') = (finished_seq IS NULL))
) STRICT;
CREATE INDEX turns_by_parent ON turns(parent_turn_id, started_seq);
CREATE UNIQUE INDEX turns_one_running ON turns(state) WHERE state = 'running';

CREATE TABLE running_tool_progress (
  turn_id BLOB PRIMARY KEY NOT NULL REFERENCES turns(turn_id),
  next_model_ordinal INTEGER NOT NULL CHECK (next_model_ordinal BETWEEN 0 AND 4294967295),
  world_changing_started INTEGER NOT NULL CHECK (world_changing_started IN (0,1)),
  permission_cutoff INTEGER NOT NULL CHECK (permission_cutoff IN (0,1)),
  parent_id BLOB NULL REFERENCES tool_calls(tool_call_id),
  digest BLOB NULL CHECK (length(digest) <= 1024),
  open_children INTEGER NULL CHECK (open_children >= 0),
  aborted INTEGER NULL CHECK (aborted IN (0,1)),
  CHECK ((parent_id IS NULL) = (digest IS NULL)),
  CHECK ((parent_id IS NULL) = (open_children IS NULL)),
  CHECK ((parent_id IS NULL) = (aborted IS NULL))
) STRICT;

CREATE TABLE messages (
  message_id       BLOB PRIMARY KEY NOT NULL CHECK (length(message_id) = 16),
  turn_id          BLOB NOT NULL REFERENCES turns(turn_id),
  item_id          BLOB NOT NULL REFERENCES work_items(item_id),
  origin           TEXT NOT NULL CHECK (origin IN ('user','steer')),
  before_round     INTEGER NOT NULL CHECK (before_round >= 0),
  content_inline   TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob     BLOB NULL REFERENCES blobs(digest),
  content_media_type TEXT NULL CHECK (length(content_media_type) BETWEEN 3 AND 127),
  content_preview  TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len      INTEGER NOT NULL CHECK (content_len >= 0),
  seq              INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  CHECK ((content_inline IS NULL) <> (content_blob IS NULL)),
  CHECK ((content_blob IS NULL) = (content_media_type IS NULL)),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL))
) STRICT;
CREATE INDEX messages_by_turn ON messages(turn_id, seq);

CREATE TABLE message_attachments (
  message_id  BLOB NOT NULL REFERENCES messages(message_id),
  ordinal     INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
  digest      BLOB NOT NULL REFERENCES blobs(digest),
  media_type  TEXT NOT NULL CHECK (length(media_type) BETWEEN 3 AND 127),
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
  content_media_type TEXT NULL CHECK (length(content_media_type) BETWEEN 3 AND 127),
  content_preview  TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len      INTEGER NULL CHECK (content_len >= 0),
  started_seq      INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  ended_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK (state = 'completed' OR (content_inline IS NULL AND content_blob IS NULL)),
  CHECK (state <> 'completed' OR ((content_inline IS NULL) <> (content_blob IS NULL))),
  CHECK ((content_blob IS NULL) = (content_media_type IS NULL)),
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
  context_root_id   BLOB NULL REFERENCES context_roots(root_id),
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
  replay_media_type TEXT NULL CHECK (length(replay_media_type) BETWEEN 3 AND 127),
  context_bytes     INTEGER NOT NULL CHECK (context_bytes >= 0),
  started_seq       INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  completed_seq     INTEGER NULL UNIQUE REFERENCES events(seq),
  intent_count      INTEGER NULL CHECK (intent_count BETWEEN 0 AND 4294967295),
  admitted          INTEGER NULL CHECK (admitted BETWEEN 0 AND 4294967295),
  cutoff            TEXT NULL CHECK (cutoff IN ('stop','steer','permission_denied','failure','interrupted','budget')),
  admission_seq     INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((completed_seq IS NULL) = (intent_count IS NULL)),
  CHECK (intent_count IS NULL OR ((COALESCE(finish_reason,'') = 'tool_use') = (intent_count > 0))),
  CHECK (finish_reason <> 'tool_use' OR status = 'ok'),
  CHECK ((admission_seq IS NULL) = (admitted IS NULL)),
  CHECK (admitted IS NULL OR (finish_reason = 'tool_use' AND admitted <= intent_count)),
  CHECK (cutoff IS NULL OR admitted IS NOT NULL),
  CHECK (admitted IS NULL OR ((cutoff IS NOT NULL) = (admitted < intent_count))),
  CHECK ((completed_seq IS NULL) = (status IS NULL)),
  CHECK (usage_input IS NOT NULL OR (usage_cost IS NULL AND usage_upstream_cost IS NULL)),
  CHECK (completed_seq IS NOT NULL OR (served_model IS NULL AND served_provider IS NULL
                                       AND replay_format IS NULL)),
  CHECK ((replay_blob IS NULL) = (replay_media_type IS NULL)),
  CHECK (replay_inline IS NULL OR replay_blob IS NULL),
  CHECK ((replay_format IS NULL) = (replay_inline IS NULL AND replay_blob IS NULL)),
  PRIMARY KEY (turn_id, round)
) STRICT, WITHOUT ROWID;

CREATE TABLE tool_calls (
  tool_call_id     BLOB PRIMARY KEY NOT NULL CHECK (length(tool_call_id) = 16),
  turn_id          BLOB NOT NULL REFERENCES turns(turn_id),
  round            INTEGER NOT NULL CHECK (round >= 1),
  origin           TEXT NOT NULL CHECK (origin IN ('model','script')),
  ordinal          INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 4294967295),
  provider_call_id TEXT NULL CHECK (provider_call_id IS NULL OR length(CAST(provider_call_id AS BLOB)) <= 128),
  parent_tool_call_id BLOB NULL REFERENCES tool_calls(tool_call_id),
  line_hint        INTEGER NULL CHECK (line_hint IS NULL OR line_hint BETWEEN 0 AND 4294967295),
  tool_name        TEXT NOT NULL CHECK (length(CAST(tool_name AS BLOB)) <= 64),
  effects          INTEGER NOT NULL CHECK (effects BETWEEN 0 AND 4294967295),
  subject          BLOB NOT NULL CHECK (length(subject) <= 8192),
  args_digest      BLOB NOT NULL CHECK (length(args_digest) = 32),
  args_size        INTEGER NOT NULL CHECK (args_size >= 0),
  environment      BLOB NULL CHECK (environment IS NULL OR length(environment) = 32),
  deadline_class   BLOB NULL CHECK (length(deadline_class) <= 64),
  deadline_ms      INTEGER NULL CHECK (deadline_ms >= 0),
  capture          BLOB NULL CHECK (length(capture) <= 32768),
  result           BLOB NULL CHECK (length(result) BETWEEN 1 AND 4352),
  result_blob      BLOB NULL REFERENCES blobs(digest),
  args_inline      TEXT NULL CHECK (length(CAST(args_inline AS BLOB)) <= 16384),
  args_blob        BLOB NULL REFERENCES blobs(digest),
  args_media_type TEXT NULL CHECK (length(args_media_type) BETWEEN 3 AND 127),
  args_preview     TEXT NULL CHECK (length(CAST(args_preview AS BLOB)) <= 2048),
  decision         TEXT NOT NULL CHECK (decision IN ('auto_allowed','rule_allowed','needs_approval','not_permitted','delegated')),
  matched_rule     BLOB NULL REFERENCES allow_rules(rule_id),
  state            TEXT NOT NULL CHECK (state IN ('requested','awaiting_approval','running','completed')),
  status           TEXT NULL CHECK (status IN ('ok','error','timed_out','cancelled','interrupted','not_permitted','denied','approval_timed_out','workspace_busy','resource_busy','environment_changed')),
  exit_code        INTEGER NULL,
  summary          TEXT NULL CHECK (length(CAST(summary AS BLOB)) <= 4096),
  output_blob      BLOB NULL REFERENCES blobs(digest),
  output_media_type TEXT NULL CHECK (length(output_media_type) BETWEEN 3 AND 127),
  output_preview   TEXT NULL CHECK (length(CAST(output_preview AS BLOB)) <= 4096),
  output_truncated INTEGER NOT NULL DEFAULT 0 CHECK (output_truncated IN (0,1)),
  diff_blob        BLOB NULL REFERENCES blobs(digest),
  diff_media_type TEXT NULL CHECK (length(diff_media_type) BETWEEN 3 AND 127),
  diff_files       INTEGER NULL CHECK (diff_files >= 0),
  diff_insertions  INTEGER NULL CHECK (diff_insertions >= 0),
  diff_deletions   INTEGER NULL CHECK (diff_deletions >= 0),
  duration_ms      INTEGER NULL CHECK (duration_ms >= 0),
  partial_effects  TEXT NOT NULL DEFAULT 'none' CHECK (partial_effects IN ('none','possible')),
  child_digest     BLOB NULL CHECK (child_digest IS NULL OR length(CAST(child_digest AS BLOB)) <= 1536),
  store_manifest   BLOB NULL REFERENCES blobs(digest),
  manifest_media_type TEXT NULL CHECK (length(manifest_media_type) BETWEEN 3 AND 127),
  requested_seq    INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  started_seq      INTEGER NULL UNIQUE REFERENCES events(seq),
  completed_seq    INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((args_inline IS NULL) <> (args_blob IS NULL)),
  CHECK (args_inline IS NULL OR length(CAST(args_inline AS BLOB)) = args_size),
  CHECK (args_blob IS NULL OR args_blob = args_digest),
  CHECK (length(tool_name) > 0 OR decision = 'not_permitted'),
  CHECK (decision <> 'delegated' OR (origin = 'model' AND tool_name = 'run_script' AND effects = 32)),
  CHECK ((effects & 32) = 0 OR decision = 'delegated'),
  CHECK (environment IS NULL OR (effects & 4) <> 0),
  FOREIGN KEY (args_blob, args_size) REFERENCES blobs(digest, size),
  CHECK ((args_blob IS NULL) = (args_preview IS NULL)),
  CHECK ((args_blob IS NULL) = (args_media_type IS NULL)),
  CHECK ((output_blob IS NULL) = (output_media_type IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_media_type IS NULL)),
  CHECK ((store_manifest IS NULL) = (manifest_media_type IS NULL)),
  CHECK ((deadline_class IS NULL) = (deadline_ms IS NULL)),
  CHECK ((started_seq IS NULL) = (deadline_ms IS NULL)),
  CHECK (store_manifest IS NULL OR (decision = 'delegated' AND status = 'ok')),
  CHECK (child_digest IS NULL OR decision = 'delegated'),
  CHECK ((state = 'completed' AND decision = 'delegated') = (child_digest IS NOT NULL)),
  CHECK ((decision = 'rule_allowed') = (matched_rule IS NOT NULL)),
  CHECK ((state = 'completed') = (status IS NOT NULL)),
  CHECK ((state = 'completed') = (completed_seq IS NOT NULL)),
  CHECK (state <> 'running' OR started_seq IS NOT NULL),
  CHECK (output_blob IS NULL OR capture IS NOT NULL),
  CHECK (result_blob IS NULL OR result IS NOT NULL),
  CHECK (result IS NULL OR (state = 'completed' AND started_seq IS NOT NULL AND decision <> 'delegated')),
  CHECK ((diff_blob IS NULL) = (diff_files IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_insertions IS NULL)),
  CHECK ((diff_blob IS NULL) = (diff_deletions IS NULL)),
  CHECK ((origin = 'model' AND provider_call_id IS NOT NULL AND parent_tool_call_id IS NULL AND line_hint IS NULL) OR
         (origin = 'script' AND provider_call_id IS NULL AND parent_tool_call_id IS NOT NULL)),
  CHECK (origin <> 'script' OR round >= 1)
) STRICT;
CREATE INDEX tool_calls_active ON tool_calls(turn_id, round, ordinal) WHERE state <> 'completed';
CREATE INDEX tool_calls_by_turn ON tool_calls(turn_id, round, ordinal);
CREATE UNIQUE INDEX tool_calls_model_ordinal ON tool_calls(turn_id, round, ordinal) WHERE origin = 'model';
CREATE INDEX tool_calls_scripts ON tool_calls(turn_id, requested_seq) WHERE origin = 'model' AND tool_name = 'run_script';
-- Started calls that may change something, for the staleness of older results.
CREATE INDEX tool_calls_changes ON tool_calls(completed_seq) WHERE started_seq IS NOT NULL AND (effects & ~33) <> 0;
CREATE UNIQUE INDEX tool_calls_child_ordinal ON tool_calls(parent_tool_call_id, ordinal) WHERE origin = 'script';


CREATE TABLE approvals (
  approval_id        BLOB PRIMARY KEY NOT NULL CHECK (length(approval_id) = 16),
  item_id            BLOB NOT NULL REFERENCES work_items(item_id),
  turn_id            BLOB NOT NULL REFERENCES turns(turn_id),
  tool_call_id       BLOB NOT NULL UNIQUE REFERENCES tool_calls(tool_call_id),
  tool_name          TEXT NOT NULL CHECK (length(CAST(tool_name AS BLOB)) BETWEEN 1 AND 64),
  effects            INTEGER NOT NULL CHECK (effects BETWEEN 0 AND 4294967295),
  args_digest        BLOB NOT NULL CHECK (length(args_digest) = 32),
  args_size          INTEGER NOT NULL CHECK (args_size >= 0),
  environment        BLOB NULL CHECK (environment IS NULL OR length(environment) = 32),
  remember_scopes    BLOB NOT NULL CHECK (length(remember_scopes) <= 8192),
  args_preview       TEXT NOT NULL CHECK (length(CAST(args_preview AS BLOB)) <= 2048),
  args_blob          BLOB NULL REFERENCES blobs(digest),
  args_media_type TEXT NULL CHECK (length(args_media_type) BETWEEN 3 AND 127),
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
  diff_blob          BLOB NULL CHECK (length(diff_blob) = 32) REFERENCES blobs(digest),
  diff_summary       BLOB NULL CHECK (length(diff_summary) BETWEEN 1 AND 16384),
  CHECK ((diff_blob IS NULL) = (diff_summary IS NULL)),
  CHECK ((args_blob IS NULL) = (args_media_type IS NULL)),
  CHECK (args_blob IS NULL OR args_blob = args_digest),
  CHECK (args_blob IS NOT NULL OR args_size = length(CAST(args_preview AS BLOB))),
  FOREIGN KEY (args_blob, args_size) REFERENCES blobs(digest, size),
  CHECK ((resolved_by_kind IS 'device') = (resolved_by_device IS NOT NULL)),
  CHECK ((state = 'pending') = (resolved_seq IS NULL)),
  CHECK ((resolved_seq IS NULL) = (resolved_by_kind IS NULL)),
  CHECK ((resolved_seq IS NULL) = (resolved_at IS NULL))
) STRICT;

CREATE INDEX approvals_pending ON approvals(requested_seq) WHERE state = 'pending';
CREATE INDEX approvals_recent ON approvals(requested_seq);

CREATE TABLE workspace_actions (
  item_id             BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id),
  attempt_id          BLOB NOT NULL UNIQUE REFERENCES execution_attempts(attempt_id),
  outcome             TEXT NULL CHECK (outcome IN ('succeeded','failed','stopped','interrupted')),
  failure_class       TEXT NULL,
  interrupted_effects TEXT NULL CHECK (interrupted_effects IN ('none','possible')),
  exit_code           INTEGER NULL,
  output_blob         BLOB NULL REFERENCES blobs(digest),
  output_media_type TEXT NULL CHECK (length(output_media_type) BETWEEN 3 AND 127),
  output_preview      TEXT NULL CHECK (length(CAST(output_preview AS BLOB)) <= 4096),
  duration_ms         INTEGER NULL CHECK (duration_ms >= 0),
  started_seq         INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  finished_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK ((output_blob IS NULL) = (output_media_type IS NULL)),
  CHECK ((finished_seq IS NULL) = (outcome IS NULL)),
  CHECK ((outcome IS 'failed') = (failure_class IS NOT NULL)),
  CHECK ((outcome IS 'interrupted') = (interrupted_effects IS NOT NULL))
) STRICT;

-- Plans the model proposed. A plan never changes; answers to it are rows of their own.
CREATE TABLE plans (
  plan_id            BLOB PRIMARY KEY NOT NULL CHECK (length(plan_id) = 16),
  turn_id            BLOB NOT NULL REFERENCES turns(turn_id),
  tool_call_id       BLOB NOT NULL UNIQUE REFERENCES tool_calls(tool_call_id),
  revises_plan_id    BLOB NULL REFERENCES plans(plan_id),
  title              TEXT NOT NULL CHECK (length(CAST(title AS BLOB)) BETWEEN 1 AND 200),
  body               TEXT NOT NULL CHECK (length(CAST(body AS BLOB)) BETWEEN 1 AND 24576),
  proposed_seq       INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  CHECK (revises_plan_id IS NULL OR revises_plan_id <> plan_id)
) STRICT;
CREATE INDEX plans_by_turn ON plans(turn_id, proposed_seq);

CREATE TABLE plan_decisions (
  decided_seq        INTEGER PRIMARY KEY NOT NULL REFERENCES events(seq),
  plan_id            BLOB NOT NULL REFERENCES plans(plan_id),
  leaf_turn_id       BLOB NOT NULL REFERENCES turns(turn_id),
  decision           TEXT NOT NULL CHECK (decision IN ('accepted','rejected')),
  start              TEXT NULL CHECK (start IN ('continue','fresh')),
  start_item_id      BLOB NULL UNIQUE REFERENCES work_items(item_id),
  decided_by_kind    TEXT NOT NULL CHECK (decided_by_kind IN ('master','device')),
  decided_by_device  BLOB NULL CHECK (length(decided_by_device) = 32),
  CHECK ((decision = 'accepted') = (start IS NOT NULL)),
  CHECK ((decision = 'accepted') = (start_item_id IS NOT NULL)),
  CHECK ((decided_by_kind IS 'device') = (decided_by_device IS NOT NULL))
) STRICT;
CREATE INDEX plan_decisions_by_plan ON plan_decisions(plan_id, decided_seq);

-- Questions about which model summarises a conversation the new model cannot read.
CREATE TABLE summary_choices (
  choice_id           BLOB PRIMARY KEY NOT NULL CHECK (length(choice_id) = 16),
  item_id             BLOB NOT NULL REFERENCES work_items(item_id),
  leaf_turn_id        BLOB NOT NULL REFERENCES turns(turn_id),
  base_root_id        BLOB NULL REFERENCES context_roots(root_id),
  old_profile_id      BLOB NOT NULL CHECK (length(old_profile_id) = 16),
  old_provider_kind   TEXT NOT NULL CHECK (length(CAST(old_provider_kind AS BLOB)) BETWEEN 1 AND 32),
  old_model           TEXT NOT NULL CHECK (length(CAST(old_model AS BLOB)) BETWEEN 1 AND 128),
  new_profile_id      BLOB NOT NULL CHECK (length(new_profile_id) = 16),
  new_provider_kind   TEXT NOT NULL CHECK (length(CAST(new_provider_kind AS BLOB)) BETWEEN 1 AND 32),
  new_model           TEXT NOT NULL CHECK (length(CAST(new_model AS BLOB)) BETWEEN 1 AND 128),
  conversation_tokens INTEGER NOT NULL CHECK (conversation_tokens > 0),
  limit_tokens        INTEGER NOT NULL CHECK (limit_tokens > 0),
  evidence            TEXT NOT NULL CHECK (evidence IN ('estimated','refused')),
  state               TEXT NOT NULL CHECK (state IN ('pending','old','new','withdrawn')),
  withdrawn_reason    TEXT NULL CHECK (withdrawn_reason IN ('message_gone','model_changed','conversation_changed','fits_now')),
  resolved_by_kind    TEXT NULL CHECK (resolved_by_kind IN ('master','device')),
  resolved_by_device  BLOB NULL CHECK (length(resolved_by_device) = 32),
  asked_seq           INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  resolved_seq        INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK (old_profile_id <> new_profile_id OR old_model <> new_model),
  CHECK (evidence = 'refused' OR conversation_tokens > limit_tokens),
  CHECK ((state = 'pending') = (resolved_seq IS NULL)),
  CHECK ((resolved_seq IS NULL) = (resolved_by_kind IS NULL)),
  CHECK ((state = 'withdrawn') = (withdrawn_reason IS NOT NULL)),
  CHECK ((resolved_by_kind IS 'device') = (resolved_by_device IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX summary_choices_one_pending ON summary_choices(state) WHERE state = 'pending';
CREATE INDEX summary_choices_by_leaf ON summary_choices(leaf_turn_id, asked_seq);

-- Runs that write a summary. A completed run has exactly one root.
CREATE TABLE context_summaries (
  summary_id        BLOB PRIMARY KEY NOT NULL CHECK (length(summary_id) = 16),
  item_id           BLOB NOT NULL REFERENCES work_items(item_id),
  at_turn_id        BLOB NOT NULL REFERENCES turns(turn_id),
  before_round      INTEGER NULL CHECK (before_round BETWEEN 1 AND 4294967295),
  cause             TEXT NOT NULL CHECK (cause IN ('automatic','overflow','command')),
  focus             TEXT NULL CHECK (length(CAST(focus AS BLOB)) BETWEEN 1 AND 2048),
  choice_id         BLOB NULL REFERENCES summary_choices(choice_id),
  prompt_version    INTEGER NOT NULL CHECK (prompt_version BETWEEN 1 AND 65535),
  profile_id        BLOB NOT NULL CHECK (length(profile_id) = 16),
  provider_kind     TEXT NOT NULL CHECK (length(CAST(provider_kind AS BLOB)) BETWEEN 1 AND 32),
  model             TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) BETWEEN 1 AND 128),
  tokens_before     INTEGER NOT NULL CHECK (tokens_before >= 0),
  state             TEXT NOT NULL CHECK (state IN ('running','completed','failed')),
  failure           TEXT NULL,
  failure_message   TEXT NULL CHECK (length(CAST(failure_message AS BLOB)) <= 1024),
  method            TEXT NULL CHECK (method IN ('whole','to_anchor','transcript')),
  requests          INTEGER NULL CHECK (requests BETWEEN 0 AND 65535),
  usage_input       INTEGER NULL CHECK (usage_input >= 0),
  usage_output      INTEGER NULL CHECK (usage_output >= 0),
  usage_reasoning   INTEGER NULL CHECK (usage_reasoning >= 0),
  usage_cache_read  INTEGER NULL CHECK (usage_cache_read >= 0),
  usage_cache_write INTEGER NULL CHECK (usage_cache_write >= 0),
  usage_cost        INTEGER NULL CHECK (usage_cost >= 0),
  usage_upstream_cost INTEGER NULL CHECK (usage_upstream_cost >= 0),
  served_model      TEXT NULL CHECK (length(CAST(served_model AS BLOB)) <= 128),
  served_provider   TEXT NULL CHECK (length(CAST(served_provider AS BLOB)) <= 64),
  latency_ms        INTEGER NULL CHECK (latency_ms >= 0),
  started_seq       INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  ended_seq         INTEGER NULL UNIQUE REFERENCES events(seq),
  CHECK (focus IS NULL OR cause = 'command'),
  CHECK ((cause = 'command') = (before_round IS NULL)),
  CHECK (cause <> 'overflow' OR before_round > 1),
  CHECK ((state = 'running') = (ended_seq IS NULL)),
  CHECK ((state = 'failed') = (failure IS NOT NULL)),
  CHECK (failure_message IS NULL OR failure IS NOT NULL),
  CHECK (state <> 'running' OR (method IS NULL AND usage_cost IS NULL AND usage_upstream_cost IS NULL
                                AND served_model IS NULL AND served_provider IS NULL)),
  CHECK (state <> 'completed' OR (method IS NOT NULL AND requests > 0)),
  CHECK ((ended_seq IS NULL) = (requests IS NULL)),
  CHECK ((ended_seq IS NULL) = (usage_input IS NULL)),
  CHECK ((ended_seq IS NULL) = (usage_output IS NULL)),
  CHECK ((ended_seq IS NULL) = (usage_reasoning IS NULL)),
  CHECK ((ended_seq IS NULL) = (usage_cache_read IS NULL)),
  CHECK ((ended_seq IS NULL) = (usage_cache_write IS NULL)),
  CHECK ((ended_seq IS NULL) = (latency_ms IS NULL))
) STRICT;
CREATE UNIQUE INDEX context_summaries_one_running ON context_summaries(state) WHERE state = 'running';
CREATE INDEX context_summaries_by_turn ON context_summaries(at_turn_id, started_seq);
CREATE INDEX context_summaries_by_choice ON context_summaries(choice_id) WHERE choice_id IS NOT NULL;

-- Where requests start reading: `seed` text instead of everything up to the anchor.
CREATE TABLE context_roots (
  root_id            BLOB PRIMARY KEY NOT NULL CHECK (length(root_id) = 16),
  previous_root_id   BLOB NULL REFERENCES context_roots(root_id),
  at_turn_id         BLOB NOT NULL REFERENCES turns(turn_id),
  before_round       INTEGER NULL CHECK (before_round BETWEEN 1 AND 4294967295),
  anchor_turn_id     BLOB NOT NULL REFERENCES turns(turn_id),
  anchor_round       INTEGER NULL CHECK (anchor_round BETWEEN 1 AND 4294967295),
  seed               TEXT NOT NULL CHECK (seed IN ('summary','plan')),
  summary_id         BLOB NULL UNIQUE REFERENCES context_summaries(summary_id),
  plan_id            BLOB NULL REFERENCES plans(plan_id),
  content_inline     TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob       BLOB NULL,
  content_media_type TEXT NULL CHECK (length(content_media_type) BETWEEN 3 AND 127),
  content_preview    TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len        INTEGER NULL CHECK (content_len > 0),
  created_seq        INTEGER NOT NULL UNIQUE REFERENCES events(seq),
  created_at         INTEGER NOT NULL CHECK (created_at >= 0),
  FOREIGN KEY (content_blob, content_len) REFERENCES blobs(digest, size),
  CHECK (previous_root_id IS NULL OR previous_root_id <> root_id),
  CHECK (anchor_turn_id <> at_turn_id OR before_round IS NULL
         OR (anchor_round IS NOT NULL AND anchor_round < before_round)),
  CHECK ((seed = 'summary') = (summary_id IS NOT NULL)),
  CHECK (seed = 'summary' OR (plan_id IS NOT NULL AND before_round IS 1 AND anchor_round IS NULL)),
  CHECK ((seed = 'summary') = (content_len IS NOT NULL)),
  CHECK (seed <> 'summary' OR ((content_inline IS NULL) <> (content_blob IS NULL))),
  CHECK (seed = 'summary' OR (content_inline IS NULL AND content_blob IS NULL)),
  CHECK ((content_blob IS NULL) = (content_media_type IS NULL)),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL))
) STRICT;
CREATE INDEX context_roots_by_turn ON context_roots(at_turn_id, created_seq);

-- User messages a root keeps word for word; `kept_bytes` is set when only a part is kept.
CREATE TABLE context_root_messages (
  root_id    BLOB NOT NULL REFERENCES context_roots(root_id),
  ordinal    INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 127),
  message_id BLOB NOT NULL REFERENCES messages(message_id),
  kept_bytes INTEGER NULL CHECK (kept_bytes > 0),
  PRIMARY KEY (root_id, ordinal),
  UNIQUE (root_id, message_id)
) STRICT, WITHOUT ROWID;
