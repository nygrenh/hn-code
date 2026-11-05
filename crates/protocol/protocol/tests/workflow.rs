use tau_protocol::re_exports::Id;
use tau_protocol::{
    Command, Frame, Message, ToolApprovalList, ToolApprovalOutcome, ToolApprovalRequest,
    ToolApprovalResponse, WireEventPayload,
};

fn request() -> ToolApprovalRequest {
    ToolApprovalRequest {
        approval_id: Id::new_v4().expect("fixture identifiers should generate"),
        session_id: Id::new_v4().expect("fixture identifiers should generate"),
        tool_call_id: "call-1".into(),
        tool_name: "run_command".into(),
        arguments: "{\"program\":\"git\"}".into(),
        timeout_ms: 120_000,
    }
}
#[test]
fn approval_frames_reject_invalid_correlation_and_unbounded_requests() {
    let valid = request();
    Frame::new(Message::ToolApprovalRequest(valid.clone()))
        .validate()
        .unwrap();
    for invalid in [
        ToolApprovalRequest {
            approval_id: Id::nil(),
            ..valid.clone()
        },
        ToolApprovalRequest {
            session_id: Id::nil(),
            ..valid.clone()
        },
        ToolApprovalRequest {
            tool_call_id: String::new(),
            ..valid.clone()
        },
        ToolApprovalRequest {
            arguments: "x".repeat(48 * 1024 + 1),
            ..valid.clone()
        },
        ToolApprovalRequest {
            timeout_ms: 0,
            ..valid.clone()
        },
    ] {
        Frame::new(Message::ToolApprovalRequest(invalid))
            .validate()
            .unwrap_err();
    }
    let frame = Frame::new(Message::Command(Command::RespondToolApproval {
        request_id: Id::new_v4().expect("fixture identifiers should generate"),
        session_id: valid.session_id,
        approval_id: valid.approval_id,
        tool_call_id: String::new(),
        decision: ToolApprovalResponse::Approve,
    }));
    frame.validate().unwrap_err();
}
#[test]
fn approval_lists_reject_wrong_session_and_duplicate_ids() {
    let valid = request();
    for pending in [
        vec![ToolApprovalRequest {
            session_id: Id::new_v4().expect("fixture identifiers should generate"),
            ..valid.clone()
        }],
        vec![valid.clone(), valid.clone()],
    ] {
        Frame::new(Message::ToolApprovalList(ToolApprovalList {
            request_id: Id::new_v4().expect("fixture identifiers should generate"),
            session_id: valid.session_id,
            pending,
        }))
        .validate()
        .unwrap_err();
    }
}
#[test]
fn approval_decisions_have_distinct_wire_outcomes_and_command_identity() {
    let valid = request();
    let approve = Command::RespondToolApproval {
        request_id: Id::new_v4().expect("fixture identifiers should generate"),
        session_id: valid.session_id,
        approval_id: valid.approval_id,
        tool_call_id: valid.tool_call_id.clone(),
        decision: ToolApprovalResponse::Approve,
    };
    let deny = Command::RespondToolApproval {
        request_id: Id::new_v4().expect("fixture identifiers should generate"),
        session_id: valid.session_id,
        approval_id: valid.approval_id,
        tool_call_id: valid.tool_call_id.clone(),
        decision: ToolApprovalResponse::Deny,
    };
    assert_ne!(approve.identity(), deny.identity());
    let _payload = WireEventPayload::ToolApprovalDecision {
        approval_id: valid.approval_id,
        tool_call_id: valid.tool_call_id,
        tool_name: valid.tool_name,
        outcome: ToolApprovalOutcome::TimedOut,
    };
}

#[test]
fn durable_approval_event_roundtrips_and_rejects_malformed_correlation() {
    let valid = request();
    for outcome in [
        ToolApprovalOutcome::Approved,
        ToolApprovalOutcome::Denied,
        ToolApprovalOutcome::TimedOut,
        ToolApprovalOutcome::Cancelled,
        ToolApprovalOutcome::Disconnected,
    ] {
        let payload = WireEventPayload::ToolApprovalDecision {
            approval_id: valid.approval_id,
            tool_call_id: valid.tool_call_id.clone(),
            tool_name: valid.tool_name.clone(),
            outcome,
        };
        let encoded = String::from_utf8(json_base::serde_json::to_vec(&payload).unwrap()).unwrap();
        let decoded: WireEventPayload = json_base::serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, payload);
        let invalid = encoded.replace(&valid.approval_id.to_string(), &Id::nil().to_string());
        json_base::serde_json::from_str::<WireEventPayload>(&invalid).unwrap_err();
    }
}
