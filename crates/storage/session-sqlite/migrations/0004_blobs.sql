-- Blob registry (S3-3 §3.4). Event-held refs are permanent; item-held refs end when a payload is replaced.
CREATE TABLE blobs (
  digest     BLOB PRIMARY KEY NOT NULL CHECK (length(digest) = 32),
  size       INTEGER NOT NULL CHECK (size BETWEEN 0 AND 67108864),
  media_type TEXT NOT NULL CHECK (length(media_type) BETWEEN 3 AND 127),
  created_at INTEGER NOT NULL CHECK (created_at >= 0)
) STRICT;
CREATE TABLE blob_refs (
  digest           BLOB NOT NULL REFERENCES blobs(digest),
  holder_event_seq INTEGER NULL REFERENCES events(seq),
  holder_item_id   BLOB NULL REFERENCES work_items(item_id) ON DELETE CASCADE,
  CHECK ((holder_event_seq IS NULL) <> (holder_item_id IS NULL))
) STRICT;
CREATE UNIQUE INDEX blob_refs_event ON blob_refs(digest, holder_event_seq) WHERE holder_event_seq IS NOT NULL;
CREATE UNIQUE INDEX blob_refs_item ON blob_refs(digest, holder_item_id) WHERE holder_item_id IS NOT NULL;
CREATE INDEX blob_refs_by_item ON blob_refs(holder_item_id) WHERE holder_item_id IS NOT NULL;
