//! Typed tool rows: lifecycle, lossy output deltas, gaps and forward compatibility.

use std::time::Duration;

use event_records::{Ext, ExtList, PolicyDecision as RecordDecision, ToolStatus as RecordStatus};
use hn_code_client_state::view::{
    ClientEvent, ContentView, Effects, LiveOutput, OutputSource, OutputStream, PolicyDecision,
    ProjectionState, ProtocolViolation, SessionChange, StreamState, ToolCallState, ToolCallView,
    ToolEffect, ToolStatus, TranscriptEntry,
};
use hn_code_client_state::{Effect, TransportEvent};
use protocol::{ClientBody, Live, OutputStream as WireStream, ServerBody, SubHead, Subscribed};

use crate::common::{Harness, TURN, events, sends, session_changes};
use crate::tool_events::{
    CALL, OTHER_CALL, completed, feed, output, output_gap, requested, running_call, running_turn,
    small_completed, started,
};

fn call(harness: &Harness) -> ToolCallView {
    let view = harness.session_view();
    let (_, call) = view.tool_call(CALL).expect("the call is projected");
    call.clone()
}

fn live(harness: &Harness) -> LiveOutput {
    match call(harness).state {
        ToolCallState::Running { output, .. } => output,
        other => panic!("running call, got {other:?}"),
    }
}

fn stdout(offset: u64, data: &[u8]) -> ServerBody {
    output(CALL, WireStream::STDOUT, offset, data)
}

fn violations(effects: &[Effect]) -> Vec<&ProtocolViolation> {
    events(effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Protocol { violation, .. } => Some(violation),
            _ => None,
        })
        .collect()
}

#[test]
fn tool_call_moves_from_requested_through_started_to_completed_with_its_result() {
    let (mut harness, sub, mut chain) = running_turn();
    let event = chain.event(requested(CALL, RecordDecision::RuleAllowed));
    let effects = feed(&mut harness, sub, vec![event]);
    assert!(
        session_changes(&effects).contains(&&SessionChange::ToolRequested {
            turn: TURN,
            call: CALL
        })
    );
    let requested = call(&harness);
    assert_eq!(requested.tool, "run_command");
    assert_eq!(requested.decision, PolicyDecision::RuleAllowed);
    assert_eq!(
        requested.effects,
        [ToolEffect::WriteWorkspace, ToolEffect::RunProcess]
    );
    assert_eq!(
        requested.args,
        ContentView::Inline(String::from(r#"{"command":"cargo test"}"#))
    );
    assert_eq!(requested.state, ToolCallState::Requested);

    let effects = feed(&mut harness, sub, vec![chain.event(started(CALL))]);
    assert!(
        session_changes(&effects).contains(&&SessionChange::ToolStarted {
            turn: TURN,
            call: CALL
        })
    );
    assert!(matches!(
        call(&harness).state,
        ToolCallState::Running {
            deadline_ms: 60_000,
            ..
        }
    ));

    let effects = feed(
        &mut harness,
        sub,
        vec![chain.event(completed(CALL, RecordStatus::Ok))],
    );
    assert!(
        session_changes(&effects).contains(&&SessionChange::ToolCompleted {
            turn: TURN,
            call: CALL,
            status: ToolStatus::Ok,
        })
    );
    let ToolCallState::Completed(result) = call(&harness).state else {
        panic!("completed call");
    };
    assert_eq!(result.status, ToolStatus::Ok);
    assert_eq!(result.exit_code, Some(0));
    assert_eq!(result.summary, "2 tests passed");
    assert_eq!(result.output_preview, "running 2 tests");
    assert!(result.truncated);
    assert_eq!(result.output.unwrap().size, 10);
    let diff = result.diff.unwrap();
    assert_eq!(
        (diff.files_total, diff.insertions, diff.deletions),
        (1, 2, 1)
    );
    assert_eq!(diff.files[0].path, "src/lib.rs");
    assert_eq!(result.duration_ms, Some(12));
    assert_eq!(result.partial_effects, Effects::None);
    // The row sits after the user message, in commit order.
    let view = harness.session_view();
    let turn = view.turn(TURN).unwrap();
    assert!(matches!(turn.entries[1], TranscriptEntry::Tool(_)));
}

#[test]
fn a_started_call_that_failed_reports_possible_partial_effects() {
    let (mut harness, sub, mut chain) = running_call();
    let mut body = completed(CALL, RecordStatus::Error);
    if let event_records::EventBody::ToolCallCompleted(completed) = &mut body {
        completed.partial_effects = event_records::Effects::Possible;
    }
    feed(&mut harness, sub, vec![chain.event(body)]);
    let ToolCallState::Completed(result) = call(&harness).state else {
        panic!("completed call");
    };
    assert_eq!(result.status, ToolStatus::Error);
    assert_eq!(result.partial_effects, Effects::Possible);
}

#[test]
fn not_permitted_call_completes_without_ever_starting() {
    let (mut harness, sub, mut chain) = running_turn();
    let events = vec![
        chain.event(requested(CALL, RecordDecision::NotPermitted)),
        chain.event(completed(CALL, RecordStatus::NotPermitted)),
    ];
    let effects = feed(&mut harness, sub, events);
    assert!(
        !session_changes(&effects)
            .iter()
            .any(|change| matches!(change, SessionChange::ToolStarted { .. }))
    );
    let row = call(&harness);
    assert_eq!(row.decision, PolicyDecision::NotPermitted);
    let ToolCallState::Completed(result) = row.state else {
        panic!("completed call");
    };
    assert_eq!(result.status, ToolStatus::NotPermitted);
    assert_eq!(result.partial_effects, Effects::None, "never started");
}

#[test]
fn output_deltas_append_by_offset_and_skip_duplicates_and_overlaps() {
    let (mut harness, sub, _) = running_call();
    let effects = harness.push(sub, stdout(0, b"abc"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::Output { source: OutputSource::Tool { call: CALL, .. }, stream: OutputStream::Stdout, restarted: false, offset: 0, data }] if data == b"abc"
    ));
    harness.push(sub, stdout(3, b"def"));
    // A repeat adds nothing; an overlap adds only its new suffix.
    let repeat = harness.push(sub, stdout(0, b"abc"));
    assert!(session_changes(&repeat).is_empty());
    let effects = harness.push(sub, stdout(4, b"efgh"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::Output { restarted: false, offset: 6, data, .. }] if data == b"gh"
    ));
    let out = live(&harness);
    assert_eq!(out.stdout.data, b"abcdefgh");
    assert_eq!((out.stdout.start, out.stdout.end), (0, 8));
    assert!(!out.lossy);
    assert_eq!(out.stream, StreamState::Live);
}

#[test]
fn forward_jump_restarts_the_tail_and_a_late_delta_behind_it_is_ignored() {
    let (mut harness, sub, _) = running_call();
    harness.push(sub, stdout(0, b"ab"));
    let effects = harness.push(sub, stdout(10, b"xyz"));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::Output { restarted: true, offset: 10, data, .. }] if data == b"xyz"
    ));
    // Arrives out of order, wholly behind the tail.
    let late = harness.push(sub, stdout(2, b"cde"));
    assert!(session_changes(&late).is_empty());
    let out = live(&harness);
    assert_eq!(out.stdout.data, b"xyz");
    assert_eq!((out.stdout.start, out.stdout.end), (10, 13));
    assert!(out.lossy);
}

#[test]
fn delta_gap_freezes_the_output_until_the_next_delta_resynchronises_it() {
    let (mut harness, sub, _) = running_call();
    harness.push(sub, stdout(0, b"seen"));
    let effects = harness.push(sub, output_gap(CALL));
    assert!(matches!(
        session_changes(&effects).as_slice(),
        [SessionChange::OutputGap {
            source: OutputSource::Tool { call: CALL, .. }
        }]
    ));
    let frozen = live(&harness);
    assert_eq!(frozen.stream, StreamState::Frozen);
    assert!(frozen.lossy);
    assert_eq!(frozen.stdout.data, b"seen");
    // The master's spool tail arrives as a delta past the hole.
    harness.push(sub, stdout(100, b"tail"));
    let out = live(&harness);
    assert_eq!(out.stream, StreamState::Live);
    assert_eq!(out.stdout.data, b"tail");
    assert_eq!(out.stdout.start, 100);
}

#[test]
fn stdout_and_stderr_tails_are_kept_apart_and_an_unknown_stream_is_skipped() {
    let (mut harness, sub, _) = running_call();
    harness.push(sub, stdout(0, b"out"));
    harness.push(sub, output(CALL, WireStream::STDERR, 0, b"err"));
    let unknown = harness.push(sub, output(CALL, WireStream::new(9), 0, b"??"));
    assert!(session_changes(&unknown).is_empty());
    assert!(violations(&unknown).is_empty());
    let out = live(&harness);
    assert_eq!(out.stdout.data, b"out");
    assert_eq!(out.stderr.data, b"err");
}

#[test]
fn output_tail_is_bounded_and_trims_the_front() {
    let (mut harness, sub, _) = running_call();
    let chunk = vec![b'x'; 8 * 1024];
    for index in 0..10_u64 {
        harness.push(sub, stdout(index * 8 * 1024, &chunk));
    }
    let out = live(&harness);
    assert_eq!(out.stdout.data.len(), 64 * 1024);
    assert_eq!(out.stdout.end, 80 * 1024);
    assert_eq!(out.stdout.start, 16 * 1024);
}

#[test]
fn completion_supersedes_live_output_and_late_deltas_are_dropped() {
    let (mut harness, sub, mut chain) = running_call();
    harness.push(sub, stdout(0, b"partial"));
    feed(
        &mut harness,
        sub,
        vec![chain.event(completed(CALL, RecordStatus::Ok))],
    );
    let late = harness.push(sub, stdout(7, b" more"));
    assert!(session_changes(&late).is_empty());
    assert!(violations(&late).is_empty());
    assert!(matches!(call(&harness).state, ToolCallState::Completed(_)));
}

#[test]
fn output_for_a_call_the_chain_never_started_is_a_violation() {
    let (mut harness, sub, _) = running_call();
    let effects = harness.push(sub, output(OTHER_CALL, WireStream::STDOUT, 0, b"x"));
    assert!(matches!(
        violations(&effects).as_slice(),
        [ProtocolViolation::UnknownToolCall { call }] if *call == OTHER_CALL
    ));
}

#[test]
fn starting_a_call_twice_is_an_integrity_failure() {
    let (mut harness, sub, mut chain) = running_call();
    let effects = feed(&mut harness, sub, vec![chain.event(started(CALL))]);
    assert!(
        events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
    assert!(matches!(
        harness.session_view().projection,
        ProjectionState::IntegrityFailed(_)
    ));
}

/// Index of the single byte where two equal-length encodings differ.
fn differing_byte(left: &[u8], right: &[u8]) -> usize {
    assert_eq!(left.len(), right.len());
    let differing: Vec<usize> = (0..left.len()).filter(|&i| left[i] != right[i]).collect();
    assert_eq!(differing.len(), 1, "one status byte differs");
    differing[0]
}

#[test]
fn unknown_tool_status_is_kept_and_shown_as_unknown() {
    let (mut harness, sub, mut chain) = running_call();
    let mut ok = chain.peek_bytes(small_completed(CALL, RecordStatus::Ok));
    let error = chain.peek_bytes(small_completed(CALL, RecordStatus::Error));
    // Event ids differ too; align them so only the status byte differs.
    let id_at = (0..ok.len()).find(|&i| ok[i] != error[i]).unwrap();
    ok[id_at..id_at + 16].copy_from_slice(&error[id_at..id_at + 16]);
    let at = differing_byte(&ok, &error);
    let mut patched = ok;
    patched[at] = 77;
    let effects = feed(&mut harness, sub, vec![chain.raw(patched)]);
    assert!(
        !events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
    let ToolCallState::Completed(result) = call(&harness).state else {
        panic!("completed call");
    };
    assert_eq!(result.status, ToolStatus::Unknown(77));
    assert_eq!(result.status.wire_name(), "unknown");
}

#[test]
fn unknown_ext_tail_on_a_tool_event_is_tolerated() {
    let (mut harness, sub, mut chain) = running_call();
    let mut bytes = chain.peek_bytes(small_completed(CALL, RecordStatus::Ok));
    // The empty ext list is the record's last byte; the body length precedes the body.
    let ext = ExtList::new(vec![Ext {
        tag: 40,
        value: vec![0xaa, 0xbb].try_into().unwrap(),
    }])
    .unwrap();
    let encoded_ext = [1_u8, 40, 2, 0xaa, 0xbb];
    assert_eq!(ext.as_slice().len(), 1);
    assert_eq!(bytes.pop(), Some(0));
    let body_len = bytes.len() + 1;
    let len_at = (0..bytes.len())
        .rev()
        // The length sits before the ids, so trailing small fields cannot match.
        .find(|&i| i + 32 < bytes.len() && usize::from(bytes[i]) == body_len - i - 1)
        .expect("one-byte body length");
    bytes[len_at] += 4;
    bytes.extend_from_slice(&encoded_ext);
    let effects = feed(&mut harness, sub, vec![chain.raw(bytes)]);
    assert!(
        !events(&effects)
            .iter()
            .any(|event| matches!(event, ClientEvent::IntegrityFailed { .. }))
    );
    assert!(matches!(call(&harness).state, ToolCallState::Completed(_)));
}

proptest::proptest! {
    /// Any order, repetition or loss of slices of one stream keeps the tail a
    /// contiguous, correct window of that stream.
    #[test]
    fn output_tail_is_always_a_window_of_the_stream(
        slices in proptest::collection::vec((0_usize..200, 0_usize..40), 1..40),
    ) {
        let stream: Vec<u8> = (0..240_u16).map(|byte| u8::try_from(byte % 251).unwrap()).collect();
        let (mut harness, sub, _) = running_call();
        let mut furthest = 0;
        for (start, len) in slices {
            let end = (start + len).min(stream.len());
            harness.push(sub, stdout(start as u64, &stream[start..end]));
            if end > start {
                furthest = furthest.max(end);
            }
        }
        let out = live(&harness);
        let (start, end) = (usize::try_from(out.stdout.start).unwrap(), usize::try_from(out.stdout.end).unwrap());
        proptest::prop_assert_eq!(&out.stdout.data[..], &stream[start..end]);
        proptest::prop_assert_eq!(end, furthest);
    }
}

#[test]
fn reconnect_replay_resumes_after_the_cursor_without_duplicating_tool_rows() {
    let (mut harness, _, mut chain) = running_call();
    let head = harness.session_view().head_seq;
    harness.transport(TransportEvent::Closed);
    assert_eq!(live(&harness).stream, StreamState::Frozen);
    harness.advance(Duration::from_secs(60));
    let effects = harness.connect_ready();
    let subscribe = sends(&effects)
        .into_iter()
        .find(|frame| matches!(frame.body, ClientBody::SubscribeSession(_)))
        .expect("resubscribed");
    let ClientBody::SubscribeSession(body) = &subscribe.body else {
        panic!("matched above");
    };
    assert_eq!(body.from.after_seq, head);
    let (corr, sub) = (subscribe.parts.corr, subscribe.parts.sub);
    harness.reply(
        corr,
        ServerBody::Subscribed(Subscribed {
            head: SubHead::Session {
                head_seq: head + 1,
                head_hash: None,
                status: protocol::SessionStatus::RUNNING,
            },
        }),
    );
    feed(
        &mut harness,
        sub,
        vec![chain.event(completed(CALL, RecordStatus::Ok))],
    );
    harness.push(sub, ServerBody::Live(Live { next: head + 2 }));
    let view = harness.session_view();
    let rows: Vec<_> = view.turn(TURN).unwrap().tool_calls().collect();
    assert_eq!(rows.len(), 1);
    assert!(matches!(rows[0].state, ToolCallState::Completed(_)));
}

fn script_parent() -> event_records::EventBody {
    let event_records::EventBody::ToolCallRequested(mut body) =
        requested(CALL, RecordDecision::Delegated)
    else {
        panic!("request");
    };
    body.tool_name = "run_script".try_into().unwrap();
    body.effects = event_records::EffectSet::from_bits(1 << 5);
    body.subject = event_records::ToolSubject::Delegated {
        short_description: event_records::BoundedText::default(),
    };
    (*body).into()
}

fn script_started() -> event_records::EventBody {
    let event_records::EventBody::ToolCallStarted(mut body) = started(CALL) else {
        panic!("start");
    };
    body.deadline_class = event_records::ToolDeadline::TurnBudget;
    (*body).into()
}

fn script_child(id: id_base::ToolCallId, ordinal: u32) -> event_records::EventBody {
    let event_records::EventBody::ToolCallRequested(mut body) =
        requested(id, RecordDecision::NeedsApproval)
    else {
        panic!("request");
    };
    body.origin = event_records::ToolOrigin::Script {
        parent: CALL,
        ordinal,
        line_hint: Some(1),
    };
    (*body).into()
}

#[test]
fn completed_script_children_are_evicted_and_ids_stay_reserved() {
    let (mut harness, sub, mut chain) = running_turn();
    let events = vec![chain.event(script_parent()), chain.event(script_started())];
    feed(&mut harness, sub, events);
    for ordinal in 0..128 {
        let mut bytes = [0; 16];
        bytes[..4].copy_from_slice(&u32::to_le_bytes(ordinal + 500));
        let id = id_base::ToolCallId::from_bytes(bytes);
        let approval = id_base::ApprovalId::from_bytes(bytes);
        let events = vec![
            chain.event(script_child(id, ordinal)),
            chain.event(crate::tool_events::approval_requested(approval, id)),
        ];
        feed(&mut harness, sub, events);
        let session = harness.session_view();
        let turn = session.turn(TURN).unwrap();
        assert_eq!(turn.live_children.len(), 1);
        assert_eq!(turn.children(CALL).count(), 1);
        assert_eq!(session.pending_approvals().count(), 1);
        let events = vec![
            chain.event(crate::tool_events::approval_resolved(
                approval,
                id,
                event_records::ApprovalOutcome::Denied,
            )),
            chain.event(small_completed(id, RecordStatus::Denied)),
        ];
        feed(&mut harness, sub, events);
        let session = harness.session_view();
        assert!(session.tool_call(id).is_none());
        assert_eq!(session.pending_approvals().count(), 0);
        let turn = session.turn(TURN).unwrap();
        assert!(turn.live_children.is_empty());
        let parent = turn.tool_call(CALL).unwrap();
        assert_eq!(parent.child_summary.admitted, ordinal + 1);
        assert_eq!(parent.child_summary.completed, ordinal + 1);
        assert_eq!(parent.child_summary.pending, 0);
        assert_eq!(parent.child_summary.latest_status, Some(ToolStatus::Denied));
        assert_eq!(parent.child_summary.statuses[6], ordinal + 1);
        let effects = harness.push(sub, output(id, WireStream::STDOUT, 0, b"late"));
        assert!(violations(&effects).is_empty());
    }
    let mut bytes = [0; 16];
    bytes[..4].copy_from_slice(&500_u32.to_le_bytes());
    let duplicate = id_base::ToolCallId::from_bytes(bytes);
    feed(
        &mut harness,
        sub,
        vec![chain.event(script_child(duplicate, 128))],
    );
    assert!(matches!(
        harness.session_view().projection,
        ProjectionState::IntegrityFailed(_)
    ));
}

#[test]
fn sibling_approvals_keep_independent_pending_cards() {
    let (mut harness, sub, mut chain) = running_turn();
    let first = OTHER_CALL;
    let second = id_base::ToolCallId::from_bytes([61; 16]);
    let first_approval = crate::tool_events::APPROVAL;
    let second_approval = id_base::ApprovalId::from_bytes([62; 16]);
    let events = vec![
        chain.event(script_parent()),
        chain.event(script_started()),
        chain.event(script_child(first, 0)),
        chain.event(script_child(second, 1)),
        chain.event(crate::tool_events::approval_requested(
            second_approval,
            second,
        )),
        chain.event(crate::tool_events::approval_requested(
            first_approval,
            first,
        )),
    ];
    feed(&mut harness, sub, events);
    let view = harness.session_view();
    assert_eq!(
        view.pending_approvals()
            .map(|(_, _, approval)| approval.id)
            .collect::<Vec<_>>(),
        [second_approval, first_approval]
    );
    assert_eq!(call(&harness).child_summary.pending, 2);
    let events = vec![
        chain.event(crate::tool_events::approval_resolved(
            first_approval,
            first,
            event_records::ApprovalOutcome::Denied,
        )),
        chain.event(small_completed(first, RecordStatus::Denied)),
    ];
    feed(&mut harness, sub, events);
    let view = harness.session_view();
    assert_eq!(
        view.pending_approvals()
            .map(|(_, _, approval)| approval.id)
            .collect::<Vec<_>>(),
        [second_approval]
    );
    assert_eq!(call(&harness).child_summary.pending, 1);
}

#[test]
fn a_subject_stored_in_part_says_what_is_missing() {
    use event_records::{BoundedVec, ToolSubject};
    use hn_code_client_state::view::subject_text;
    let argv = |omitted| ToolSubject::Argv {
        words: BoundedVec::new(vec!["cargo".try_into().unwrap(), "a b".try_into().unwrap()])
            .unwrap(),
        omitted,
    };
    let shown = |subject| subject_text(&subject).unwrap();
    assert_eq!(shown(argv(0)), "cargo \"a b\"");
    assert_eq!(shown(argv(1)), "cargo \"a b\" \u{2026} (+1 more word)");
    let paths = ToolSubject::Paths {
        paths: BoundedVec::empty(),
        omitted: 2,
    };
    assert_eq!(shown(paths), "\u{2026} (+2 more paths)");
}
