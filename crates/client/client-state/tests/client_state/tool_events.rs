//! Tool, approval and workspace records plus their live frames.

use event_records::{
    ApprovalOutcome, ApprovalRequested, ApprovalResolved, ArgsContent, BlobRef, BoundedVec,
    DiffFile, DiffSummary, EffectSet, Effects, EventBody, ExtList, FileChange, MediaType,
    PolicyDecision, ToolCallCompleted, ToolCallRequested, ToolCallStarted, ToolStatus,
    re_exports::BlobDigest,
};
use hn_code_client_state::Effect;
use id_base::{ApprovalId, AttemptId, DeviceId, ToolCallId};
use protocol::{
    DeltaGap, GapTarget, OutputStream, ServerBody, SessionEvents, SubId, ToolOutputDelta,
    WireBytes, WireEvent,
};

use crate::common::{Chain, Harness, SESSION, TURN, master, turn_started, user_message};

pub(crate) const CALL: ToolCallId = ToolCallId::from_bytes([40; 16]);
pub(crate) const OTHER_CALL: ToolCallId = ToolCallId::from_bytes([42; 16]);
pub(crate) const APPROVAL: ApprovalId = ApprovalId::from_bytes([41; 16]);
/// This client's device, as `Harness` pairs it.
pub(crate) const DEVICE_A: DeviceId = DeviceId::from_bytes([9; 32]);
/// Another client of the same master.
pub(crate) const DEVICE_B: DeviceId = DeviceId::from_bytes([10; 32]);

pub(crate) fn blob(byte: u8) -> BlobRef {
    BlobRef {
        digest: BlobDigest::from_bytes([byte; 32]),
        size: 10,
        media_type: MediaType::new("text/plain").unwrap(),
    }
}

/// One modified file.
fn diff() -> DiffSummary {
    DiffSummary {
        blob: blob(6),
        files: BoundedVec::new(vec![DiffFile {
            path: "src/lib.rs".try_into().unwrap(),
            change: FileChange::Modified,
            insertions: 2,
            deletions: 1,
        }])
        .unwrap(),
        files_total: 1,
        insertions: 2,
        deletions: 1,
    }
}

/// `run_command` writing and running; effect bits for write and run.
pub(crate) fn requested(call: ToolCallId, decision: PolicyDecision) -> EventBody {
    ToolCallRequested {
        turn_id: TURN,
        tool_call_id: call,
        round: 1,
        origin: event_records::ToolOrigin::Model {
            ordinal: 0,
            provider_call_id: "call_1".try_into().unwrap(),
        },
        subject: event_records::ToolSubject::Refusal,
        args_digest: BlobDigest::of(br#"{"command":"cargo test"}"#),
        args_size: br#"{"command":"cargo test"}"#.len() as u64,
        environment: None,
        tool_name: "run_command".try_into().unwrap(),
        effects: EffectSet::from_bits(0b110),
        args: ArgsContent::Inline(r#"{"command":"cargo test"}"#.try_into().unwrap()),
        decision,
        matched_rule: None,
        ext: ExtList::empty(),
    }
    .into()
}

pub(crate) fn started(call: ToolCallId) -> EventBody {
    ToolCallStarted {
        turn_id: TURN,
        tool_call_id: call,
        attempt_id: AttemptId::from_bytes([43; 16]),
        deadline_ms: 60_000,
        deadline_class: event_records::ToolDeadline::Native,
        ext: ExtList::empty(),
        environment: None,
    }
    .into()
}

pub(crate) fn completed(call: ToolCallId, status: ToolStatus) -> EventBody {
    ToolCallCompleted {
        turn_id: TURN,
        tool_call_id: call,
        partial_effects: Effects::None,
        child_digest: None,
        capture: None,
        result: None,
        store_manifest: None,
        seen_files: event_records::SeenFilesUpdate::Unchanged,
        status,
        exit_code: Some(0),
        summary: "2 tests passed".try_into().unwrap(),
        output: Some(blob(5)),
        output_preview: "running 2 tests".try_into().unwrap(),
        output_truncated: true,
        diff: Some(diff()),
        duration_ms: Some(12),
        ext: ExtList::empty(),
        environment: None,
    }
    .into()
}

/// A completion without blobs, so its encoded body stays short for patching.
pub(crate) fn small_completed(call: ToolCallId, status: ToolStatus) -> EventBody {
    ToolCallCompleted {
        turn_id: TURN,
        tool_call_id: call,
        partial_effects: Effects::None,
        child_digest: None,
        capture: None,
        result: None,
        store_manifest: None,
        seen_files: event_records::SeenFilesUpdate::Unchanged,
        status,
        exit_code: None,
        summary: "s".try_into().unwrap(),
        output: None,
        output_preview: "p".try_into().unwrap(),
        output_truncated: false,
        diff: None,
        duration_ms: None,
        ext: ExtList::empty(),
        environment: None,
    }
    .into()
}

pub(crate) fn approval_requested(approval: ApprovalId, call: ToolCallId) -> EventBody {
    ApprovalRequested {
        approval_id: approval,
        turn_id: TURN,
        tool_call_id: call,
        tool_name: "run_command".try_into().unwrap(),
        effects: EffectSet::from_bits(0b100),
        args_preview: "cargo test".try_into().unwrap(),
        args: None,
        proposed_diff: Some(diff()),
        timeout_at: None,
        args_digest: BlobDigest::of(br#"{"command":"cargo test"}"#),
        args_size: br#"{"command":"cargo test"}"#.len() as u64,
        environment: None,
        remember_scopes: BoundedVec::empty(),
        ext: ExtList::empty(),
    }
    .into()
}

pub(crate) fn approval_resolved(
    approval: ApprovalId,
    call: ToolCallId,
    outcome: ApprovalOutcome,
) -> EventBody {
    ApprovalResolved {
        approval_id: approval,
        turn_id: TURN,
        tool_call_id: call,
        outcome,
        reason: None,
        remember_rule_id: None,
        ext: ExtList::empty(),
    }
    .into()
}

pub(crate) fn feed(harness: &mut Harness, sub: SubId, events: Vec<WireEvent>) -> Vec<Effect> {
    harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }))
}

/// An opened session with a running turn; returns its sub and chain.
pub(crate) fn running_turn() -> (Harness, SubId, Chain) {
    let mut harness = Harness::ready();
    let sub = harness.open_session();
    let mut chain = Chain::new(SESSION);
    let events = vec![
        chain.genesis(master()),
        chain.event(turn_started(TURN, None, None)),
        chain.event(user_message(TURN, "run the tests")),
    ];
    feed(&mut harness, sub, events);
    (harness, sub, chain)
}

/// A running turn with `CALL` started and streaming.
pub(crate) fn running_call() -> (Harness, SubId, Chain) {
    let (mut harness, sub, mut chain) = running_turn();
    let events = vec![
        chain.event(requested(CALL, PolicyDecision::AutoAllowed)),
        chain.event(started(CALL)),
    ];
    feed(&mut harness, sub, events);
    (harness, sub, chain)
}

pub(crate) fn output(
    call: ToolCallId,
    stream: OutputStream,
    offset: u64,
    data: &[u8],
) -> ServerBody {
    ServerBody::ToolOutputDelta(ToolOutputDelta {
        tool_call_id: call,
        stream,
        offset,
        data: WireBytes::new(data.to_vec()),
    })
}

pub(crate) fn output_gap(call: ToolCallId) -> ServerBody {
    ServerBody::DeltaGap(DeltaGap {
        target: GapTarget::ToolOutput(call),
    })
}
