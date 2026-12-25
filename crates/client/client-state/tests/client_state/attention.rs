//! The attention feed: replay then live, resolution transitions, deduplicated notifications.

use std::time::Duration;

use hn_code_client_state::Effect;
use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{
    Actor, ApprovalState, AttentionChange, AttentionState, ClientEvent, Effects, FailureClass,
    Intent, Notification, NotifyKind, Q,
};
use id_base::{ItemId, PlanId, SessionId, SummaryChoiceId, TurnId};
use protocol::{
    ApprovalState as WireState, AttentionChanges, AttentionCursor, AttentionEntryW,
    AttentionSnapshotPage, AttentionState as WireAttention, ClientBody, Corr,
    Effects as WireEffects, FailureClass as WireClass, Live, OpenEnum, Page, ResetReason,
    ResolvedApprovalW, ServerBody, SubHead, SubId, Subscribed, SubscriptionReset, UnixMillis,
    WireActor, WireBytes,
};

use crate::common::{
    Harness, OTHER_SESSION, PROJECT, SESSION, disconnected, events, master, sends,
};
use crate::tool_events::{APPROVAL, DEVICE_B};

const TURN_A: TurnId = TurnId::from_bytes([60; 16]);
const ITEM_A: ItemId = ItemId::from_bytes([61; 16]);

fn entry(seq: u64, session: SessionId, state: &WireAttention) -> AttentionEntryW {
    AttentionEntryW {
        seq,
        session_id: session,
        project_id: PROJECT,
        at_ms: UnixMillis(1),
        state: state.to_open().unwrap(),
        resolved: None,
    }
}

fn awaiting() -> WireAttention {
    WireAttention::AwaitingApproval {
        approval_id: APPROVAL,
        count: 1,
        tool: String::from("run_command"),
        args_preview: String::from("cargo test"),
    }
}

fn finished() -> WireAttention {
    WireAttention::TurnFinished { turn_id: TURN_A }
}

fn snapshot(entries: Vec<AttentionEntryW>, cursor: u64) -> ServerBody {
    ServerBody::AttentionSnapshotPage(AttentionSnapshotPage {
        page: Page::Last,
        entries,
        cursor: AttentionCursor { seq: cursor },
    })
}

fn changes(entries: Vec<AttentionEntryW>) -> ServerBody {
    ServerBody::AttentionChanges(AttentionChanges { entries })
}

fn notifications(effects: &[Effect]) -> Vec<&Notification> {
    events(effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Notify(notification) => Some(notification),
            _ => None,
        })
        .collect()
}

/// The `(corr, sub, from)` of the attention subscribe among `effects`.
fn attention_subscribe(effects: &[Effect]) -> Option<(Corr, SubId, Option<AttentionCursor>)> {
    sends(effects)
        .into_iter()
        .find_map(|frame| match &frame.body {
            ClientBody::SubscribeAttention(body) => {
                Some((frame.parts.corr, frame.parts.sub, body.from))
            }
            _ => None,
        })
}

/// Answers the subscribe and returns its sub.
fn registered(
    harness: &mut Harness,
    effects: &[Effect],
    head: u64,
) -> (SubId, Option<AttentionCursor>) {
    let (corr, sub, from) = attention_subscribe(effects).expect("attention subscribe sent");
    harness.reply(
        corr,
        ServerBody::Subscribed(Subscribed {
            head: SubHead::Attention { head_seq: head },
        }),
    );
    (sub, from)
}

fn following() -> (Harness, SubId) {
    let mut harness = Harness::ready();
    let (_, effects) = harness.intent(Intent::SubscribeAttention(master()));
    let (sub, from) = registered(&mut harness, &effects, 0);
    assert_eq!(from, None, "the first subscription asks for a snapshot");
    (harness, sub)
}

fn reconnect(harness: &mut Harness) -> Vec<Effect> {
    harness.transport(TransportEvent::Closed);
    harness.advance(Duration::from_secs(60));
    harness.connect_ready()
}

#[test]
fn first_snapshot_notifies_pending_approvals_but_not_old_outcomes() {
    let (mut harness, sub) = following();
    let effects = harness.push(
        sub,
        snapshot(
            vec![
                entry(4, SESSION, &awaiting()),
                entry(5, OTHER_SESSION, &finished()),
            ],
            5,
        ),
    );
    assert!(events(&effects).iter().any(|event| matches!(
        event,
        ClientEvent::Attention {
            change: AttentionChange::Replaced,
            ..
        }
    )));
    assert_eq!(
        notifications(&effects),
        [&Notification {
            session: Q::new(master(), SESSION),
            project: PROJECT,
            kind: NotifyKind::AwaitingApproval {
                approval: APPROVAL,
                count: 1,
                tool: String::from("run_command"),
            },
        }]
    );
    harness.push(sub, ServerBody::Live(Live { next: 6 }));
    let view = harness.state.attention(master()).unwrap();
    assert!(view.loaded && view.followed);
    assert_eq!(view.entries.len(), 2);
    assert_eq!(view.entries[0].seq, 5, "newest first");
    assert_eq!(view.awaiting_approval().count(), 1);
}

#[test]
fn each_transition_notifies_once() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(Vec::new(), 0));
    let failed = WireAttention::TurnFailed {
        turn_id: TURN_A,
        class: WireClass::new(3),
    };
    let interrupted = WireAttention::Interrupted {
        item_id: ITEM_A,
        effects: WireEffects::new(2),
    };
    let effects = harness.push(
        sub,
        changes(vec![
            entry(1, SESSION, &awaiting()),
            entry(2, OTHER_SESSION, &failed),
            entry(3, OTHER_SESSION, &interrupted),
        ]),
    );
    let kinds: Vec<_> = notifications(&effects)
        .into_iter()
        .map(|n| n.kind.clone())
        .collect();
    assert_eq!(
        kinds,
        [
            NotifyKind::AwaitingApproval {
                approval: APPROVAL,
                count: 1,
                tool: String::from("run_command")
            },
            NotifyKind::TurnFailed {
                turn: TURN_A,
                class: FailureClass::ProviderUnavailable
            },
            NotifyKind::Interrupted {
                item: ITEM_A,
                effects: Effects::Possible
            },
        ]
    );
    // The same item reported again at a later seq does not fire twice.
    let again = harness.push(sub, changes(vec![entry(4, SESSION, &awaiting())]));
    assert!(notifications(&again).is_empty());
}

#[test]
fn resolution_transition_carries_resolved_and_clears_the_entry() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(vec![entry(1, SESSION, &awaiting())], 1));
    let mut resolved = entry(2, SESSION, &WireAttention::None);
    resolved.resolved = Some(ResolvedApprovalW {
        approval_id: APPROVAL,
        outcome: WireState::APPROVED,
        by: Some(WireActor::Device(DEVICE_B)),
    });
    let effects = harness.push(sub, changes(vec![resolved]));
    let found: Vec<_> = events(&effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Attention {
                change: AttentionChange::Entry(entry),
                ..
            } => Some(entry),
            _ => None,
        })
        .collect();
    let [transition] = found.as_slice() else {
        panic!("one transition, got {found:?}");
    };
    assert_eq!(transition.state, AttentionState::None);
    let resolved = transition.resolved.unwrap();
    assert_eq!(resolved.approval, APPROVAL);
    assert_eq!(resolved.state, ApprovalState::Approved);
    assert_eq!(resolved.by, Some(Actor::Device(DEVICE_B)));
    assert!(notifications(&effects).is_empty());
    assert!(
        harness
            .state
            .attention(master())
            .unwrap()
            .entries
            .is_empty()
    );
}

#[test]
fn reconnect_resumes_from_the_cursor_and_replay_does_not_renotify() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(Vec::new(), 0));
    let first = harness.push(
        sub,
        changes(vec![
            entry(1, SESSION, &awaiting()),
            entry(2, OTHER_SESSION, &finished()),
        ]),
    );
    assert_eq!(notifications(&first).len(), 2);

    let effects = reconnect(&mut harness);
    let (sub, from) = registered(&mut harness, &effects, 2);
    assert_eq!(from, Some(AttentionCursor { seq: 2 }));
    // A master replaying from an older point is skipped by cursor.
    let replay = harness.push(
        sub,
        changes(vec![
            entry(1, SESSION, &awaiting()),
            entry(2, OTHER_SESSION, &finished()),
        ]),
    );
    assert!(notifications(&replay).is_empty());
    assert!(
        !events(&replay)
            .iter()
            .any(|event| matches!(event, ClientEvent::Attention { .. }))
    );
    // A resync snapshot of already-notified items stays quiet too.
    let reset = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::RESYNC_REQUIRED,
            resume_from: 0,
        }),
    );
    let (sub, from) = registered(&mut harness, &reset, 2);
    assert_eq!(from, None, "resync asks for a snapshot");
    let snap = harness.push(
        sub,
        snapshot(
            vec![
                entry(1, SESSION, &awaiting()),
                entry(2, OTHER_SESSION, &finished()),
            ],
            2,
        ),
    );
    assert!(notifications(&snap).is_empty());
    // Something new after the resync still fires.
    let later = harness.push(
        sub,
        changes(vec![entry(
            3,
            OTHER_SESSION,
            &WireAttention::TurnFinished {
                turn_id: TurnId::from_bytes([62; 16]),
            },
        )]),
    );
    assert_eq!(notifications(&later).len(), 1);
}

#[test]
fn resync_snapshot_announces_outcomes_missed_while_disconnected() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(Vec::new(), 0));
    let reset = harness.push(
        sub,
        ServerBody::SubscriptionReset(SubscriptionReset {
            reason: ResetReason::RESYNC_REQUIRED,
            resume_from: 0,
        }),
    );
    let (sub, _) = registered(&mut harness, &reset, 1);
    let snap = harness.push(sub, snapshot(vec![entry(1, OTHER_SESSION, &finished())], 1));
    assert!(matches!(
        notifications(&snap).as_slice(),
        [Notification { kind: NotifyKind::TurnFinished { turn }, .. }] if *turn == TURN_A
    ));
}

#[test]
fn unknown_attention_state_is_kept_without_notifying() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(Vec::new(), 0));
    let mut unknown = entry(1, SESSION, &WireAttention::None);
    unknown.state = OpenEnum {
        tag: 99,
        body: WireBytes::new(vec![1, 2]),
    };
    let effects = harness.push(sub, changes(vec![unknown]));
    assert!(notifications(&effects).is_empty());
    assert!(!disconnected(&effects));
    let view = harness.state.attention(master()).unwrap();
    assert_eq!(view.entries[0].state, AttentionState::Unknown(99));
}

#[test]
fn malformed_known_attention_state_drops_the_connection_to_resync() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(Vec::new(), 0));
    let mut broken = entry(1, SESSION, &WireAttention::None);
    broken.state = OpenEnum {
        tag: 1,
        body: WireBytes::new(vec![0xff]),
    };
    let effects = harness.push(sub, changes(vec![broken]));
    assert!(disconnected(&effects));
    assert!(notifications(&effects).is_empty());
}

#[test]
fn subscribing_twice_keeps_one_subscription_and_unsubscribe_stops_following() {
    let (mut harness, _) = following();
    let (_, again) = harness.intent(Intent::SubscribeAttention(master()));
    assert!(attention_subscribe(&again).is_none());
    let (_, effects) = harness.intent(Intent::UnsubscribeAttention(master()));
    assert!(
        sends(&effects)
            .iter()
            .any(|frame| matches!(frame.body, ClientBody::Unsubscribe(_)))
    );
    assert!(!harness.state.attention(master()).unwrap().followed);
    let effects = reconnect(&mut harness);
    assert!(attention_subscribe(&effects).is_none());
}

/// `count` approvals wait, `oldest` first.
fn waiting(oldest: u8, count: u32) -> WireAttention {
    WireAttention::AwaitingApproval {
        approval_id: id_base::ApprovalId::from_bytes([oldest; 16]),
        count,
        tool: "write".to_owned(),
        args_preview: "file".to_owned(),
    }
}

#[test]
fn approvals_notify_once_per_episode_however_the_count_changes() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(vec![], 0));
    let mut seq = 0;
    let mut step = |harness: &mut Harness, state: &WireAttention| {
        seq += 1;
        let effects = harness.push(sub, changes(vec![entry(seq, SESSION, state)]));
        notifications(&effects).len()
    };
    assert_eq!(step(&mut harness, &waiting(82, 1)), 1, "an episode starts");
    assert_eq!(step(&mut harness, &waiting(82, 3)), 0, "more calls wait");
    assert!(matches!(
        harness.state.attention(master()).unwrap().entries[0].state,
        AttentionState::AwaitingApproval { count: 3, .. }
    ));
    assert_eq!(
        step(&mut harness, &waiting(82, 2)),
        0,
        "a later one resolved"
    );
    assert_eq!(
        step(&mut harness, &waiting(83, 1)),
        0,
        "the oldest resolved"
    );
    assert_eq!(step(&mut harness, &WireAttention::None), 0, "all resolved");
    assert_eq!(step(&mut harness, &waiting(84, 2)), 1, "a new episode");
}

#[test]
fn a_reconnect_during_an_episode_does_not_notify_again() {
    let (mut harness, sub) = following();
    harness.push(sub, snapshot(vec![], 0));
    harness.push(sub, changes(vec![entry(1, SESSION, &waiting(82, 1))]));
    let effects = reconnect(&mut harness);
    let (_, sub, _) = attention_subscribe(&effects).unwrap();
    let effects = harness.push(sub, snapshot(vec![entry(5, SESSION, &waiting(83, 2))], 5));
    assert!(notifications(&effects).is_empty());
}

fn plan_ready(turn: TurnId) -> WireAttention {
    WireAttention::PlanReady {
        plan_id: PlanId::from_bytes([63; 16]),
        turn_id: Some(turn),
        title: String::from("Add retry"),
    }
}

#[test]
fn a_waiting_plan_is_announced_at_once_and_again_after_a_later_turn() {
    let (mut harness, sub) = following();
    let first = harness.push(
        sub,
        snapshot(vec![entry(1, SESSION, &plan_ready(TURN_A))], 1),
    );
    assert!(matches!(
        notifications(&first).as_slice(),
        [Notification { kind: NotifyKind::PlanReady { title, .. }, .. }] if title == "Add retry"
    ));
    let same = harness.push(sub, changes(vec![entry(2, SESSION, &plan_ready(TURN_A))]));
    assert!(notifications(&same).is_empty());
    let later = plan_ready(TurnId::from_bytes([62; 16]));
    let again = harness.push(sub, changes(vec![entry(3, SESSION, &later)]));
    assert_eq!(notifications(&again).len(), 1);
    let state = |harness: &Harness| {
        let view = harness.state.attention(master()).unwrap();
        hn_code_client_state::view::AttentionSummary::of(&view).plan_ready
    };
    assert_eq!(state(&harness), 1);
    let gone = harness.push(sub, changes(vec![entry(4, SESSION, &WireAttention::None)]));
    assert!(notifications(&gone).is_empty());
    assert_eq!(state(&harness), 0);
}

fn awaiting_choice(choice: u8) -> WireAttention {
    WireAttention::AwaitingChoice {
        choice_id: SummaryChoiceId::from_bytes([choice; 16]),
        old_model: String::from("large"),
        new_model: String::from("small"),
    }
}

#[test]
fn a_question_is_announced_at_once_and_only_once() {
    let (mut harness, sub) = following();
    let first = harness.push(
        sub,
        snapshot(vec![entry(1, SESSION, &awaiting_choice(64))], 1),
    );
    assert!(matches!(
        notifications(&first).as_slice(),
        [Notification { kind: NotifyKind::AwaitingChoice { new_model, .. }, .. }]
            if new_model == "small"
    ));
    let mut later =
        |seq, state: &WireAttention| harness.push(sub, changes(vec![entry(seq, SESSION, state)]));
    let same = later(2, &awaiting_choice(64));
    assert!(notifications(&same).is_empty());
    let next = later(3, &awaiting_choice(65));
    assert_eq!(notifications(&next).len(), 1);
    let gone = later(4, &WireAttention::None);
    assert!(notifications(&gone).is_empty());
}
