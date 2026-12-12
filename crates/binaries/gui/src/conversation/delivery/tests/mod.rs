//! The transcript uses dispatch evidence and exact intent identity.
use crate::prelude::*;

use std::sync::Arc;

use client_state::re_exports::{IdempotencyKey, MasterId};
use client_state::view::{ItemKind, MutationKind, OutboxPersistence, Target};

use super::*;

const TEXT: &str = "same message 👩‍🔬";

fn session() -> Q<SessionId> {
    Q::new(
        MasterId::from_bytes([7; 32]),
        SessionId::from_bytes([1; 16]),
    )
}

fn send(session: Q<SessionId>, id: u64) -> OutboxRow {
    OutboxRow {
        intent: IntentId::new(id),
        idempotency_key: IdempotencyKey::from_bytes([7; 16]),
        session: Some(*session.id()),
        target: Target::Session(session),
        item_kind: Some(ItemKind::Turn),
        state: OutboxState::Pending,
        attempts: 0,
        kind: MutationKind::SendTurn,
        send_preview: Some(SendPreview::Unsent(TEXT.into())),
        item: None,
        upload: None,
        conflict: None,
        persistence: OutboxPersistence::MemoryOnly,
    }
}

#[test]
fn identical_messages_stay_distinct_and_a_possible_send_has_no_message_preview() {
    let session = session();
    let mut first = send(session, 1);
    let second = send(session, 2);
    let rows = delivery_rows(session, [&first, &second], []);
    assert_eq!(rows.len(), 2);
    assert!(rows.values().all(|row| row.preview() == Some(TEXT)));

    first.send_preview = Some(SendPreview::StatusOnly);
    for (state, status) in [
        (OutboxState::Sent, "Sending message…"),
        (OutboxState::Uncertain, "Waiting for message confirmation"),
        (OutboxState::Pending, "Message waiting to retry"),
    ] {
        first.state = state;
        let rows = delivery_rows(session, [&first, &second], []);
        let sent = rows.get(&first.intent).expect("first pending send");
        assert_eq!(sent.preview(), None);
        assert_eq!(sent.status(), status);
        assert_eq!(
            rows.get(&second.intent).and_then(DeliveryRow::preview),
            Some(TEXT)
        );
    }

    // Before the acknowledgement the verified transcript may already have the
    // first message's text. Only the second, definitely unsent send previews it.
    let before_ack = delivery_rows(session, [&first, &second], []);
    assert_eq!(
        before_ack.values().filter_map(DeliveryRow::preview).count(),
        1
    );
    // Either order of feed and acknowledgement uses the same post-ack tail.
    let after_ack = delivery_rows(session, [&second], []);
    assert!(!after_ack.contains_key(&first.intent));
    assert_eq!(
        after_ack.get(&second.intent).and_then(DeliveryRow::preview),
        Some(TEXT)
    );
}

#[test]
fn recovery_and_pending_status_share_one_row_for_the_exact_intent() {
    let session = session();
    let mut pending = send(session, 1);
    pending.state = OutboxState::Uncertain;
    pending.send_preview = Some(SendPreview::StatusOnly);
    let recovery = FailedDraft {
        intent: pending.intent,
        text: Arc::from(TEXT),
        failure: DraftFailure::Uncertain,
    };
    let failed = FailedDraft {
        intent: IntentId::new(2),
        text: Arc::from(TEXT),
        failure: DraftFailure::Failed(IntentFailure::NotConnected),
    };

    let rows = delivery_rows(session, [&pending], [&recovery, &failed]);
    assert_eq!(rows.len(), 2);
    let row = rows.get(&pending.intent).expect("pending recovery");
    assert!(row.provisional.is_some() && row.recovery.is_some());
    assert_eq!(row.preview(), None);
    assert!(row.status().contains("unconfirmed"));
    let row = rows.get(&failed.intent).expect("failed recovery");
    assert!(row.provisional.is_none() && row.recovery.is_some());
    assert_eq!(row.preview(), None);
    assert!(!row.status().is_empty());
}
