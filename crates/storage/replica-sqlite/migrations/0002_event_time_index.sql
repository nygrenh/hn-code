CREATE INDEX replica_events_occurred_at
    ON replica_events (occurred_seconds, occurred_nanos);
