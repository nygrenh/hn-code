-- Master catalog schema (S3-3 §2.2). `ACTOR(p)` columns are written out in full, and
-- table constraints follow the columns, as SQLite requires.

CREATE TABLE master_metadata (
  singleton            INTEGER PRIMARY KEY CHECK (singleton = 1),
  master_id            BLOB NOT NULL CHECK (length(master_id) = 32),
  master_static_pub    BLOB NOT NULL CHECK (length(master_static_pub) = 32),
  identity_alias       TEXT NOT NULL CHECK (identity_alias = 'master-identity'),
  key_store_backend    TEXT NOT NULL CHECK (key_store_backend IN ('file','os')),
  display_name         TEXT NOT NULL CHECK (length(CAST(display_name AS BLOB)) BETWEEN 1 AND 64),
  created_at           INTEGER NOT NULL CHECK (created_at >= 0),
  boot_epoch           INTEGER NOT NULL CHECK (boot_epoch >= 0),
  next_change_seq      INTEGER NOT NULL CHECK (next_change_seq >= 1),
  tombstone_floor      INTEGER NOT NULL DEFAULT 0 CHECK (tombstone_floor >= 0),
  default_profile_id   BLOB NULL REFERENCES model_profiles(profile_id) ON DELETE RESTRICT,
  title_profile_id     BLOB NULL REFERENCES model_profiles(profile_id) ON DELETE RESTRICT,
  default_mode         TEXT NOT NULL DEFAULT 'agent' CHECK (default_mode IN ('ask','plan','agent')),
  default_edit         TEXT NOT NULL DEFAULT 'allow' CHECK (default_edit IN ('ask','allow')),
  default_run_commands TEXT NOT NULL DEFAULT 'allow' CHECK (default_run_commands IN ('ask','allow'))
) STRICT;

CREATE TABLE projects (
  project_id          BLOB PRIMARY KEY CHECK (length(project_id) = 16),
  name                TEXT NOT NULL UNIQUE CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 128),
  repo_path           TEXT NOT NULL UNIQUE CHECK (length(CAST(repo_path AS BLOB)) BETWEEN 2 AND 4096 AND substr(repo_path,1,1) = '/'),
  created_by_kind     TEXT NOT NULL CHECK (created_by_kind IN ('master','device')),
  created_by_device   BLOB NULL CHECK (created_by_device IS NULL OR length(created_by_device) = 32) REFERENCES devices(device_id),
  created_at          INTEGER NOT NULL CHECK (created_at >= 0),
  updated_at          INTEGER NOT NULL CHECK (updated_at >= 0),
  revision            INTEGER NOT NULL CHECK (revision >= 1),
  archived_at         INTEGER NULL CHECK (archived_at >= 0),
  archived_by_kind    TEXT NULL CHECK (archived_by_kind IN ('master','device')),
  archived_by_device  BLOB NULL CHECK (archived_by_device IS NULL OR length(archived_by_device) = 32) REFERENCES devices(device_id),
  change_seq          INTEGER NOT NULL UNIQUE,
  CHECK ((created_by_kind IS 'device') = (created_by_device IS NOT NULL)),
  CHECK ((archived_by_kind IS 'device') = (archived_by_device IS NOT NULL)),
  CHECK ((archived_at IS NULL) = (archived_by_kind IS NULL))
) STRICT;

-- The captured command environment of a project; without a row commands use the baseline.
-- Lists are separated by newlines, which their entries cannot hold.
CREATE TABLE project_environments (
  project_id          BLOB PRIMARY KEY REFERENCES projects(project_id) ON DELETE RESTRICT,
  revision            INTEGER NOT NULL CHECK (revision >= 1),
  shell               TEXT NOT NULL CHECK (length(shell) BETWEEN 1 AND 64),
  inputs              TEXT NOT NULL CHECK (length(CAST(inputs AS BLOB)) <= 8448),
  capture             TEXT NOT NULL CHECK (capture IN ('idle','running','failed')),
  capture_source      BLOB NULL CHECK (capture_source IS NULL OR length(capture_source) = 32),
  capture_at          INTEGER NULL CHECK (capture_at >= 0),
  capture_by_kind     TEXT NULL CHECK (capture_by_kind IN ('master','device')),
  capture_by_device   BLOB NULL CHECK (capture_by_device IS NULL OR length(capture_by_device) = 32) REFERENCES devices(device_id),
  capture_failure     TEXT NULL CHECK (length(capture_failure) <= 32),
  capture_message     TEXT NULL CHECK (length(CAST(capture_message AS BLOB)) BETWEEN 1 AND 512),
  active_stale        TEXT NULL CHECK (active_stale IN ('refuse','accept')),
  activated_at        INTEGER NULL CHECK (activated_at >= 0),
  activated_by_kind   TEXT NULL CHECK (activated_by_kind IN ('master','device')),
  activated_by_device BLOB NULL CHECK (activated_by_device IS NULL OR length(activated_by_device) = 32) REFERENCES devices(device_id),
  updated_at          INTEGER NOT NULL CHECK (updated_at >= 0),
  CHECK ((capture = 'idle') = (capture_at IS NULL)),
  CHECK ((capture = 'running') = (capture_source IS NOT NULL)),
  CHECK ((capture = 'running') = (capture_by_kind IS NOT NULL)),
  CHECK ((capture = 'failed') = (capture_failure IS NOT NULL)),
  CHECK ((capture = 'failed') = (capture_message IS NOT NULL)),
  CHECK ((capture_by_kind IS 'device') = (capture_by_device IS NOT NULL)),
  CHECK ((active_stale IS NULL) = (activated_at IS NULL)),
  CHECK ((active_stale IS NULL) = (activated_by_kind IS NULL)),
  CHECK ((activated_by_kind IS 'device') = (activated_by_device IS NOT NULL))
) STRICT;
CREATE TABLE project_environment_captures (
  project_id  BLOB NOT NULL REFERENCES project_environments(project_id) ON DELETE CASCADE,
  role        TEXT NOT NULL CHECK (role IN ('captured','active')),
  identity    BLOB NOT NULL CHECK (length(identity) = 32),
  source      BLOB NOT NULL CHECK (length(source) = 32),
  shell       TEXT NOT NULL CHECK (length(shell) BETWEEN 1 AND 64),
  inputs      TEXT NOT NULL CHECK (length(CAST(inputs AS BLOB)) <= 8448),
  commit_name TEXT NOT NULL CHECK (length(CAST(commit_name AS BLOB)) BETWEEN 1 AND 64),
  system      TEXT NOT NULL CHECK (length(CAST(system AS BLOB)) BETWEEN 1 AND 64),
  variables   TEXT NOT NULL CHECK (length(CAST(variables AS BLOB)) <= 8448),
  captured_at INTEGER NOT NULL CHECK (captured_at >= 0),
  PRIMARY KEY (project_id, role)
) STRICT;

CREATE TABLE devices (
  device_id          BLOB PRIMARY KEY CHECK (length(device_id) = 32),
  static_pub         BLOB NOT NULL UNIQUE CHECK (length(static_pub) = 32),
  name               TEXT NOT NULL CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 64),
  kind               TEXT NOT NULL CHECK (kind IN ('cli','gui','mobile','other')),
  paired_at          INTEGER NOT NULL CHECK (paired_at >= 0),
  paired_via_invite  BLOB NULL REFERENCES invites(invite_id),
  last_seen_at       INTEGER NULL CHECK (last_seen_at >= 0),
  revoked_at         INTEGER NULL CHECK (revoked_at >= 0),
  revoked_by_kind    TEXT NULL CHECK (revoked_by_kind IN ('master','device')),
  revoked_by_device  BLOB NULL CHECK (revoked_by_device IS NULL OR length(revoked_by_device) = 32) REFERENCES devices(device_id),
  change_seq         INTEGER NOT NULL UNIQUE,
  CHECK ((revoked_by_kind IS 'device') = (revoked_by_device IS NOT NULL)),
  CHECK ((revoked_at IS NULL) = (revoked_by_kind IS NULL))
) STRICT;

CREATE TABLE invites (
  invite_id           BLOB PRIMARY KEY CHECK (length(invite_id) = 16),
  code_salt           BLOB NOT NULL CHECK (length(code_salt) = 16),
  code_hash           BLOB NOT NULL CHECK (length(code_hash) = 32),
  label               TEXT NOT NULL CHECK (length(CAST(label AS BLOB)) <= 64),
  created_by_kind     TEXT NOT NULL CHECK (created_by_kind IN ('master','device')),
  created_by_device   BLOB NULL CHECK (created_by_device IS NULL OR length(created_by_device) = 32) REFERENCES devices(device_id),
  created_at          INTEGER NOT NULL CHECK (created_at >= 0),
  expires_at          INTEGER NOT NULL CHECK (expires_at > created_at AND expires_at - created_at <= 900000),
  attempts_left       INTEGER NOT NULL CHECK (attempts_left BETWEEN 0 AND 5),
  state               TEXT NOT NULL CHECK (state IN ('open','used','exhausted','cancelled')),
  used_at             INTEGER NULL CHECK (used_at >= 0),
  used_by_device      BLOB NULL REFERENCES devices(device_id) DEFERRABLE INITIALLY DEFERRED,
  CHECK ((created_by_kind IS 'device') = (created_by_device IS NOT NULL)),
  CHECK ((state = 'used') = (used_at IS NOT NULL)),
  CHECK ((state = 'used') = (used_by_device IS NOT NULL)),
  CHECK (state <> 'exhausted' OR attempts_left = 0)
) STRICT;
CREATE INDEX invites_open ON invites(expires_at) WHERE state = 'open';

-- What the profiles with one address share. The address is the origin of their base URL.
CREATE TABLE model_servers (
  address          TEXT PRIMARY KEY CHECK (length(CAST(address AS BLOB)) <= 267 AND (address GLOB 'https://?*' OR address GLOB 'http://?*')),
  requests_at_once INTEGER NULL CHECK (requests_at_once BETWEEN 1 AND 65535),
  queue_order      TEXT NOT NULL CHECK (queue_order IN ('to_end','take_turns')),
  first_token_secs INTEGER NOT NULL CHECK (first_token_secs BETWEEN 1 AND 86400),
  revision         INTEGER NOT NULL CHECK (revision >= 1)
) STRICT;

CREATE TABLE model_profiles (
  profile_id            BLOB PRIMARY KEY CHECK (length(profile_id) = 16),
  name                  TEXT NOT NULL UNIQUE CHECK (length(CAST(name AS BLOB)) BETWEEN 1 AND 64),
  provider_kind         TEXT NOT NULL CHECK (provider_kind IN ('openai','openrouter')),
  model                 TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) BETWEEN 1 AND 128),
  base_url              TEXT NULL CHECK (base_url IS NULL OR (length(base_url) <= 2048 AND (base_url GLOB 'https://*' OR base_url GLOB 'http://*'))),
  server_address        TEXT NOT NULL REFERENCES model_servers(address) ON DELETE RESTRICT,
  max_output_tokens     INTEGER NULL CHECK (max_output_tokens IS NULL OR max_output_tokens BETWEEN 1 AND 1048576),
  context_window_tokens INTEGER NULL CHECK (context_window_tokens IS NULL OR context_window_tokens BETWEEN 1 AND 16777216),
  context_window_source TEXT NULL CHECK (context_window_source IN ('user','catalogue','server')),
  temperature_milli     INTEGER NULL CHECK (temperature_milli IS NULL OR temperature_milli BETWEEN 0 AND 2000),
  reasoning_mode        TEXT NOT NULL CHECK (reasoning_mode IN ('default','off','effort','budget')),
  reasoning_effort      TEXT NULL CHECK (reasoning_effort IN ('minimal','low','medium','high','xhigh','max')),
  reasoning_budget      INTEGER NULL CHECK (reasoning_budget IS NULL OR reasoning_budget BETWEEN 1 AND 1048576),
  reasoning_hidden      INTEGER NOT NULL CHECK (reasoning_hidden IN (0,1)),
  credential_ref        TEXT NULL UNIQUE CHECK (credential_ref GLOB 'provider-*'),
  secret_state          TEXT NOT NULL CHECK (secret_state IN ('none','set')),
  created_by_kind       TEXT NOT NULL CHECK (created_by_kind IN ('master','device')),
  created_by_device     BLOB NULL CHECK (created_by_device IS NULL OR length(created_by_device) = 32) REFERENCES devices(device_id),
  created_at            INTEGER NOT NULL CHECK (created_at >= 0),
  updated_by_kind       TEXT NOT NULL CHECK (updated_by_kind IN ('master','device')),
  updated_by_device     BLOB NULL CHECK (updated_by_device IS NULL OR length(updated_by_device) = 32) REFERENCES devices(device_id),
  updated_at            INTEGER NOT NULL CHECK (updated_at >= 0),
  revision              INTEGER NOT NULL CHECK (revision >= 1),
  change_seq            INTEGER NOT NULL UNIQUE,
  UNIQUE (profile_id, provider_kind),
  CHECK ((context_window_tokens IS NULL) = (context_window_source IS NULL)),
  CHECK ((reasoning_mode = 'effort') = (reasoning_effort IS NOT NULL)),
  CHECK ((reasoning_mode = 'budget') = (reasoning_budget IS NOT NULL)),
  CHECK ((credential_ref IS NULL) = (secret_state = 'none')),
  CHECK ((created_by_kind IS 'device') = (created_by_device IS NOT NULL)),
  CHECK ((updated_by_kind IS 'device') = (updated_by_device IS NOT NULL))
) STRICT;
CREATE INDEX model_profiles_by_server ON model_profiles(server_address);

-- OpenRouter settings. The composite key admits only OpenRouter profiles; that every
-- OpenRouter profile has a row is enforced by the store and checked on read.
CREATE TABLE openrouter_profiles (
  profile_id               BLOB PRIMARY KEY,
  provider_kind            TEXT NOT NULL DEFAULT 'openrouter' CHECK (provider_kind = 'openrouter'),
  allow_fallbacks          TEXT NOT NULL CHECK (allow_fallbacks IN ('default','allow','deny')),
  require_parameters       TEXT NOT NULL CHECK (require_parameters IN ('default','require')),
  data_collection          TEXT NOT NULL CHECK (data_collection IN ('default','allow','deny')),
  zdr                      TEXT NOT NULL CHECK (zdr IN ('default','zero_retention_only')),
  sort_by                  TEXT NULL CHECK (sort_by IN ('price','throughput','latency')),
  sort_partition           TEXT NULL CHECK (sort_partition IN ('model','none')),
  max_price_prompt         INTEGER NULL CHECK (max_price_prompt >= 0),
  max_price_completion     INTEGER NULL CHECK (max_price_completion >= 0),
  preferred_min_throughput INTEGER NULL CHECK (preferred_min_throughput BETWEEN 1 AND 1000000),
  preferred_max_latency    INTEGER NULL CHECK (preferred_max_latency BETWEEN 1 AND 3600000),
  CHECK ((sort_by IS NULL) = (sort_partition IS NULL)),
  FOREIGN KEY (profile_id, provider_kind) REFERENCES model_profiles(profile_id, provider_kind) ON DELETE CASCADE
) STRICT;
CREATE TABLE openrouter_profile_slugs (
  profile_id BLOB NOT NULL REFERENCES openrouter_profiles(profile_id) ON DELETE CASCADE,
  list       TEXT NOT NULL CHECK (list IN ('order','only','ignore')),
  position   INTEGER NOT NULL CHECK (position BETWEEN 0 AND 15),
  slug       TEXT NOT NULL CHECK (length(slug) BETWEEN 1 AND 64 AND slug NOT GLOB '*[^a-z0-9._/-]*'),
  PRIMARY KEY (profile_id, list, position),
  UNIQUE (profile_id, list, slug)
) STRICT;
CREATE TABLE openrouter_profile_quantizations (
  profile_id   BLOB NOT NULL REFERENCES openrouter_profiles(profile_id) ON DELETE CASCADE,
  position     INTEGER NOT NULL CHECK (position BETWEEN 0 AND 8),
  quantization TEXT NOT NULL CHECK (quantization IN ('int4','int8','fp4','fp6','fp8','fp16','bf16','fp32','unknown')),
  PRIMARY KEY (profile_id, position),
  UNIQUE (profile_id, quantization)
) STRICT;
CREATE TABLE openrouter_fallback_models (
  profile_id BLOB NOT NULL REFERENCES openrouter_profiles(profile_id) ON DELETE CASCADE,
  position   INTEGER NOT NULL CHECK (position BETWEEN 0 AND 7),
  model      TEXT NOT NULL CHECK (length(CAST(model AS BLOB)) BETWEEN 1 AND 128),
  PRIMARY KEY (profile_id, position),
  UNIQUE (profile_id, model)
) STRICT;

CREATE TABLE sessions (
  session_id           BLOB PRIMARY KEY CHECK (length(session_id) = 16),
  project_id           BLOB NOT NULL REFERENCES projects(project_id) ON DELETE RESTRICT,
  lifecycle            TEXT NOT NULL CHECK (lifecycle IN ('creating','active','archived','deleting')),
  availability         TEXT NOT NULL DEFAULT 'ok' CHECK (availability IN ('ok','unavailable','missing')),
  availability_reason  TEXT NULL CHECK (length(CAST(availability_reason AS BLOB)) <= 256),
  title                TEXT NOT NULL DEFAULT '' CHECK (length(CAST(title AS BLOB)) <= 200),
  title_fold           TEXT NOT NULL DEFAULT '',
  title_source         TEXT NOT NULL CHECK (title_source IN ('none','auto','user')),
  status               TEXT NOT NULL CHECK (status IN ('idle','queued','running','awaiting_approval','awaiting_choice','error')),
  error_reason         TEXT NULL CHECK (error_reason IN ('failed','interrupted')),
  mode                 TEXT NOT NULL CHECK (mode IN ('ask','plan','agent')),
  default_profile_id   BLOB NULL CHECK (default_profile_id IS NULL OR length(default_profile_id) = 16),
  queued_count         INTEGER NOT NULL DEFAULT 0 CHECK (queued_count BETWEEN 0 AND 256),
  pending_approval_id  BLOB NULL CHECK (pending_approval_id IS NULL OR length(pending_approval_id) = 16),
  pending_choice_id    BLOB NULL CHECK (length(pending_choice_id) = 16),
  attention_kind       TEXT NOT NULL DEFAULT 'none' CHECK (attention_kind IN ('none','awaiting_approval','awaiting_choice','plan_ready','turn_finished','turn_failed','interrupted')),
  attention_turn_id    BLOB NULL CHECK (attention_turn_id IS NULL OR length(attention_turn_id) = 16),
  attention_at         INTEGER NULL CHECK (attention_at >= 0),
  attention_seq        INTEGER NULL UNIQUE,
  attention_approval_id BLOB NULL CHECK (attention_approval_id IS NULL OR length(attention_approval_id) = 16),
  attention_choice_id  BLOB NULL CHECK (length(attention_choice_id) = 16),
  attention_plan_id    BLOB NULL CHECK (length(attention_plan_id) = 16),
  attention_detail     BLOB NULL CHECK (attention_detail IS NULL OR length(attention_detail) <= 1024),
  last_resolved_approval_id BLOB NULL CHECK (last_resolved_approval_id IS NULL OR length(last_resolved_approval_id) = 16),
  last_resolved_outcome TEXT NULL CHECK (last_resolved_outcome IN ('approved','denied','timed_out','cancelled_by_stop','interrupted')),
  last_resolved_by     BLOB NULL,
  last_resolved_choice_id BLOB NULL CHECK (length(last_resolved_choice_id) = 16),
  last_resolved_plan_id BLOB NULL CHECK (length(last_resolved_plan_id) = 16),
  pending_approvals    INTEGER NOT NULL DEFAULT 0 CHECK (pending_approvals BETWEEN 0 AND 4294967295),
  last_activity_at     INTEGER NOT NULL CHECK (last_activity_at >= 0),
  indexed_through_seq  INTEGER NOT NULL CHECK (indexed_through_seq >= 1),
  summary_version      INTEGER NOT NULL CHECK (summary_version >= 1),
  open_epoch           INTEGER NULL,
  created_by_kind      TEXT NOT NULL CHECK (created_by_kind IN ('master','device')),
  created_by_device    BLOB NULL CHECK (created_by_device IS NULL OR length(created_by_device) = 32) REFERENCES devices(device_id),
  created_at           INTEGER NOT NULL CHECK (created_at >= 0),
  archived_at          INTEGER NULL CHECK (archived_at >= 0),
  archived_by_kind     TEXT NULL CHECK (archived_by_kind IN ('master','device')),
  archived_by_device   BLOB NULL CHECK (archived_by_device IS NULL OR length(archived_by_device) = 32) REFERENCES devices(device_id),
  delete_requested_at  INTEGER NULL CHECK (delete_requested_at >= 0),
  deleted_by_kind      TEXT NULL CHECK (deleted_by_kind IN ('master','device')),
  deleted_by_device    BLOB NULL CHECK (deleted_by_device IS NULL OR length(deleted_by_device) = 32) REFERENCES devices(device_id),
  change_seq           INTEGER NOT NULL UNIQUE,
  CHECK ((availability = 'ok') = (availability_reason IS NULL)),
  CHECK ((status = 'error') = (error_reason IS NOT NULL)),
  CHECK ((status = 'awaiting_approval') = (pending_approval_id IS NOT NULL)),
  CHECK ((status = 'awaiting_approval') = (pending_approvals > 0)),
  CHECK ((status = 'awaiting_choice') = (pending_choice_id IS NOT NULL)),
  CHECK ((attention_kind = 'awaiting_choice') = (attention_choice_id IS NOT NULL)),
  CHECK ((attention_kind = 'plan_ready') = (attention_plan_id IS NOT NULL)),
  -- A cleared attention keeps its seq only to announce a resolved approval, choice or plan.
  CHECK (attention_kind <> 'none' OR attention_seq IS NULL OR last_resolved_approval_id IS NOT NULL
         OR last_resolved_choice_id IS NOT NULL OR last_resolved_plan_id IS NOT NULL),
  CHECK (attention_kind = 'none' OR attention_seq IS NOT NULL),
  CHECK ((created_by_kind IS 'device') = (created_by_device IS NOT NULL)),
  CHECK ((archived_by_kind IS 'device') = (archived_by_device IS NOT NULL)),
  CHECK ((lifecycle = 'archived') = (archived_at IS NOT NULL)),
  CHECK ((archived_at IS NULL) = (archived_by_kind IS NULL)),
  CHECK ((deleted_by_kind IS 'device') = (deleted_by_device IS NOT NULL)),
  CHECK ((lifecycle = 'deleting') = (delete_requested_at IS NOT NULL)),
  CHECK ((delete_requested_at IS NULL) = (deleted_by_kind IS NULL))
) STRICT;
CREATE INDEX sessions_by_project  ON sessions(project_id, last_activity_at DESC) WHERE lifecycle IN ('active','archived');
CREATE INDEX sessions_by_activity ON sessions(last_activity_at DESC)             WHERE lifecycle IN ('active','archived');
CREATE INDEX sessions_open        ON sessions(open_epoch)                        WHERE open_epoch IS NOT NULL;
CREATE INDEX sessions_attention   ON sessions(attention_seq)                     WHERE attention_seq IS NOT NULL;
CREATE INDEX sessions_by_profile  ON sessions(default_profile_id)                WHERE default_profile_id IS NOT NULL;

-- Credential aliases are immutable. The high-water mark is retained separately so
-- replacement versions are never reused, even when a candidate is aborted.
CREATE TABLE profile_credential_versions (
  profile_id      BLOB PRIMARY KEY REFERENCES model_profiles(profile_id) ON DELETE CASCADE,
  high_water_mark INTEGER NOT NULL CHECK (high_water_mark >= 0)
) STRICT;
CREATE TABLE profile_credential_replacements (
  profile_id       BLOB PRIMARY KEY REFERENCES model_profiles(profile_id) ON DELETE CASCADE,
  candidate_ref    TEXT NOT NULL UNIQUE CHECK (candidate_ref GLOB 'provider-*'),
  actor_key        BLOB NOT NULL CHECK (length(actor_key) = 32),
  idempotency_key  BLOB NOT NULL CHECK (length(idempotency_key) = 16),
  created_at       INTEGER NOT NULL CHECK (created_at >= 0)
) STRICT;
CREATE TABLE retired_credentials (
  credential_ref TEXT PRIMARY KEY CHECK (credential_ref GLOB 'provider-*'),
  profile_id     BLOB NOT NULL CHECK (length(profile_id) = 16),
  state         TEXT NOT NULL CHECK (state IN ('pending','acknowledged')),
  created_at    INTEGER NOT NULL CHECK (created_at >= 0)
) STRICT;
CREATE INDEX retired_credentials_pending ON retired_credentials(state, created_at);

CREATE TABLE catalog_tombstones (
  change_seq         INTEGER PRIMARY KEY,
  scope              TEXT NOT NULL CHECK (scope IN ('session','profile')),
  entity_id          BLOB NOT NULL CHECK (length(entity_id) = 16),
  removed_at         INTEGER NOT NULL CHECK (removed_at >= 0),
  removed_by_kind    TEXT NOT NULL CHECK (removed_by_kind IN ('master','device')),
  removed_by_device  BLOB NULL CHECK (removed_by_device IS NULL OR length(removed_by_device) = 32) REFERENCES devices(device_id),
  CHECK ((removed_by_kind IS 'device') = (removed_by_device IS NOT NULL))
) STRICT;

CREATE TABLE master_idempotency (
  actor_key           BLOB NOT NULL CHECK (length(actor_key) = 32),
  idempotency_key     BLOB NOT NULL CHECK (length(idempotency_key) = 16),
  command_kind        TEXT NOT NULL CHECK (length(command_kind) <= 48),
  command_digest      BLOB NOT NULL CHECK (length(command_digest) = 32),
  state               TEXT NOT NULL CHECK (state IN ('pending','done')),
  result              BLOB NULL CHECK (result IS NULL OR length(result) <= 4096),
  -- Links a pending record to its index row or profile replacement intent.
  pending_session_id  BLOB NULL CHECK (pending_session_id IS NULL OR length(pending_session_id) = 16),
  pending_profile_id  BLOB NULL CHECK (pending_profile_id IS NULL OR length(pending_profile_id) = 16),
  created_at          INTEGER NOT NULL CHECK (created_at >= 0),
  completed_at        INTEGER NULL CHECK (completed_at >= 0),
  CHECK ((state = 'done') = (result IS NOT NULL)),
  CHECK ((state = 'pending') = (pending_session_id IS NOT NULL OR pending_profile_id IS NOT NULL)),
  PRIMARY KEY (actor_key, idempotency_key)
) STRICT, WITHOUT ROWID;
CREATE INDEX master_idempotency_age ON master_idempotency(created_at);
CREATE INDEX master_idempotency_pending ON master_idempotency(pending_session_id) WHERE state = 'pending';
