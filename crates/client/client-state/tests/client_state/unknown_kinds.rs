//! Unknown event kinds and frames (S3-3 §4.5, S3-2 §6.2).

use event_records::{EventFlags, EventHash};
use hn_code_client_state::view::{
    ClientEvent, IntegrityFault, KeptRecordView, ProjectionState, SyncState,
};
use protocol::{FrameFlags, ServerBody, SessionEvents, SubId};

use crate::common::{
    Chain, Harness, SESSION, TURN, events, master, qsession, turn_started, unknown_frame, wire,
};

const NON_CRITICAL: u16 = 0xF001;
const CRITICAL: u16 = 0xF002;

fn opened_with_genesis() -> (Harness, SubId, Chain) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let genesis = chain.genesis(master());
    harness.push(
        sub,
        ServerBody::SessionEvents(SessionEvents {
            events: vec![genesis],
        }),
    );
    (harness, sub, chain)
}

fn feed(
    harness: &mut Harness,
    sub: SubId,
    events: Vec<protocol::WireEvent>,
) -> Vec<hn_code_client_state::Effect> {
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }))
}

fn upgrades(effects: &[hn_code_client_state::Effect]) -> usize {
    events(effects)
        .iter()
        .filter(|event| matches!(event, ClientEvent::UpgradeRequired { .. }))
        .count()
}

#[test]
fn unknown_non_critical_kind_is_kept_verified_and_skipped() {
    let (mut harness, sub, mut chain) = opened_with_genesis();
    let unknown = chain.test_kind(NON_CRITICAL, EventFlags::NONE);
    let hash: EventHash = unknown.hash();
    let next = chain.event(turn_started(TURN, None, None));
    let effects = feed(&mut harness, sub, vec![wire(&unknown), next]);
    assert_eq!(upgrades(&effects), 0);
    let view = harness.session_view();
    assert_eq!(view.head_seq, 3);
    assert_eq!(view.turns.len(), 1, "projection continues past it");
    assert_eq!(view.projection, ProjectionState::Current);
    assert_eq!(
        view.kept_records,
        [KeptRecordView {
            seq: 2,
            kind: NON_CRITICAL,
        }]
    );
    let bytes = harness.state.kept_record(qsession(), 2).expect("kept");
    assert_eq!(EventHash::of_record(bytes), hash, "kept verbatim");
}

#[test]
fn unknown_critical_kind_freezes_projection_and_emits_upgrade_required_once() {
    let (mut harness, sub, mut chain) = opened_with_genesis();
    let unknown = chain.test_kind(CRITICAL, EventFlags::CRITICAL);
    let effects = feed(&mut harness, sub, vec![wire(&unknown)]);
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::UpgradeRequired {
            seq: 2,
            kind: CRITICAL,
            ..
        }
    )));
    // Later records verify and are kept, but no longer project or re-announce.
    let later = chain.event(turn_started(TURN, None, None));
    let effects = feed(&mut harness, sub, vec![later]);
    assert_eq!(upgrades(&effects), 0);
    let view = harness.session_view();
    assert_eq!(view.head_seq, 3);
    assert!(view.turns.is_empty());
    assert_eq!(
        view.projection,
        ProjectionState::UpgradeRequired {
            seq: 2,
            kind: CRITICAL,
        }
    );
    assert_eq!(view.kept_records.len(), 2);
    assert_eq!(view.sync, SyncState::CatchingUp);
}

#[test]
fn records_after_a_freeze_are_still_verified() {
    let (mut harness, sub, mut chain) = opened_with_genesis();
    let unknown = chain.test_kind(CRITICAL, EventFlags::CRITICAL);
    feed(&mut harness, sub, vec![wire(&unknown)]);
    let mut later = chain.event(turn_started(TURN, None, None));
    later.hash = protocol::WireEventHash::from_bytes([0; 32]);
    let effects = feed(&mut harness, sub, vec![later]);
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::IntegrityFailed { failure, .. } if failure.fault == IntegrityFault::ClaimedMismatch
    )));
}

#[test]
fn reserved_flag_bit_is_treated_as_unknown_critical() {
    let (mut harness, sub, mut chain) = opened_with_genesis();
    let unknown = chain.test_kind(NON_CRITICAL, EventFlags::from_bits(0b100));
    let effects = feed(&mut harness, sub, vec![wire(&unknown)]);
    assert_eq!(upgrades(&effects), 1);
}

#[test]
fn deltas_are_ignored_after_a_freeze() {
    let (mut harness, sub, mut chain) = opened_with_genesis();
    let unknown = chain.test_kind(CRITICAL, EventFlags::CRITICAL);
    feed(&mut harness, sub, vec![wire(&unknown)]);
    let effects = harness.push(
        sub,
        ServerBody::BlockDelta(protocol::BlockDelta {
            block_id: crate::common::TEXT_BLOCK,
            delta_seq: 1,
            text: String::from("x"),
        }),
    );
    assert!(events(&effects).is_empty());
}

#[test]
fn unknown_push_without_must_understand_is_ignored() {
    let (mut harness, sub, _) = opened_with_genesis();
    let effects = harness.frame(unknown_frame(0x7002, 0, sub.0, FrameFlags::empty()));
    assert!(events(&effects).is_empty());
    assert_eq!(harness.session_view().sync, SyncState::CatchingUp);
}

#[test]
fn unknown_push_with_must_understand_ends_the_sub_and_raises_upgrade_required() {
    let (mut harness, sub, _) = opened_with_genesis();
    let effects = harness.frame(unknown_frame(0x7002, 0, sub.0, FrameFlags::MUST_UNDERSTAND));
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::UpgradeRequiredByFrame { kind: 0x7002, .. }
    )));
    assert_eq!(harness.session_view().sync, SyncState::Detached);
}
