//! Provisional queue rows and the "not saved" marker of memory-only changes.
use crate::prelude::*;

use client_state::re_exports::IdempotencyKey;
use client_state::view::{
    IntentId, MutationKind, OutboxPersistence, OutboxRow, OutboxState, ProvisionalItem,
};

use crate::commands::queue::{provisional_text, saved};

fn row(intent: u64, persistence: OutboxPersistence) -> OutboxRow {
    OutboxRow {
        intent: IntentId::new(intent),
        idempotency_key: IdempotencyKey::from_bytes([u8::try_from(intent).unwrap(); 16]),
        session: None,
        item_kind: None,
        state: OutboxState::Pending,
        attempts: 0,
        kind: MutationKind::SendTurn,
        item: None,
        upload: None,
        conflict: None,
        persistence,
    }
}

#[test]
fn only_a_memory_only_outbox_row_is_not_saved() {
    let outbox = [
        row(1, OutboxPersistence::Stored),
        row(2, OutboxPersistence::MemoryOnly),
    ];
    assert!(saved(IntentId::new(1), &outbox));
    assert!(!saved(IntentId::new(2), &outbox));
    assert!(
        saved(IntentId::new(3), &outbox),
        "no row, nothing to warn about"
    );
    assert!(saved(IntentId::new(2), &[]));
}

#[test]
fn a_provisional_row_shows_the_marker_only_when_not_saved() {
    let provisional = ProvisionalItem {
        intent: IntentId::new(2),
        kind: None,
        preview: String::from("a  long\nmessage"),
        delivery: None,
        overrides: None,
        retry_of: None,
        state: OutboxState::Pending,
    };
    assert_eq!(
        provisional_text(&provisional, false),
        "pending  a long message  [not saved]"
    );
    assert_eq!(
        provisional_text(&provisional, true),
        "pending  a long message"
    );
}
