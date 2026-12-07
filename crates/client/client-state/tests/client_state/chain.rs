//! Client-side chain verification of `SessionEvents` (S3-3 §4.1, §11).

use event_records::{BlockCompleted, BlockKind, Content, ExtList};
use hn_code_client_state::view::{
    ClientEvent, DeltaPreference, FollowMode, IntegrityFault, Intent, ProjectionState,
    SessionChange, SyncState,
};
use id_base::MasterId;
use protocol::{
    ClientBody, ErrorDetail, Live, ServerBody, SessionEvents, SubId, SubscriptionErrorReason,
    WireBytes, WireError, WireEvent, WireEventHash,
};

use crate::common::{
    Chain, Harness, OTHER_SESSION, SESSION, TEXT_BLOCK, TURN, block_started, events, master,
    open_block_events, qsession, sends, session_changes, turn_started,
};

fn opened() -> (Harness, SubId, Chain) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    (harness, sub, Chain::new(SESSION))
}

fn feed(
    harness: &mut Harness,
    sub: SubId,
    events: Vec<WireEvent>,
) -> Vec<hn_code_client_state::Effect> {
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }))
}

fn failure(effects: &[hn_code_client_state::Effect]) -> Option<IntegrityFault> {
    events(effects).iter().find_map(|event| match event {
        ClientEvent::IntegrityFailed { failure, .. } => Some(failure.fault),
        _ => None,
    })
}

/// A good genesis, then `tamper` applied to the next record.
fn assert_rejected(tamper: impl FnOnce(WireEvent) -> WireEvent, fault: IntegrityFault) {
    let (mut harness, sub, mut chain) = opened();
    let genesis = chain.genesis(master());
    feed(&mut harness, sub, vec![genesis]);
    let next = chain.event(turn_started(TURN, None, None));
    let effects = feed(&mut harness, sub, vec![tamper(next)]);
    assert_eq!(failure(&effects), Some(fault));
    let view = harness.session_view();
    assert_eq!(view.head_seq, 1, "the head stays on the last good record");
    assert!(view.turns.is_empty());
    assert!(matches!(
        view.projection,
        ProjectionState::IntegrityFailed(_)
    ));
    assert_eq!(view.sync, SyncState::Detached);
    // Stops following, with no retry loop against a bad chain.
    assert!(
        sends(&effects)
            .iter()
            .any(|frame| matches!(frame.body, ClientBody::Unsubscribe(_)))
    );
    assert!(
        sends(&effects)
            .iter()
            .all(|frame| !matches!(frame.body, ClientBody::SubscribeSession(_)))
    );
}

#[test]
fn tampered_record_fails_verification() {
    assert_rejected(
        |mut event| {
            let mut bytes = event.record.into_vec();
            let last = bytes.len() - 1;
            bytes[last] ^= 1;
            event.record = WireBytes::new(bytes);
            event
        },
        IntegrityFault::ClaimedMismatch,
    );
}

#[test]
fn record_bytes_that_do_not_decode_fail_verification() {
    assert_rejected(
        |mut event| {
            event.record = WireBytes::new(vec![0xFF; 8]);
            event
        },
        IntegrityFault::InvalidRecord,
    );
}

#[test]
fn claimed_hash_that_differs_from_the_record_fails_verification() {
    assert_rejected(
        |mut event| {
            event.hash = WireEventHash::from_bytes([0; 32]);
            event
        },
        IntegrityFault::ClaimedMismatch,
    );
}

#[test]
fn claimed_seq_that_differs_from_the_record_fails_verification() {
    assert_rejected(
        |mut event| {
            event.seq = 9;
            event
        },
        IntegrityFault::ClaimedMismatch,
    );
}

#[test]
fn gap_in_seq_fails_verification() {
    let (mut harness, sub, mut chain) = opened();
    let genesis = chain.genesis(master());
    let _skipped = chain.event(turn_started(TURN, None, None));
    let third = chain.event(block_started(TEXT_BLOCK, BlockKind::Text, 0));
    let effects = feed(&mut harness, sub, vec![genesis, third]);
    assert_eq!(
        failure(&effects),
        Some(IntegrityFault::SequenceBreak {
            expected: 2,
            actual: 3,
        })
    );
    assert_eq!(harness.session_view().head_seq, 1);
}

#[test]
fn repeat_of_seq_fails_verification() {
    let (mut harness, sub, mut chain) = opened();
    let genesis = chain.genesis(master());
    let second = chain.event(turn_started(TURN, None, None));
    feed(&mut harness, sub, vec![genesis, second.clone()]);
    let effects = feed(&mut harness, sub, vec![second]);
    assert_eq!(
        failure(&effects),
        Some(IntegrityFault::SequenceBreak {
            expected: 3,
            actual: 2,
        })
    );
}

#[test]
fn first_event_must_be_seq_one_session_created() {
    let (mut harness, sub, mut chain) = opened();
    let _genesis = chain.genesis(master());
    let second = chain.event(turn_started(TURN, None, None));
    let effects = feed(&mut harness, sub, vec![second]);
    assert_eq!(
        failure(&effects),
        Some(IntegrityFault::SequenceBreak {
            expected: 1,
            actual: 2,
        })
    );
}

#[test]
fn record_of_another_chain_fails_on_its_prev_hash() {
    let (mut harness, sub, mut chain) = opened();
    let mut fork = Chain::new(SESSION);
    let genesis = chain.genesis(master());
    let _other_genesis = fork.event(
        event_records::TitleSet {
            title: "x".try_into().unwrap(),
            source: event_records::TitleSource::User,
            item_id: None,
            ext: ExtList::empty(),
        }
        .into(),
    );
    let forked = fork.event(turn_started(TURN, None, None));
    let effects = feed(&mut harness, sub, vec![genesis, forked]);
    assert_eq!(failure(&effects), Some(IntegrityFault::PrevHashMismatch));
}

#[test]
fn record_of_another_session_fails_verification() {
    let (mut harness, sub, _) = opened();
    let mut other = Chain::new(OTHER_SESSION);
    let effects = feed(&mut harness, sub, vec![other.genesis(master())]);
    assert_eq!(failure(&effects), Some(IntegrityFault::SessionMismatch));
}

#[test]
fn chain_created_by_another_master_fails_verification() {
    let (mut harness, sub, mut chain) = opened();
    let effects = feed(
        &mut harness,
        sub,
        vec![chain.genesis(MasterId::from_bytes([1; 32]))],
    );
    assert_eq!(failure(&effects), Some(IntegrityFault::MasterMismatch));
}

#[test]
fn body_referring_to_an_unknown_turn_fails_projection() {
    let (mut harness, sub, mut chain) = opened();
    let genesis = chain.genesis(master());
    let dangling = chain.event(block_started(TEXT_BLOCK, BlockKind::Text, 0));
    let effects = feed(&mut harness, sub, vec![genesis, dangling]);
    assert_eq!(failure(&effects), Some(IntegrityFault::InvalidProjection));
}

#[test]
fn completing_a_block_twice_fails_projection() {
    let (mut harness, sub, mut chain) = opened();
    let mut stream = open_block_events(&mut chain);
    for _ in 0..2 {
        stream.push(
            chain.event(
                BlockCompleted {
                    turn_id: TURN,
                    block_id: TEXT_BLOCK,
                    content: Content::Inline("done".try_into().unwrap()),
                    partial: false,
                    ext: ExtList::empty(),
                }
                .into(),
            ),
        );
    }
    let effects = feed(&mut harness, sub, stream);
    assert_eq!(failure(&effects), Some(IntegrityFault::InvalidProjection));
}

#[test]
fn live_that_disagrees_with_the_verified_head_fails() {
    let (mut harness, sub, mut chain) = opened();
    feed(&mut harness, sub, vec![chain.genesis(master())]);
    let effects = harness.push(sub, ServerBody::Live(Live { next: 5 }));
    assert_eq!(failure(&effects), Some(IntegrityFault::LiveMismatch));
}

#[test]
fn live_at_the_head_marks_the_session_caught_up() {
    let (mut harness, sub, mut chain) = opened();
    feed(&mut harness, sub, vec![chain.genesis(master())]);
    let effects = harness.push(sub, ServerBody::Live(Live { next: 2 }));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::CaughtUp]
    ));
    assert_eq!(harness.session_view().sync, SyncState::Live);
}

#[test]
fn reopening_after_a_failure_replays_from_the_start() {
    let (mut harness, sub, mut chain) = opened();
    let genesis = chain.genesis(master());
    let mut tampered = genesis.clone();
    tampered.hash = WireEventHash::from_bytes([0; 32]);
    feed(&mut harness, sub, vec![tampered]);
    let (_, effects) = harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: DeltaPreference::On,
        follow: FollowMode::Live,
    });
    let frames = sends(&effects);
    let subscribe = frames
        .iter()
        .find_map(|frame| match &frame.body {
            ClientBody::SubscribeSession(body) => Some(body),
            _ => None,
        })
        .expect("resubscribes");
    assert_eq!(subscribe.from.after_seq, 0);
    assert_eq!(subscribe.from.after_hash, None);
    assert!(matches!(
        harness.session_view().projection,
        ProjectionState::Current
    ));
}

#[test]
fn cursor_mismatch_drops_the_projection_and_replays_from_zero() {
    let (mut harness, sub, mut chain) = opened();
    feed(&mut harness, sub, vec![chain.genesis(master())]);
    assert_eq!(harness.session_view().head_seq, 1);
    let effects = harness.push(
        sub,
        ServerBody::SubscriptionReset(protocol::SubscriptionReset {
            reason: protocol::ResetReason::LAGGED,
            resume_from: 1,
        }),
    );
    let corr = sends(&effects)
        .iter()
        .find(|frame| matches!(frame.body, ClientBody::SubscribeSession(_)))
        .expect("resubscribes after the reset")
        .parts
        .corr;
    let detail = ErrorDetail::SubscriptionError {
        reason: SubscriptionErrorReason::CURSOR_MISMATCH,
    };
    let error = WireError::new(&detail, "cursor mismatch", None).unwrap();
    let effects = harness.reply(corr, ServerBody::WireError(error));
    let frames = sends(&effects);
    let subscribe = frames
        .iter()
        .find_map(|frame| match &frame.body {
            ClientBody::SubscribeSession(body) => Some(body),
            _ => None,
        })
        .expect("replays");
    assert_eq!(subscribe.from.after_seq, 0);
    assert_eq!(subscribe.from.after_hash, None);
    assert_eq!(harness.session_view().head_seq, 0);
    assert!(
        session_changes(&effects)
            .iter()
            .any(|change| matches!(change, SessionChange::ProjectionReset))
    );
}
