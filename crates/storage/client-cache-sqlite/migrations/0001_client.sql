-- client.db (S3-3 §9): the master registry and outbox are state; the rest is cache.

CREATE TABLE masters (
  master_id          BLOB PRIMARY KEY CHECK (length(master_id) = 32),
  master_static_pub  BLOB NOT NULL UNIQUE CHECK (length(master_static_pub) = 32),
  label              TEXT NOT NULL CHECK (length(CAST(label AS BLOB)) BETWEEN 1 AND 64),
  -- newline-separated URLs; Rust validation bounds count and length first
  endpoints          TEXT NOT NULL CHECK (length(CAST(endpoints AS BLOB)) BETWEEN 1 AND 4096),
  credential_alias   TEXT NOT NULL UNIQUE
                       CHECK (length(CAST(credential_alias AS BLOB)) BETWEEN 1 AND 128),
  device_id          BLOB NOT NULL CHECK (length(device_id) = 32),
  auto_connect       INTEGER NOT NULL CHECK (auto_connect IN (0, 1)),
  state              TEXT NOT NULL CHECK (state IN ('active', 'revoked')),
  added_at           INTEGER NOT NULL CHECK (added_at >= 0),
  last_ready_at      INTEGER NULL CHECK (last_ready_at IS NULL OR last_ready_at >= 0)
) STRICT;

CREATE TABLE catalog_cache (
  master_id   BLOB NOT NULL REFERENCES masters (master_id) ON DELETE CASCADE,
  scope       TEXT NOT NULL CHECK (scope IN ('project', 'session', 'profile', 'attention')),
  entity_id   BLOB NOT NULL CHECK (length(entity_id) = 16),
  change_seq  INTEGER NOT NULL CHECK (change_seq >= 0),
  row         BLOB NOT NULL CHECK (length(row) <= 16384),
  PRIMARY KEY (master_id, scope, entity_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE cursors (
  master_id   BLOB NOT NULL REFERENCES masters (master_id) ON DELETE CASCADE,
  scope       TEXT NOT NULL CHECK (scope IN ('projects', 'sessions', 'profiles', 'attention', 'queue')),
  -- empty for master-wide feeds
  session_id  BLOB NOT NULL CHECK (length(session_id) IN (0, 16)),
  cursor      INTEGER NOT NULL CHECK (cursor >= 0),
  updated_at  INTEGER NOT NULL CHECK (updated_at >= 0),
  CHECK ((scope = 'queue') = (length(session_id) = 16)),
  PRIMARY KEY (master_id, scope, session_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE cached_sessions (
  master_id       BLOB NOT NULL REFERENCES masters (master_id) ON DELETE CASCADE,
  session_id      BLOB NOT NULL CHECK (length(session_id) = 16),
  head_seq        INTEGER NOT NULL CHECK (head_seq >= 1),
  head_hash       BLOB NOT NULL CHECK (length(head_hash) = 32),
  bytes           INTEGER NOT NULL CHECK (bytes >= 0),
  last_access_at  INTEGER NOT NULL CHECK (last_access_at >= 0),
  PRIMARY KEY (master_id, session_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE events (
  master_id   BLOB NOT NULL,
  session_id  BLOB NOT NULL,
  seq         INTEGER NOT NULL CHECK (seq >= 1),
  record      BLOB NOT NULL CHECK (length(record) BETWEEN 1 AND 32768),
  hash        BLOB NOT NULL CHECK (length(hash) = 32),
  PRIMARY KEY (master_id, session_id, seq),
  FOREIGN KEY (master_id, session_id)
    REFERENCES cached_sessions (master_id, session_id) ON DELETE CASCADE
) STRICT;

CREATE TABLE outbox (
  master_id           BLOB NOT NULL REFERENCES masters (master_id) ON DELETE CASCADE,
  idempotency_key     BLOB NOT NULL CHECK (length(idempotency_key) = 16),
  session_id          BLOB NULL CHECK (session_id IS NULL OR length(session_id) = 16),
  -- intent order per master
  order_key           INTEGER NOT NULL CHECK (order_key >= 1),
  payload             BLOB NOT NULL CHECK (length(payload) <= 65536),
  state               TEXT NOT NULL CHECK (state IN ('pending', 'sent', 'uncertain', 'conflict')),
  attempts            INTEGER NOT NULL CHECK (attempts >= 0),
  created_at          INTEGER NOT NULL CHECK (created_at >= 0),
  owner_instance      BLOB NOT NULL CHECK (length(owner_instance) = 16),
  owner_heartbeat_at  INTEGER NOT NULL CHECK (owner_heartbeat_at >= 0),
  PRIMARY KEY (master_id, idempotency_key),
  UNIQUE (master_id, order_key)
) STRICT;

CREATE INDEX outbox_owner ON outbox (owner_instance);
