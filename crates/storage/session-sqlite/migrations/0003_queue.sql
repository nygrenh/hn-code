-- Queue, lanes, attempts and idempotency (S3-3 §3.3).
CREATE TABLE queue_meta (
  singleton        INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
  revision         INTEGER NOT NULL CHECK (revision >= 0),
  next_change_seq  INTEGER NOT NULL CHECK (next_change_seq >= 1),
  change_floor     INTEGER NOT NULL DEFAULT 0 CHECK (change_floor >= 0)
) STRICT;

CREATE TABLE work_items (
  item_id             BLOB PRIMARY KEY NOT NULL CHECK (length(item_id) = 16),
  lane_kind           TEXT NOT NULL CHECK (lane_kind IN ('control','turn','workspace','background','subagent')),
  lane_key            TEXT NOT NULL CHECK (length(lane_key) <= 64 AND lane_key NOT GLOB '*[^a-z0-9_-]*'),
  kind                TEXT NOT NULL,
  state               TEXT NOT NULL CHECK (state IN ('queued','running','stopping','succeeded','failed','stopped','interrupted','cancelled','delivered')),
  position            INTEGER NOT NULL,
  steer               INTEGER NOT NULL DEFAULT 0 CHECK (steer IN (0,1)),
  profile_override    BLOB NULL CHECK (profile_override IS NULL OR length(profile_override) = 16),
  mode_override       TEXT NULL CHECK (mode_override IN ('ask','plan','agent')),
  retry_of            BLOB NULL REFERENCES work_items(item_id),
  item_revision       INTEGER NOT NULL CHECK (item_revision >= 1),
  payload_bytes       INTEGER NOT NULL CHECK (payload_bytes BETWEEN 0 AND 8388608),
  submitted_by_kind   TEXT NOT NULL CHECK (submitted_by_kind IN ('master','device')),
  submitted_by_device BLOB CHECK (submitted_by_device IS NULL OR length(submitted_by_device) = 32),
  submitted_at        INTEGER NOT NULL CHECK (submitted_at >= 0),
  edited_by_kind      TEXT CHECK (edited_by_kind IN ('master','device')),
  edited_by_device    BLOB CHECK (edited_by_device IS NULL OR length(edited_by_device) = 32),
  edited_at           INTEGER NULL CHECK (edited_at >= 0),
  claimed_at          INTEGER NULL CHECK (claimed_at >= 0),
  cancel_requested_at INTEGER NULL CHECK (cancel_requested_at >= 0),
  finished_at         INTEGER NULL CHECK (finished_at >= 0),
  claim_seq           INTEGER NULL REFERENCES events(seq),
  terminal_seq        INTEGER NULL REFERENCES events(seq),
  failure_class       TEXT NULL,
  failure_message     TEXT NULL CHECK (length(CAST(failure_message AS BLOB)) <= 1024),
  interrupted_effects TEXT NULL CHECK (interrupted_effects IN ('none','possible')),
  interrupt_reason    TEXT NULL CHECK (interrupt_reason IN ('crash','shutdown')),
  ended_by_item       BLOB NULL REFERENCES work_items(item_id),
  ended_by_kind       TEXT CHECK (ended_by_kind IN ('master','device')),
  ended_by_device     BLOB CHECK (ended_by_device IS NULL OR length(ended_by_device) = 32),
  delivered_turn_id   BLOB NULL REFERENCES turns(turn_id),
  change_seq          INTEGER NOT NULL UNIQUE,
  CHECK ((lane_kind IN ('background','subagent')) = (lane_key <> '')),
  CHECK (lane_kind || ':' || kind IN (
    'control:stop','control:set_title',
    'turn:turn','turn:regenerate','turn:edit_and_resend','turn:set_policy','turn:set_active_branch',
    'turn:summarise','turn:select_context_root','turn:carry_out_plan',
    'workspace:execute',
    'background:generate_title')),
  CHECK (lane_kind <> 'control' OR state = 'succeeded'),
  CHECK (steer = 0 OR kind = 'turn'),
  CHECK (state <> 'delivered' OR steer = 1),
  CHECK ((profile_override IS NULL AND mode_override IS NULL) OR kind IN ('turn','regenerate','edit_and_resend','carry_out_plan')),
  CHECK ((submitted_by_kind IS 'device') = (submitted_by_device IS NOT NULL)),
  CHECK ((edited_by_kind IS 'device') = (edited_by_device IS NOT NULL)),
  CHECK ((edited_at IS NULL) = (edited_by_kind IS NULL)),
  CHECK ((state IN ('queued','running','stopping')) = (finished_at IS NULL)),
  CHECK (state <> 'stopping' OR cancel_requested_at IS NOT NULL),
  CHECK ((state = 'failed') = (failure_class IS NOT NULL)),
  CHECK ((state = 'interrupted') = (interrupted_effects IS NOT NULL)),
  CHECK ((interrupted_effects IS NULL) = (interrupt_reason IS NULL)),
  CHECK ((ended_by_kind IS 'device') = (ended_by_device IS NOT NULL)),
  CHECK ((state IN ('stopped','cancelled')) = (ended_by_kind IS NOT NULL)),
  CHECK ((state = 'delivered') = (delivered_turn_id IS NOT NULL))
) STRICT;
CREATE UNIQUE INDEX work_items_lane_order ON work_items(lane_kind, lane_key, position) WHERE state IN ('queued','running','stopping');
CREATE INDEX work_items_queued ON work_items(lane_kind, lane_key, position) WHERE state = 'queued';
CREATE INDEX work_items_active ON work_items(state) WHERE state IN ('running','stopping');
CREATE INDEX work_items_retry ON work_items(retry_of) WHERE retry_of IS NOT NULL;
CREATE INDEX work_items_last_terminal ON work_items(lane_kind, finished_at) WHERE finished_at IS NOT NULL;

CREATE TABLE payload_turn (
  item_id         BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  content_inline  TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob    BLOB NULL,
  content_media_type TEXT NULL CHECK (length(content_media_type) BETWEEN 3 AND 127),
  content_preview TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len     INTEGER NOT NULL CHECK (content_len BETWEEN 0 AND 67108864),
  CHECK ((content_inline IS NULL) <> (content_blob IS NULL)),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL)),
  CHECK ((content_blob IS NULL) = (content_media_type IS NULL)),
  FOREIGN KEY (content_blob, content_len) REFERENCES blobs(digest, size)
) STRICT;
CREATE TABLE payload_attachments (
  item_id  BLOB NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  ordinal  INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 15),
  digest   BLOB NOT NULL,
  size     INTEGER NOT NULL CHECK (size BETWEEN 0 AND 67108864),
  media_type TEXT NOT NULL CHECK (length(media_type) BETWEEN 3 AND 127),
  name     TEXT NOT NULL CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 255),
  FOREIGN KEY (digest, size) REFERENCES blobs(digest, size),
  PRIMARY KEY (item_id, ordinal)
) STRICT, WITHOUT ROWID;
CREATE TABLE payload_regenerate (
  item_id BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  turn_id BLOB NOT NULL REFERENCES turns(turn_id)
) STRICT;
CREATE TABLE payload_edit_and_resend (
  item_id         BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  turn_id         BLOB NOT NULL REFERENCES turns(turn_id),
  content_inline  TEXT NULL CHECK (length(CAST(content_inline AS BLOB)) <= 24576),
  content_blob    BLOB NULL,
  content_media_type TEXT NULL CHECK (length(content_media_type) BETWEEN 3 AND 127),
  content_preview TEXT NULL CHECK (length(CAST(content_preview AS BLOB)) <= 2048),
  content_len     INTEGER NOT NULL CHECK (content_len BETWEEN 0 AND 67108864),
  CHECK ((content_inline IS NULL) <> (content_blob IS NULL)),
  CHECK ((content_blob IS NULL) = (content_preview IS NULL)),
  CHECK ((content_blob IS NULL) = (content_media_type IS NULL)),
  FOREIGN KEY (content_blob, content_len) REFERENCES blobs(digest, size)
) STRICT;
CREATE TABLE payload_set_policy (
  item_id             BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  mode                TEXT NULL CHECK (mode IN ('ask','plan','agent')),
  default_profile     TEXT NOT NULL CHECK (default_profile IN ('keep','clear','set')),
  default_profile_id  BLOB NULL CHECK (default_profile_id IS NULL OR length(default_profile_id) = 16),
  approval_timeout    TEXT NOT NULL CHECK (approval_timeout IN ('keep','clear','set')),
  approval_timeout_ms INTEGER NULL CHECK (approval_timeout_ms IS NULL OR approval_timeout_ms BETWEEN 30000 AND 86400000),
  CHECK ((default_profile = 'set') = (default_profile_id IS NOT NULL)),
  CHECK ((approval_timeout = 'set') = (approval_timeout_ms IS NOT NULL))
) STRICT;
-- An add row holds the rule fields, whose id is minted when the policy applies; a remove row holds the id.
CREATE TABLE payload_set_policy_rules (
  item_id   BLOB NOT NULL REFERENCES payload_set_policy(item_id) ON DELETE CASCADE,
  ordinal   INTEGER NOT NULL CHECK (ordinal BETWEEN 0 AND 31),
  op        TEXT NOT NULL CHECK (op IN ('add','remove')),
  tool_name TEXT NULL CHECK (length(CAST(tool_name AS BLOB)) BETWEEN 1 AND 64),
  effect    TEXT NULL CHECK (effect IN ('read_workspace','write_workspace','run_process','network','external')),
  matcher   TEXT NULL CHECK (matcher IN ('any','argv_prefix','path_glob')),
  pattern   TEXT NULL CHECK (length(CAST(pattern AS BLOB)) <= 512),
  environment BLOB NULL CHECK (environment IS NULL OR length(environment) = 32),
  rule_id   BLOB NULL CHECK (rule_id IS NULL OR length(rule_id) = 16),
  CHECK (op <> 'add' OR (tool_name IS NOT NULL AND effect IS NOT NULL AND matcher IS NOT NULL AND pattern IS NOT NULL AND rule_id IS NULL)),
  CHECK (op <> 'remove' OR (rule_id IS NOT NULL AND tool_name IS NULL AND effect IS NULL AND matcher IS NULL AND pattern IS NULL AND environment IS NULL)),
  CHECK (environment IS NULL OR effect = 'run_process'),
  CHECK (matcher IS NULL OR (matcher = 'any') = (pattern = '')),
  PRIMARY KEY (item_id, ordinal)
) STRICT, WITHOUT ROWID;
CREATE TABLE payload_set_active_branch (
  item_id      BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  leaf_turn_id BLOB NOT NULL REFERENCES turns(turn_id)
) STRICT;
CREATE TABLE payload_summarise (
  item_id BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  focus   TEXT NULL CHECK (length(CAST(focus AS BLOB)) BETWEEN 1 AND 2048)
) STRICT;
CREATE TABLE payload_select_context_root (
  item_id BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  turn_id BLOB NOT NULL REFERENCES turns(turn_id),
  root_id BLOB NULL REFERENCES context_roots(root_id)
) STRICT;
CREATE TABLE payload_carry_out_plan (
  item_id      BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  plan_id      BLOB NOT NULL REFERENCES plans(plan_id),
  leaf_turn_id BLOB NOT NULL REFERENCES turns(turn_id),
  start        TEXT NOT NULL CHECK (start IN ('continue','fresh')),
  note         TEXT NULL CHECK (length(CAST(note AS BLOB)) BETWEEN 1 AND 24576)
) STRICT;
CREATE TABLE payload_execute (
  item_id    BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  argv       BLOB NOT NULL CHECK (length(argv) BETWEEN 2 AND 16384),
  cwd        TEXT NOT NULL CHECK (length(CAST(cwd AS BLOB)) <= 1024),
  timeout_ms INTEGER NOT NULL CHECK (timeout_ms BETWEEN 1000 AND 1800000)
) STRICT;
CREATE TABLE payload_generate_title (
  item_id      BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  from_turn_id BLOB NOT NULL REFERENCES turns(turn_id)
) STRICT;
CREATE TABLE payload_set_title (
  item_id BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  title   TEXT NOT NULL CHECK (length(CAST(title AS BLOB)) <= 200)
) STRICT;
CREATE TABLE payload_stop (
  item_id        BLOB PRIMARY KEY NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  scope          TEXT NOT NULL CHECK (scope IN ('running_turn','item','everything')),
  target_item_id BLOB NULL REFERENCES work_items(item_id),
  CHECK ((scope = 'item') = (target_item_id IS NOT NULL))
) STRICT;
CREATE TABLE stop_targets (
  stop_item_id    BLOB NOT NULL REFERENCES work_items(item_id),
  target_item_id  BLOB NOT NULL REFERENCES work_items(item_id),
  prior_state     TEXT NOT NULL CHECK (prior_state IN ('queued','running','stopping','succeeded','failed','stopped','interrupted','cancelled','delivered')),
  resulting_state TEXT NOT NULL CHECK (resulting_state IN ('queued','running','stopping','succeeded','failed','stopped','interrupted','cancelled','delivered')),
  PRIMARY KEY (stop_item_id, target_item_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE work_item_resources (
  item_id      BLOB NOT NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  resource     TEXT NOT NULL CHECK (resource IN ('folder','process','model','session_active')),
  resource_key TEXT NOT NULL CHECK (length(resource_key) <= 64),
  mode         TEXT NOT NULL CHECK (mode IN ('shared','exclusive','counted')),
  PRIMARY KEY (item_id, resource, resource_key)
) STRICT, WITHOUT ROWID;

CREATE TABLE queue_changes (
  change_seq    INTEGER PRIMARY KEY NOT NULL,
  item_id       BLOB NOT NULL REFERENCES work_items(item_id),
  change        TEXT NOT NULL CHECK (change IN ('enqueued','moved','replaced','overrides_set','steer_set','claimed','stop_requested','finished','cancelled','delivered','reverted_to_turn')),
  item_revision INTEGER NOT NULL CHECK (item_revision >= 1),
  by_kind       TEXT NOT NULL CHECK (by_kind IN ('master','device')),
  by_device     BLOB CHECK (by_device IS NULL OR length(by_device) = 32),
  at            INTEGER NOT NULL CHECK (at >= 0),
  CHECK ((by_kind IS 'device') = (by_device IS NOT NULL))
) STRICT;

CREATE TABLE execution_attempts (
  attempt_id   BLOB PRIMARY KEY NOT NULL CHECK (length(attempt_id) = 16),
  item_id      BLOB NOT NULL REFERENCES work_items(item_id),
  tool_call_id BLOB NULL UNIQUE REFERENCES tool_calls(tool_call_id),
  action       TEXT NOT NULL CHECK (action IN ('tool','workspace_action')),
  state        TEXT NOT NULL CHECK (state IN ('started','finished')),
  started_at   INTEGER NOT NULL CHECK (started_at >= 0),
  finished_at  INTEGER NULL CHECK (finished_at >= 0),
  CHECK ((action = 'tool') = (tool_call_id IS NOT NULL)),
  CHECK ((state = 'started') = (finished_at IS NULL))
) STRICT;
CREATE INDEX execution_attempts_open ON execution_attempts(item_id) WHERE state = 'started';

CREATE TABLE idempotency (
  actor_key       BLOB NOT NULL CHECK (length(actor_key) = 32),
  idempotency_key BLOB NOT NULL CHECK (length(idempotency_key) = 16),
  command_kind    TEXT NOT NULL CHECK (length(command_kind) <= 48),
  command_digest  BLOB NOT NULL CHECK (length(command_digest) = 32),
  item_id         BLOB NULL REFERENCES work_items(item_id),
  result          BLOB NOT NULL CHECK (length(result) <= 4096),
  created_at      INTEGER NOT NULL CHECK (created_at >= 0),
  PRIMARY KEY (actor_key, idempotency_key)
) STRICT, WITHOUT ROWID;
CREATE INDEX idempotency_age ON idempotency(created_at);
