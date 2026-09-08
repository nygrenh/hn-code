-- Durable singleton ownership prevents overlapping master processes from
-- claiming different queue items at the same time.
CREATE TABLE queue_worker_lease (
    singleton INTEGER PRIMARY KEY NOT NULL CHECK (singleton = 1),
    worker_id TEXT,
    lease_fence INTEGER NOT NULL CHECK (lease_fence >= 0),
    lease_until_seconds INTEGER,
    lease_until_nanos INTEGER CHECK (lease_until_nanos IS NULL OR lease_until_nanos BETWEEN 0 AND 999999999),
    CHECK ((worker_id IS NULL AND lease_until_seconds IS NULL AND lease_until_nanos IS NULL)
        OR (worker_id IS NOT NULL AND lease_until_seconds IS NOT NULL AND lease_until_nanos IS NOT NULL))
) STRICT;
INSERT INTO queue_worker_lease (singleton, worker_id, lease_fence)
VALUES (1, NULL, 0);
