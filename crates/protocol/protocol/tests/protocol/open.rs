//! Growable codes and typed `OpenEnum` payloads (S3-2 §6.2).
use hn_code_protocol::re_exports::*;
use hn_code_protocol::*;

use crate::samples::{actor, item_state};

#[test]
fn open_code_keeps_unknown_values_and_renders_them_generically() {
    let unknown = SessionStatus::new(99);
    assert_eq!(unknown.name(), None);
    assert_eq!(unknown.to_string(), "unknown (99)");
    assert_eq!(SessionStatus::RUNNING.to_string(), "running");
    let bytes = postcard::to_allocvec(&unknown).expect("encode");
    let decoded: SessionStatus = postcard::from_bytes(&bytes).expect("decode");
    assert_eq!(decoded, unknown);
    assert_eq!(ItemKind::new(4).name(), None, "item kind 4 stays reserved");
}

fn every_error_detail() -> Vec<ErrorDetail> {
    let current = PreconditionCurrent::Revision(3).to_open().expect("encode");
    vec![
        ErrorDetail::InvalidRequest {
            field: "title".to_owned(),
            reason: InvalidRequestReason::TOO_LONG,
        },
        ErrorDetail::InvalidFrame {
            reason: InvalidFrameReason::TRAILING_BYTES,
        },
        ErrorDetail::UnsupportedMessage {
            kind: Kind::new(0x7000),
        },
        ErrorDetail::PairingRequired,
        ErrorDetail::Unauthorized {
            reason: UnauthorizedReason::PAIRING_REJECTED,
        },
        ErrorDetail::NotFound {
            entity: NotFoundEntity::SUBSCRIPTION,
        },
        ErrorDetail::PreconditionFailed { current },
        ErrorDetail::IdempotencyConflict {
            original_kind: Kind::ENQUEUE_TURN,
        },
        ErrorDetail::ResourceLimit {
            limit: LimitKind::QUEUE_ITEMS,
            max: 256,
        },
        ErrorDetail::Busy {
            scope: BusyScope::STAGED_UPLOADS,
        },
        ErrorDetail::Unavailable {
            what: UnavailableWhat::FEATURE,
        },
        ErrorDetail::SubscriptionError {
            reason: SubscriptionErrorReason::CURSOR_MISMATCH,
        },
        ErrorDetail::Cancelled,
        ErrorDetail::Timeout {
            op: TimeoutOp::REQUEST,
        },
        ErrorDetail::Internal { incident: 42 },
    ]
}

#[test]
fn every_error_code_has_a_typed_detail_that_round_trips() {
    let details = every_error_detail();
    assert_eq!(details.len(), 15, "one detail per code");
    for (index, detail) in details.into_iter().enumerate() {
        let error = WireError::new(&detail, "safe message", None).expect("encode");
        assert_eq!(error.code.get(), u16::try_from(index + 1).expect("small"));
        assert!(error.code.name().is_some());
        error.validate().expect("valid");
        assert_eq!(error.detail().expect("decode"), Some(detail));
    }
}

#[test]
fn unknown_error_code_is_kept_without_a_typed_detail() {
    let error = WireError {
        code: ErrorCode::new(77),
        message: String::new(),
        retry_after_ms: None,
        detail: OpenEnum {
            tag: 77,
            body: WireBytes::new(vec![1, 2]),
        },
    };
    error.validate().expect("unknown codes are valid");
    assert_eq!(error.detail().expect("no decode error"), None);
}

#[test]
fn wire_error_message_uses_safe_lowercase_grammar() {
    for message in ["Unsafe Message", "unsafe message.", " unsafe message"] {
        assert_eq!(
            WireError::new(&ErrorDetail::Cancelled, message, None)
                .expect_err("unsafe message must be rejected")
                .kind(),
            ErrorKind::Bound {
                field: "message",
                reason: BoundReason::Malformed
            }
        );
    }
    WireError::new(&ErrorDetail::Cancelled, "safe message", None)
        .expect("encode")
        .validate()
        .expect("safe message");
}

#[test]
fn wire_error_new_rejects_malformed_nested_detail() {
    let detail = ErrorDetail::PreconditionFailed {
        current: OpenEnum {
            tag: 1,
            body: WireBytes::new(vec![0xff]),
        },
    };
    assert_eq!(
        WireError::new(&detail, "safe message", None).map_err(|error| error.kind()),
        Err(ErrorKind::Bound {
            field: "detail.current",
            reason: BoundReason::Malformed
        })
    );
}

#[test]
fn known_wire_error_detail_payload_is_validated_recursively() {
    let mut error = WireError::new(
        &ErrorDetail::InvalidRequest {
            field: "field".to_owned(),
            reason: InvalidRequestReason::MALFORMED,
        },
        "safe message",
        None,
    )
    .expect("encode");
    error.detail.body = WireBytes::new(vec![0xff]);
    assert_eq!(
        error.validate().map_err(|error| error.kind()),
        Err(ErrorKind::Bound {
            field: "detail",
            reason: BoundReason::Malformed
        })
    );
}

#[test]
fn error_detail_tag_must_match_the_code() {
    let mut error = WireError::new(&ErrorDetail::Cancelled, "", None).expect("encode");
    error.code = ErrorCode::TIMEOUT;
    assert_eq!(
        error.validate().map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "detail",
            reason: BoundReason::Malformed
        })
    );
}

#[test]
fn known_tag_with_malformed_or_trailing_payload_is_invalid_body() {
    let mut open = PreconditionCurrent::UploadOffset(5)
        .to_open()
        .expect("encode");
    open.body = WireBytes::new(vec![5, 0]);
    assert_eq!(
        PreconditionCurrent::from_open(&open).map_err(|e| e.kind()),
        Err(ErrorKind::InvalidBody)
    );
    let non_canonical = OpenEnum {
        tag: 1,
        body: WireBytes::new(vec![0x85, 0x00]),
    };
    assert_eq!(
        PreconditionCurrent::from_open(&non_canonical).map_err(|e| e.kind()),
        Err(ErrorKind::InvalidBody)
    );
}

#[test]
fn precondition_current_round_trips_every_tag() {
    let all = vec![
        PreconditionCurrent::Revision(1),
        PreconditionCurrent::ItemState(item_state()),
        PreconditionCurrent::ApprovalResolved {
            outcome: ApprovalState::APPROVED,
            by: Some(actor()),
        },
        PreconditionCurrent::SessionBusy(SessionStatus::RUNNING),
        PreconditionCurrent::Archived,
        PreconditionCurrent::InUse(2),
        PreconditionCurrent::LastDevice,
        PreconditionCurrent::UploadOffset(3),
        PreconditionCurrent::AlreadyRegistered(ProjectId::from_bytes([1; 16])),
        PreconditionCurrent::LaneMismatch,
        PreconditionCurrent::NameTaken,
        PreconditionCurrent::InviteConsumed,
        PreconditionCurrent::ActiveSessions(4),
        PreconditionCurrent::Incomplete,
        PreconditionCurrent::ProjectArchived,
        PreconditionCurrent::CaptureRunning,
        PreconditionCurrent::Environment(EnvironmentProblemW::SOURCE_CHANGED),
        PreconditionCurrent::PlanDecided {
            outcome: PlanOutcome::ACCEPTED,
            by: Some(actor()),
        },
        PreconditionCurrent::PlanSuperseded,
        PreconditionCurrent::LeafMoved,
        PreconditionCurrent::TurnRunning,
        PreconditionCurrent::LaneNotEmpty,
        PreconditionCurrent::FileChanged,
        PreconditionCurrent::SummaryChoiceAnswered {
            writer: SummaryWriterCode::NEW,
            by: actor(),
        },
        PreconditionCurrent::SummaryChoiceWithdrawn(WithdrawnReasonCode::FITS_NOW),
    ];
    for (index, current) in all.into_iter().enumerate() {
        let open = current.to_open().expect("encode");
        assert_eq!(usize::from(open.tag), index + 1);
        assert_eq!(
            PreconditionCurrent::from_open(&open).expect("decode"),
            Some(current)
        );
    }
    let unknown = OpenEnum {
        tag: 99,
        body: WireBytes::default(),
    };
    assert_eq!(
        PreconditionCurrent::from_open(&unknown).expect("decode"),
        None
    );
}

#[test]
fn attention_state_round_trips_and_keeps_unknown_tags() {
    let all = vec![
        AttentionState::None,
        AttentionState::AwaitingApproval {
            count: 2,
            approval_id: ApprovalId::from_bytes([1; 16]),
            tool: "run".to_owned(),
            args_preview: "ls".to_owned(),
        },
        AttentionState::TurnFinished {
            turn_id: TurnId::from_bytes([2; 16]),
        },
        AttentionState::TurnFailed {
            turn_id: TurnId::from_bytes([2; 16]),
            class: FailureClass::NO_PROFILE,
        },
        AttentionState::Interrupted {
            item_id: ItemId::from_bytes([3; 16]),
            effects: Effects::POSSIBLE,
        },
        AttentionState::PlanReady {
            plan_id: PlanId::from_bytes([4; 16]),
            turn_id: Some(TurnId::from_bytes([2; 16])),
            title: "Add retry".to_owned(),
        },
        AttentionState::AwaitingChoice {
            choice_id: SummaryChoiceId::from_bytes([5; 16]),
            old_model: "large".to_owned(),
            new_model: "small".to_owned(),
        },
    ];
    for (index, state) in all.into_iter().enumerate() {
        let open = state.to_open().expect("encode");
        assert_eq!(usize::from(open.tag), index);
        assert_eq!(
            AttentionState::from_open(&open).expect("decode"),
            Some(state)
        );
    }
    let unknown = OpenEnum {
        tag: 50,
        body: WireBytes::new(vec![9]),
    };
    assert_eq!(AttentionState::from_open(&unknown).expect("decode"), None);
}

#[test]
fn work_item_payload_tag_is_the_item_kind() {
    let payloads = vec![
        WorkItemPayload::SetActiveBranch(SetActiveBranchItem {
            leaf_turn_id: TurnId::from_bytes([1; 16]),
        }),
        WorkItemPayload::GenerateTitle,
        WorkItemPayload::Stop(StopItem {
            scope: StopScope::Everything,
        }),
        WorkItemPayload::SetTitle(SetTitleItem {
            title: "t".to_owned(),
        }),
        WorkItemPayload::CarryOutPlan(CarryOutPlanItem {
            plan_id: PlanId::from_bytes([2; 16]),
            leaf_turn_id: TurnId::from_bytes([1; 16]),
            start: PlanStart::FRESH,
            note: Some("be quick".to_owned()),
        }),
        WorkItemPayload::Summarise(SummariseItem {
            focus: Some("the parser".to_owned()),
        }),
        WorkItemPayload::SelectContextRoot(SelectContextRootItem {
            turn_id: TurnId::from_bytes([1; 16]),
            context_root_id: None,
        }),
    ];
    for payload in payloads {
        let open = payload.to_open().expect("encode");
        assert_eq!(open.tag, payload.kind().get());
        assert_eq!(
            WorkItemPayload::from_open(&open).expect("decode"),
            Some(payload)
        );
    }
    let reserved = OpenEnum {
        tag: 4,
        body: WireBytes::default(),
    };
    assert_eq!(WorkItemPayload::from_open(&reserved).expect("decode"), None);
}

#[test]
fn rule_matcher_round_trips_and_bounds_its_pattern() {
    for matcher in [
        RuleMatcher::Any,
        RuleMatcher::ArgvPrefix(vec!["git".to_owned(), "status".to_owned()]),
        RuleMatcher::PathGlob("src/**".to_owned()),
    ] {
        let open = matcher.to_open().expect("encode");
        assert_eq!(
            RuleMatcher::from_open(&open).expect("decode"),
            Some(matcher)
        );
    }
    let too_many = AllowRuleSpecW {
        tool: "run".to_owned(),
        effect: ToolEffect::RUN_PROCESS,
        matcher: RuleMatcher::ArgvPrefix(vec!["a".to_owned(); MAX_MATCHER_ARGS + 1])
            .to_open()
            .expect("encode"),
        environment: None,
    };
    assert_eq!(
        too_many.validate().map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "matcher",
            reason: BoundReason::TooMany
        })
    );
    let garbage = AllowRuleSpecW {
        matcher: OpenEnum {
            tag: RuleMatcher::PATH_GLOB,
            body: WireBytes::new(vec![0xFF]),
        },
        ..too_many
    };
    assert_eq!(
        garbage.validate().map_err(|e| e.kind()),
        Err(ErrorKind::Bound {
            field: "matcher",
            reason: BoundReason::Malformed
        })
    );
}

#[test]
fn bound_reasons_map_to_invalid_request_reasons() {
    assert_eq!(
        InvalidRequestReason::from(BoundReason::TooMany),
        InvalidRequestReason::TOO_MANY
    );
    assert_eq!(
        InvalidRequestReason::from(BoundReason::Malformed),
        InvalidRequestReason::MALFORMED
    );
}
