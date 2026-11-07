-- Session metadata, actor lease and the append-only event log (S3-3 §3.1).
CREATE TABLE session_meta (
  singleton          INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
  session_id         BLOB NOT NULL CHECK (length(session_id) = 16),
  master_id          BLOB NOT NULL CHECK (length(master_id) = 32),
  project_id         BLOB NOT NULL CHECK (length(project_id) = 16),
  event_format       INTEGER NOT NULL CHECK (event_format = 1),
  created_at         INTEGER NOT NULL CHECK (created_at >= 0),
  created_by_kind    TEXT NOT NULL CHECK (created_by_kind IN ('master','device')),
  created_by_device  BLOB CHECK (created_by_device IS NULL OR length(created_by_device) = 32),
  CHECK ((created_by_kind IS 'device') = (created_by_device IS NOT NULL))
) STRICT;

CREATE TABLE actor_lease (
  singleton       INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
  fence           INTEGER NOT NULL CHECK (fence >= 0),
  holder          BLOB NULL CHECK (holder IS NULL OR length(holder) = 16),
  acquired_at     INTEGER NULL CHECK (acquired_at >= 0),
  last_commit_at  INTEGER NULL CHECK (last_commit_at >= 0),
  clean_close     INTEGER NOT NULL CHECK (clean_close IN (0,1))
) STRICT;

CREATE TABLE events (
  seq           INTEGER PRIMARY KEY NOT NULL CHECK (seq >= 1),
  event_id      BLOB NOT NULL UNIQUE CHECK (length(event_id) = 16),
  kind          INTEGER NOT NULL CHECK (kind BETWEEN 1 AND 65535),
  flags         INTEGER NOT NULL CHECK (flags BETWEEN 0 AND 65535),
  occurred_at   INTEGER NOT NULL CHECK (occurred_at >= 0),
  actor_kind    TEXT NOT NULL CHECK (actor_kind IN ('master','device')),
  actor_device  BLOB CHECK (actor_device IS NULL OR length(actor_device) = 32),
  turn_id       BLOB NULL CHECK (turn_id IS NULL OR length(turn_id) = 16),
  record        BLOB NOT NULL CHECK (length(record) BETWEEN 1 AND 32768),
  hash          BLOB NOT NULL UNIQUE CHECK (length(hash) = 32),
  CHECK ((actor_kind IS 'device') = (actor_device IS NOT NULL))
) STRICT;
CREATE INDEX events_by_turn ON events(turn_id, seq) WHERE turn_id IS NOT NULL;
CREATE TRIGGER events_append_only_u BEFORE UPDATE ON events BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER events_append_only_d BEFORE DELETE ON events BEGIN SELECT RAISE(ABORT, 'events are append-only'); END;
CREATE TRIGGER events_contiguous BEFORE INSERT ON events
  WHEN NEW.seq <> COALESCE((SELECT max(seq) FROM events), 0) + 1
  BEGIN SELECT RAISE(ABORT, 'event sequence gap'); END;
