//! Provisional queue rows and the "not saved" marker of memory-only changes.
use crate::prelude::*;

use client_state::view::{IntentId, OutboxPersistence, OutboxState, ProvisionalItem};

use crate::commands::queue::provisional_text;

fn provisional(persistence: OutboxPersistence) -> ProvisionalItem {
    ProvisionalItem {
        intent: IntentId::new(2),
        kind: None,
        preview: String::from("a  long\nmessage"),
        delivery: None,
        overrides: None,
        retry_of: None,
        state: OutboxState::Pending,
        persistence,
    }
}

#[test]
fn a_provisional_row_shows_the_marker_only_when_memory_only() {
    assert_eq!(
        provisional_text(&provisional(OutboxPersistence::MemoryOnly)),
        "waiting to send  a long message  [not saved]"
    );
    assert_eq!(
        provisional_text(&provisional(OutboxPersistence::Stored)),
        "waiting to send  a long message"
    );
}
