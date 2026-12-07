//! Tool-argument deltas: requested only when granted, passed on once, gaps
//! marked, and dropped once the call is requested.

use event_records::PolicyDecision;
use hn_code_client_state::TransportEvent;
use hn_code_client_state::view::{DeltaPreference, FollowMode, Intent, SessionChange};
use protocol::{Capability, ClientBody, DeltaGap, DeltaMode, GapTarget, ServerBody, ToolArgsDelta};

use crate::common::{
    Harness, MASTER_KEY, paired_device, qsession, sends, session_changes, welcome,
};
use crate::tool_events::{CALL, feed, requested, running_turn};

fn args(seq: u32, json: &str) -> ServerBody {
    ServerBody::ToolArgsDelta(ToolArgsDelta {
        tool_call_id: CALL,
        delta_seq: seq,
        json_text: json.to_owned(),
    })
}

fn subscribed_mode(harness: &mut Harness) -> DeltaMode {
    let (_, effects) = harness.intent(Intent::OpenSession {
        session: qsession(),
        deltas: DeltaPreference::OnWithToolArgs,
        follow: FollowMode::Live,
    });
    sends(&effects)
        .iter()
        .find_map(|frame| match &frame.body {
            ClientBody::SubscribeSession(body) => Some(body.deltas),
            _ => None,
        })
        .expect("a session subscribe was sent")
}

#[test]
fn tool_args_are_requested_only_when_the_master_grants_them() {
    let mut plain = Harness::ready();
    assert_eq!(subscribed_mode(&mut plain), DeltaMode::On);

    let mut granted = Harness::new();
    granted.add_master(None);
    granted.transport(TransportEvent::Connected);
    granted.handshake(MASTER_KEY);
    let ServerBody::Welcome(mut hello) = welcome(Some(paired_device())) else {
        panic!("welcome body");
    };
    hello
        .capabilities
        .push(Capability::new(Capability::TOOL_ARGS_DELTAS));
    granted.notice(ServerBody::Welcome(hello));
    assert_eq!(subscribed_mode(&mut granted), DeltaMode::OnWithToolArgs);
}

#[test]
fn tool_args_pass_on_once_with_skipped_sequences_marked_as_gaps() {
    let (mut harness, sub, _) = running_turn();
    let first = harness.push(sub, args(1, r#"{"comm"#));
    assert_eq!(
        session_changes(&first),
        [&SessionChange::ToolArgs {
            call: CALL,
            gap: false,
            json: String::from(r#"{"comm"#),
        }]
    );
    assert!(session_changes(&harness.push(sub, args(1, r#"{"comm"#))).is_empty());
    let skipped = harness.push(sub, args(3, r#"test"}"#));
    assert_eq!(
        session_changes(&skipped),
        [&SessionChange::ToolArgs {
            call: CALL,
            gap: true,
            json: String::from(r#"test"}"#),
        }]
    );
    let gap = harness.push(
        sub,
        ServerBody::DeltaGap(DeltaGap {
            target: GapTarget::ToolArgs(CALL),
        }),
    );
    assert_eq!(
        session_changes(&gap),
        [&SessionChange::ToolArgsGap { call: CALL }]
    );
}

#[test]
fn tool_args_after_the_call_is_requested_are_dropped() {
    let (mut harness, sub, mut chain) = running_turn();
    harness.push(sub, args(1, "{"));
    let event = chain.event(requested(CALL, PolicyDecision::AutoAllowed));
    feed(&mut harness, sub, vec![event]);
    assert!(session_changes(&harness.push(sub, args(2, "}"))).is_empty());
}
