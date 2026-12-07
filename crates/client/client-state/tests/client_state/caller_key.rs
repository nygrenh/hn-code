//! Caller-chosen idempotency keys: sent verbatim, kept across resends,
//! validated, and a reuse for another change surfaces as its own failure.

use std::time::Duration;

use hn_code_client_state::view::{
    Delivery, Intent, IntentFailure, IntentStatus, Mutation, ProfileParams, Q, RpcCode,
    SecretBytes, TurnOverrides,
};
use hn_code_client_state::{Effect, TransportEvent};
use id_base::IdempotencyKey;
use protocol::{ClientBody, ErrorDetail, ServerBody, WireError};

use crate::common::{Harness, SESSION, master, sends, statuses};

/// A valid version-4 key.
const KEY: IdempotencyKey = IdempotencyKey::from_bytes([
    0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x47, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd, 0xee, 0xff, 0x00,
]);

fn keyed_turn(key: IdempotencyKey) -> Intent {
    Intent::MutateKeyed {
        mutation: Mutation::SendTurn {
            session: Q::new(master(), SESSION),
            markdown: String::from("hi"),
            overrides: TurnOverrides::default(),
            delivery: Delivery::NextTurn,
        },
        key,
    }
}

fn turn_keys(effects: &[Effect]) -> Vec<IdempotencyKey> {
    sends(effects)
        .iter()
        .filter_map(|frame| match &frame.body {
            ClientBody::EnqueueTurn(body) => Some(body.idempotency_key),
            _ => None,
        })
        .collect()
}

#[test]
fn caller_key_is_sent_verbatim_and_listed_on_the_outbox_row() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(keyed_turn(KEY));
    assert_eq!(statuses(&effects, id), [&IntentStatus::Queued]);
    assert_eq!(turn_keys(&effects), [KEY]);
    assert_eq!(harness.state.outbox(master())[0].idempotency_key, KEY);
}

#[test]
fn caller_key_is_kept_when_the_change_is_resent_after_reconnect() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(keyed_turn(KEY));
    assert_eq!(turn_keys(&effects), [KEY]);
    let effects = harness.transport(TransportEvent::Closed);
    assert_eq!(statuses(&effects, id), [&IntentStatus::Uncertain]);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    assert_eq!(turn_keys(&effects), [KEY]);
}

#[test]
fn caller_key_that_is_not_version_4_is_refused_before_sending() {
    let mut harness = Harness::ready();
    let not_v4 = IdempotencyKey::from_bytes([0x11; 16]);
    let (id, effects) = harness.intent(keyed_turn(not_v4));
    assert_eq!(
        statuses(&effects, id),
        [&IntentStatus::Failed(IntentFailure::InvalidRequest {
            field: String::from("idempotency_key")
        })]
    );
    assert!(sends(&effects).is_empty());
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn reused_caller_key_for_another_change_fails_with_idempotency_conflict() {
    let mut harness = Harness::ready();
    let (id, effects) = harness.intent(keyed_turn(KEY));
    let corr = sends(&effects)[0].parts.corr;
    let detail = ErrorDetail::IdempotencyConflict {
        original_kind: protocol::Kind::ENQUEUE_TURN,
    };
    let error = WireError::new(&detail, "key reused", None).unwrap();
    let effects = harness.reply(corr, ServerBody::WireError(error));
    let found = statuses(&effects, id);
    let [IntentStatus::Failed(IntentFailure::IdempotencyConflict(failure))] = found.as_slice()
    else {
        panic!("idempotency conflict, got {found:?}");
    };
    assert_eq!(failure.code, RpcCode::IdempotencyConflict);
    assert!(harness.state.outbox(master()).is_empty());
}

#[test]
fn secret_bearing_change_sends_the_caller_key_once() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::MutateKeyed {
        mutation: Mutation::AddProfile {
            master: master(),
            name: String::from("p"),
            provider: hn_code_client_state::view::ProviderView::OpenAi,
            model: String::from("m"),
            base_url: None,
            params: ProfileParams::default(),
            secret: Some(SecretBytes::new(b"sk-test".to_vec())),
        },
        key: KEY,
    });
    let keys: Vec<IdempotencyKey> = sends(&effects)
        .iter()
        .filter_map(|frame| match &frame.body {
            ClientBody::AddProfile(body) => Some(body.idempotency_key),
            _ => None,
        })
        .collect();
    assert_eq!(keys, [KEY]);
    assert!(harness.state.outbox(master()).is_empty());
}
