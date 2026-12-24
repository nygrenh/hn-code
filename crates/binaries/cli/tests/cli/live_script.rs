//! A session with a running tool call and workspace action; a delta
//! subscription also gets live output and argument deltas after `Live`.

use client_state::re_exports::{AttemptId, BlobDigest, ItemId, MessageId, ToolCallId};
use event_records::{
    ArgsContent, AutoHold, Content, EffectSet, EventBody, ExtList, Mode as RecordMode,
    PolicyDecision, SessionCreated, ToolCallRequested, ToolCallStarted, ToolDeadline, ToolOrigin,
    ToolSubject, TurnOrigin, TurnStarted, UserMessage, WorkspaceActionStarted,
};
use protocol::{
    Corr, DeltaGap, DeltaMode, GapTarget, Live, OutputStream, ServerBody, SessionEvents,
    SessionStatus, SubHead, SubId, SubscribeSession, Subscribed, ToolArgsDelta, ToolOutputDelta,
    WireBytes,
};

use crate::fake::Reply;
use crate::script::{ITEM, PROJECT, TURN, link_chain};

/// The running tool call.
pub(crate) const CALL: ToolCallId = ToolCallId::from_bytes([50; 16]);
/// A call whose arguments are still streaming.
pub(crate) const ARGS_CALL: ToolCallId = ToolCallId::from_bytes([51; 16]);
/// The running workspace action.
pub(crate) const ACTION: ItemId = ItemId::from_bytes([52; 16]);

const ARGS: &str = r#"{"command":"cargo test"}"#;

fn bodies(master: client_state::re_exports::MasterId) -> Vec<EventBody> {
    vec![
        SessionCreated {
            master_id: master,
            project_id: PROJECT,
            mode: RecordMode::Agent,
            default_profile_id: None,
            ext: ExtList::empty(),
        }
        .into(),
        TurnStarted {
            turn_id: TURN,
            item_id: ITEM,
            parent_turn_id: None,
            supersedes_turn_id: None,
            origin: TurnOrigin::New,
            retry_of_item: None,
            profile_id: None,
            provider_kind: "openai".try_into().unwrap(),
            model: "gpt".try_into().unwrap(),
            mode: RecordMode::Agent,
            context_root_id: None,
            auto_hold: AutoHold::None,
            plan_id: None,
            ext: ExtList::empty(),
        }
        .into(),
        UserMessage {
            turn_id: TURN,
            message_id: MessageId::from_bytes([23; 16]),
            content: Content::Inline("run the tests".try_into().unwrap()),
            attachments: event_records::BoundedVec::default(),
            ext: ExtList::empty(),
        }
        .into(),
        ToolCallRequested {
            turn_id: TURN,
            tool_call_id: CALL,
            round: 1,
            origin: ToolOrigin::Model {
                provider_call_id: "call_1".try_into().unwrap(),
                ordinal: 0,
            },
            subject: ToolSubject::Other("cargo test".try_into().unwrap()),
            args_digest: BlobDigest::of(ARGS.as_bytes()),
            args_size: ARGS.len() as u64,
            environment: None,
            tool_name: "run_command".try_into().unwrap(),
            effects: EffectSet::from_bits(0b100),
            args: ArgsContent::Inline(ARGS.try_into().unwrap()),
            decision: PolicyDecision::AutoAllowed,
            matched_rule: None,
            ext: ExtList::empty(),
        }
        .into(),
        ToolCallStarted {
            turn_id: TURN,
            tool_call_id: CALL,
            attempt_id: AttemptId::from_bytes([53; 16]),
            deadline_ms: 60_000,
            deadline_class: ToolDeadline::Native,
            ext: ExtList::empty(),
            environment: None,
        }
        .into(),
        WorkspaceActionStarted {
            item_id: ACTION,
            attempt_id: AttemptId::from_bytes([54; 16]),
            summary: "cargo build".try_into().unwrap(),
            ext: ExtList::empty(),
        }
        .into(),
    ]
}

fn output(call: ToolCallId, offset: u64, data: &[u8]) -> ServerBody {
    ServerBody::ToolOutputDelta(ToolOutputDelta {
        tool_call_id: call,
        stream: OutputStream::STDOUT,
        offset,
        data: WireBytes::new(data.to_vec()),
    })
}

fn args(seq: u32, json: &str) -> ServerBody {
    ServerBody::ToolArgsDelta(ToolArgsDelta {
        tool_call_id: ARGS_CALL,
        delta_seq: seq,
        json_text: json.to_owned(),
    })
}

/// The live frames, in push order: "é" split across two deltas, a gap past
/// offset 100, a dropped-output notice, workspace output and argument text.
fn pushes() -> Vec<ServerBody> {
    let action = ToolCallId::from_bytes(ACTION.into_bytes());
    vec![
        output(CALL, 0, b"h\xc3"),
        output(CALL, 2, b"\xa9llo"),
        output(CALL, 100, b"tail"),
        ServerBody::DeltaGap(DeltaGap {
            target: GapTarget::ToolOutput(CALL),
        }),
        output(action, 0, b"building"),
        args(1, r#"{"pa"#),
        args(3, r#"th"}"#),
        ServerBody::DeltaGap(DeltaGap {
            target: GapTarget::ToolArgs(ARGS_CALL),
        }),
    ]
}

pub(crate) fn subscribe(
    master: client_state::re_exports::MasterId,
    corr: Corr,
    sub: SubId,
    subscribe: &SubscribeSession,
) -> Vec<Reply> {
    let mut events = link_chain(bodies(master));
    let head = events.last().map_or(0, |event| event.seq);
    // A client warm-started from its cache resumes after its last event.
    events.retain(|event| event.seq > subscribe.from.after_seq);
    let mut replies = vec![(
        corr,
        SubId(0),
        ServerBody::Subscribed(Subscribed {
            head: SubHead::Session {
                head_seq: head,
                head_hash: None,
                status: SessionStatus::RUNNING,
            },
        }),
    )];
    if !events.is_empty() {
        replies.push((
            Corr(0),
            sub,
            ServerBody::SessionEvents(SessionEvents { events }),
        ));
    }
    replies.push((Corr(0), sub, ServerBody::Live(Live { next: head + 1 })));
    if subscribe.deltas == DeltaMode::OnWithToolArgs {
        replies.extend(pushes().into_iter().map(|body| (Corr(0), sub, body)));
    }
    replies
}
