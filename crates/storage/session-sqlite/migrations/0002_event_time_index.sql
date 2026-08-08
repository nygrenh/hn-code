CREATE INDEX session_events_occurred_at
    ON session_events (occurred_seconds, occurred_nanos);
