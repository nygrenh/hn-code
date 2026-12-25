//! Every event kind converts to its body, through the canonical bytes, and back.

use std::num::NonZeroU16;

use event_records::{
    self as records, ArgsContent, BlobRef, BlockAbortReason, BlockKind, BoundedText, BoundedVec,
    BranchCause, ChainLink, Content, DiffSummary, EffectSet, EncodedRecord, EventBody, EventRecord,
    ExtList, FinishReason, ItemState, MediaType, ModelCallStatus, REPLAY_MEDIA_TYPE, RecordMeta,
    RecoveryReason, ReplayBody, ReplayContent, StopResult, StopTarget, ToolStatus, Usage,
    re_exports::PicoUsd,
};
use hn_code_session::{
    ActiveBranchSet, AllowRule, AllowRuleAdded, Anchor, ApprovalRequested, ApprovalResolution,
    ApprovalResolved, BlockAborted, BlockCompleted, BlockStarted, ChoiceEnd, ChoiceEvidence,
    ChoiceQuestion, ChoiceSize, ContextRoot, ContextRootCreated, ContextRootSelected,
    ContextSummaryFailed, ContextSummaryStarted, ErrorKind, KeptMessage, ModelCallCompleted,
    ModelCallStarted, PlanDecided, PlanDecision, PlanDraft, PlanProposed, PolicySet, Recovered,
    RootHead, RootPlace, RootSeed, SessionCreated, SessionEvent, SteerDelivered, StopApplied,
    StopRequested, SummaryCause, SummaryChoiceAsked, SummaryChoiceResolved, SummaryFailure,
    SummaryMethod, SummaryRun, SummaryWriter, TitleSet, TitleSource, ToolCallCompleted,
    ToolCallRequested, ToolCallStarted, ToolDecision, TurnEnd, TurnFinished, TurnLineage,
    TurnStarted, UserMessage, WithdrawnReason, WorkspaceActionEnd, WorkspaceActionFinished,
    WorkspaceActionStarted,
    re_exports::{
        AllowMatcher, AllowRuleTool, ApprovalId, ApprovalTimeout, AttemptId, BlobDigest, BlockId,
        ContextRootId, Effect, Effects, EventId, FailureClass, InterruptReason, ItemId, MessageId,
        Mode, PlanId, PlanStart, RuleId, RulePattern, SummaryChoiceId, SummaryFocus, SummaryId,
        Timestamp, Title, ToolCallId, TurnId,
    },
};

use crate::fixtures::{key, master_id, profile, project_id};

fn turn(n: u8) -> TurnId {
    TurnId::from_bytes([n; 16])
}

fn item(n: u8) -> ItemId {
    ItemId::from_bytes([n; 16])
}

fn text<const N: usize>(value: &str) -> BoundedText<N> {
    BoundedText::new(value).unwrap()
}

fn blob() -> BlobRef {
    BlobRef {
        digest: BlobDigest::of(b"x"),
        size: 1,
        media_type: MediaType::new("text/plain").unwrap(),
    }
}

fn blob_content() -> Content {
    Content::Blob {
        blob: blob(),
        preview: text("x"),
    }
}

fn plan_proposed() -> PlanProposed {
    PlanProposed {
        plan_id: PlanId::from_bytes([1; 16]),
        turn_id: turn(1),
        tool_call_id: ToolCallId::from_bytes([1; 16]),
        revises: Some(PlanId::from_bytes([2; 16])),
        draft: PlanDraft::new("title", "body").unwrap(),
    }
}

fn plan_decided(decision: PlanDecision) -> PlanDecided {
    PlanDecided {
        plan_id: PlanId::from_bytes([1; 16]),
        leaf_turn_id: turn(1),
        decision,
    }
}

#[test]
fn a_plan_without_text_or_with_half_a_decision_is_refused() {
    let mut body = records::PlanProposed::try_from(plan_proposed()).unwrap();
    body.title = text(" ");
    let error = PlanProposed::try_from(body).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent { field: "plan" });
    let accepted = plan_decided(PlanDecision::Accepted {
        start: PlanStart::Fresh,
        item: item(2),
    });
    let accepted = records::PlanDecided::try_from(accepted).unwrap();
    let rejected = records::PlanDecided {
        decision: records::PlanDecision::Rejected,
        ..accepted.clone()
    };
    let no_item = records::PlanDecided {
        start_item_id: None,
        ..accepted.clone()
    };
    let no_start = records::PlanDecided {
        start: None,
        ..accepted.clone()
    };
    let unknown = records::PlanDecided {
        decision: records::PlanDecision::Unknown(9),
        ..accepted
    };
    for body in [rejected, no_item, no_start, unknown] {
        let error = PlanDecided::try_from(body).unwrap_err();
        assert_eq!(error.kind(), ErrorKind::InvalidEvent { field: "decision" });
    }
}

fn context_root(carried_plan: Option<PlanId>) -> ContextRootCreated {
    let round = std::num::NonZeroU32::new(3).unwrap();
    ContextRootCreated {
        root: ContextRoot {
            head: RootHead {
                id: ContextRootId::from_bytes([1; 16]),
                previous: Some(ContextRootId::from_bytes([2; 16])),
                place: RootPlace::BeforeRound {
                    turn: turn(1),
                    round,
                },
                anchor: Anchor::Turn(turn(2)),
            },
            seed: RootSeed::Summary {
                summary: SummaryId::from_bytes([3; 16]),
                text: blob_content(),
                carried_plan,
            },
            kept: BoundedVec::new(vec![KeptMessage {
                message: MessageId::from_bytes([4; 16]),
                kept_bytes: Some(round),
            }])
            .unwrap(),
        },
        run: Some(SummaryRun {
            method: SummaryMethod::Transcript,
            requests: 2,
            usage: Usage::default(),
            served_model: Some(text("m")),
            served_provider: None,
            latency_ms: 4,
        }),
    }
}

fn diff() -> DiffSummary {
    DiffSummary {
        blob: blob(),
        files: BoundedVec::empty(),
        files_total: 0,
        insertions: 1,
        deletions: 2,
    }
}

fn rules() -> Vec<AllowRule> {
    let tool = AllowRuleTool::new("run").unwrap();
    let pattern = RulePattern::new("cargo test").unwrap();
    vec![
        AllowRule {
            id: RuleId::from_bytes([1; 16]),
            tool: tool.clone(),
            effect: Effect::RunProcess,
            matcher: AllowMatcher::ArgvPrefix(pattern.clone()),
            environment: None,
        },
        AllowRule {
            id: RuleId::from_bytes([2; 16]),
            tool: tool.clone(),
            effect: Effect::WriteWorkspace,
            matcher: AllowMatcher::PathGlob(pattern),
            environment: None,
        },
        AllowRule {
            id: RuleId::from_bytes([3; 16]),
            tool,
            effect: Effect::Network,
            matcher: AllowMatcher::Any,
            environment: None,
        },
    ]
}

fn turn_finished(end: TurnEnd) -> TurnFinished {
    TurnFinished {
        turn_id: turn(1),
        end,
        cleanup_incomplete: true,
        rounds: 2,
        usage: Usage {
            input: 1,
            output: 2,
            reasoning: 3,
            cache_read: 4,
            cache_write: 5,
            cost: Some(PicoUsd::from_pico(6)),
            upstream_cost: None,
        },
        active_ms: 6,
        wall_ms: 7,
        changes: Some(diff()),
    }
}

fn turn_started(lineage: TurnLineage) -> TurnStarted {
    TurnStarted {
        turn_id: turn(1),
        item_id: item(1),
        parent_turn_id: Some(turn(2)),
        lineage,
        profile_id: Some(profile()),
        provider_kind: text("openai"),
        model: text("gpt"),
        mode: Mode::Plan,
        start: hn_code_session::ContextStart {
            root: Some(ContextRootId::from_bytes([8; 16])),
            hold: hn_code_session::AutoHold::UntilFull,
        },
        plan_id: Some(PlanId::from_bytes([9; 16])),
    }
}

fn workspace_finished(end: WorkspaceActionEnd) -> WorkspaceActionFinished {
    WorkspaceActionFinished {
        item_id: item(1),
        end,
        exit_code: Some(-1),
        output: Some(blob()),
        output_preview: text("out"),
        duration_ms: 3,
    }
}

fn resolved(resolution: ApprovalResolution, reason: Option<&str>) -> ApprovalResolved {
    ApprovalResolved {
        approval_id: ApprovalId::from_bytes([1; 16]),
        turn_id: turn(1),
        tool_call_id: ToolCallId::from_bytes([1; 16]),
        resolution,
        reason: reason.map(text),
    }
}

/// One instance per variant of every kind's domain-specific shape.
fn every_event() -> Vec<SessionEvent> {
    let call = ToolCallId::from_bytes([1; 16]);
    let block = BlockId::from_bytes([1; 16]);
    let timestamp = Timestamp::from_unix_millis(5).unwrap();
    vec![
        SessionCreated {
            master_id: master_id(),
            project_id: project_id(),
            mode: Mode::Agent,
            default_profile_id: Some(profile()),
        }
        .into(),
        TitleSet {
            title: Title::new("t").unwrap(),
            source: TitleSource::Auto,
            item_id: None,
        }
        .into(),
        TitleSet {
            title: Title::new("").unwrap(),
            source: TitleSource::User,
            item_id: Some(item(1)),
        }
        .into(),
        PolicySet {
            item_id: Some(item(1)),
            mode: Mode::Ask,
            default_profile_id: None,
            approval_timeout: Some(ApprovalTimeout::from_millis(60_000).unwrap()),
            rules_added: rules(),
            rules_removed: vec![RuleId::from_bytes([9; 16])],
        }
        .into(),
        AllowRuleAdded {
            rule: rules().remove(0),
            approval_id: Some(ApprovalId::from_bytes([1; 16])),
        }
        .into(),
        ActiveBranchSet {
            leaf_turn_id: turn(1),
            item_id: None,
            cause: BranchCause::BranchStarted,
        }
        .into(),
        turn_started(TurnLineage::New).into(),
        turn_started(TurnLineage::Regenerate {
            supersedes: turn(3),
        })
        .into(),
        turn_started(TurnLineage::Edit {
            supersedes: turn(3),
        })
        .into(),
        turn_started(TurnLineage::Retry {
            supersedes: turn(3),
            retry_of_item: item(3),
        })
        .into(),
        UserMessage {
            turn_id: turn(1),
            message_id: MessageId::from_bytes([1; 16]),
            content: blob_content(),
            attachments: BoundedVec::empty(),
        }
        .into(),
        SteerDelivered {
            turn_id: turn(1),
            item_id: item(1),
            message_id: MessageId::from_bytes([2; 16]),
            before_round: 2,
            content: Content::Inline(text("steer")),
            attachments: BoundedVec::empty(),
        }
        .into(),
        turn_finished(TurnEnd::Completed).into(),
        turn_finished(TurnEnd::Stopped {
            effects: work_queue::Effects::None,
            stop_item_id: Some(item(2)),
        })
        .into(),
        turn_finished(TurnEnd::Failed {
            effects: work_queue::Effects::None,
            class: FailureClass::ContextTooLarge,
            message: Some(text("too large")),
            detail: None,
        })
        .into(),
        turn_finished(TurnEnd::Failed {
            effects: work_queue::Effects::None,
            class: FailureClass::ProviderModelUnavailable,
            message: Some(text("no endpoint")),
            detail: Some(text("0 endpoints available")),
        })
        .into(),
        turn_finished(TurnEnd::CutOff {
            cut: records::ReplyCut::OutputLimit {
                output_tokens: 8_192,
                reasoning_tokens: 8_192,
                limit: records::OutputLimit::Provider,
            },
        })
        .into(),
        turn_finished(TurnEnd::CutOff {
            cut: records::ReplyCut::ContentFilter,
        })
        .into(),
        turn_finished(TurnEnd::Interrupted {
            effects: Effects::Possible,
            reason: InterruptReason::Shutdown,
        })
        .into(),
        ModelCallStarted {
            turn_id: turn(1),
            round: 1,
            profile_id: profile(),
            model: text("gpt"),
            context_root_id: Some(ContextRootId::from_bytes([8; 16])),
            context_bytes: 1,
            context_turns: 2,
        }
        .into(),
        ModelCallCompleted {
            turn_id: turn(1),
            round: 1,
            status: ModelCallStatus::Error,
            finish_reason: Some(FinishReason::ToolUse),
            intent_count: 1,
            error_class: Some(FailureClass::ProviderTimeout),
            usage: Usage::default(),
            latency_ms: 1,
            first_event_ms: None,
            served_model: Some(text("openai/gpt-5")),
            served_provider: Some(text("OpenAI")),
            replay: Some(ReplayContent {
                format: text("openrouter.reasoning_details.v1"),
                body: ReplayBody::Blob(BlobRef {
                    media_type: MediaType::new(REPLAY_MEDIA_TYPE).unwrap(),
                    ..blob()
                }),
            }),
        }
        .into(),
        hn_code_session::RoundAdmissionClosed {
            turn_id: turn(1),
            round: 1,
            admission: records::RoundAdmission {
                admitted: 1,
                cutoff: Some(records::RoundCutoff::Steer),
            },
        }
        .into(),
        BlockStarted {
            turn_id: turn(1),
            block_id: block,
            round: 1,
            ordinal: 0,
            kind: BlockKind::Thinking,
        }
        .into(),
        BlockCompleted {
            turn_id: turn(1),
            block_id: block,
            content: Content::Inline(text("c")),
            partial: true,
        }
        .into(),
        BlockAborted {
            turn_id: turn(1),
            block_id: block,
            reason: BlockAbortReason::StoppedEmpty,
        }
        .into(),
        ToolCallRequested {
            turn_id: turn(1),
            tool_call_id: call,
            round: 1,
            origin: records::ToolOrigin::Model {
                ordinal: 0,
                provider_call_id: text("p"),
            },
            tool_name: text("t"),
            effects: EffectSet::default().with(records::Effect::External),
            args: ArgsContent::Inline(text("{}")),
            args_digest: integrity_base::BlobDigest::of(b"{}"),
            args_size: 2,
            environment: None,
            subject: records::ToolSubject::Other(text("subject")),
            decision: ToolDecision::RuleAllowed(RuleId::from_bytes([1; 16])),
        }
        .into(),
        ToolCallStarted {
            turn_id: turn(1),
            tool_call_id: call,
            attempt_id: AttemptId::from_bytes([1; 16]),
            deadline_ms: 1,
            deadline_class: event_records::ToolDeadline::Native,
            environment: None,
        }
        .into(),
        ToolCallCompleted {
            turn_id: turn(1),
            tool_call_id: call,
            status: ToolStatus::Denied,
            exit_code: Some(1),
            summary: text("s"),
            output: Some(blob()),
            output_preview: text("o"),
            output_truncated: true,
            diff: Some(diff()),
            duration_ms: Some(2),
            partial_effects: work_queue::Effects::Possible,
            child_digest: None,
            capture: Some(records::ToolCapture {
                state: records::CaptureState::Complete,
                retained_start: 0,
                retained_bytes: blob().size,
                total_bytes: Some(blob().size),
                loss: None,
                inline: None,
            }),
            result: None,
            store_manifest: None,
            seen_files: records::SeenFilesUpdate::Lost,
            environment: None,
        }
        .into(),
        ApprovalRequested {
            approval_id: ApprovalId::from_bytes([1; 16]),
            turn_id: turn(1),
            tool_call_id: call,
            tool_name: text("t"),
            effects: EffectSet::default(),
            args_preview: text("{}"),
            args: Some(blob()),
            args_digest: blob().digest,
            args_size: blob().size,
            environment: None,
            remember_scopes: event_records::BoundedVec::default(),
            timeout_at: Some(timestamp),
            proposed_diff: None,
        }
        .into(),
        resolved(
            ApprovalResolution::Approved {
                remember_rule_id: Some(RuleId::from_bytes([1; 16])),
            },
            None,
        )
        .into(),
        resolved(ApprovalResolution::Denied, Some("no")).into(),
        resolved(ApprovalResolution::TimedOut, None).into(),
        resolved(ApprovalResolution::CancelledByStop, None).into(),
        resolved(ApprovalResolution::Interrupted, None).into(),
        WorkspaceActionStarted {
            item_id: item(1),
            attempt_id: AttemptId::from_bytes([1; 16]),
            summary: text("s"),
        }
        .into(),
        workspace_finished(WorkspaceActionEnd::Succeeded).into(),
        workspace_finished(WorkspaceActionEnd::Stopped).into(),
        workspace_finished(WorkspaceActionEnd::Failed {
            class: FailureClass::WorkspaceError,
        })
        .into(),
        workspace_finished(WorkspaceActionEnd::Interrupted {
            effects: Effects::None,
        })
        .into(),
        StopRequested {
            stop_item_id: item(1),
            scope: records::StopScope::Item,
            target_item_id: Some(item(2)),
            targets: BoundedVec::new(vec![StopTarget {
                item_id: item(2),
                prior: ItemState::Running,
                result: ItemState::Stopping,
            }])
            .unwrap(),
        }
        .into(),
        StopApplied {
            stop_item_id: item(1),
            item_id: item(2),
            result: StopResult::DrainTimeout,
            cleanup_incomplete: true,
        }
        .into(),
        context_root(None).into(),
        context_root(Some(PlanId::from_bytes([5; 16]))).into(),
        ContextRootCreated {
            root: ContextRoot {
                seed: RootSeed::Plan(PlanId::from_bytes([5; 16])),
                ..context_root(None).root
            },
            run: None,
        }
        .into(),
        ContextRootSelected {
            turn_id: turn(1),
            start: hn_code_session::ContextStart {
                root: Some(ContextRootId::from_bytes([1; 16])),
                hold: hn_code_session::AutoHold::UntilFull,
            },
            item_id: item(1),
        }
        .into(),
        ContextSummaryStarted {
            summary_id: SummaryId::from_bytes([3; 16]),
            item_id: item(1),
            place: RootPlace::AfterTurn(turn(1)),
            cause: SummaryCause::Command {
                focus: Some(SummaryFocus::new("the tests").unwrap()),
            },
            choice_id: Some(SummaryChoiceId::from_bytes([5; 16])),
            prompt_version: NonZeroU16::MIN,
            writer: crate::fixtures::model(),
            tokens_before: 99_000,
        }
        .into(),
        ContextSummaryFailed {
            summary_id: SummaryId::from_bytes([3; 16]),
            failure: SummaryFailure::Model(FailureClass::ProviderBilling),
            message: Some(text("no credits")),
            method: Some(SummaryMethod::ToAnchor),
            requests: 1,
            usage: Usage::default(),
            latency_ms: 4,
        }
        .into(),
        SummaryChoiceAsked {
            choice_id: SummaryChoiceId::from_bytes([5; 16]),
            item_id: item(1),
            question: ChoiceQuestion {
                leaf: turn(1),
                base_root: Some(ContextRootId::from_bytes([1; 16])),
                old: crate::fixtures::model(),
                new: crate::fixtures::small_model(),
            },
            size: ChoiceSize {
                conversation_tokens: 210_000,
                limit_tokens: 28_000,
                evidence: ChoiceEvidence::Refused,
            },
        }
        .into(),
        choice_resolved(ChoiceEnd::Answered(SummaryWriter::Old)).into(),
        choice_resolved(ChoiceEnd::Answered(SummaryWriter::New)).into(),
        choice_resolved(ChoiceEnd::Withdrawn(WithdrawnReason::MessageGone)).into(),
        choice_resolved(ChoiceEnd::Withdrawn(WithdrawnReason::ModelChanged)).into(),
        choice_resolved(ChoiceEnd::Withdrawn(WithdrawnReason::ConversationChanged)).into(),
        choice_resolved(ChoiceEnd::Withdrawn(WithdrawnReason::FitsNow)).into(),
        plan_proposed().into(),
        plan_decided(PlanDecision::Rejected).into(),
        plan_decided(PlanDecision::Accepted {
            start: PlanStart::Continue,
            item: item(2),
        })
        .into(),
        plan_decided(PlanDecision::Accepted {
            start: PlanStart::Fresh,
            item: item(2),
        })
        .into(),
        Recovered {
            reason: RecoveryReason::Crash,
            prior_fence: 3,
            items: BoundedVec::new(vec![item(2)]).unwrap(),
        }
        .into(),
    ]
}

fn choice_resolved(end: ChoiceEnd) -> SummaryChoiceResolved {
    SummaryChoiceResolved {
        choice_id: SummaryChoiceId::from_bytes([5; 16]),
        end,
    }
}

#[test]
fn every_kind_round_trips_through_canonical_bytes() {
    let events = every_event();
    let kinds: std::collections::BTreeSet<_> = events.iter().map(|event| event.kind()).collect();
    assert_eq!(kinds.len(), 33, "every registered kind is covered");
    for event in events {
        let body = EventBody::try_from(event.clone()).unwrap();
        let meta = RecordMeta {
            event_id: EventId::from_bytes([1; 16]),
            occurred_at: Timestamp::UNIX_EPOCH,
            actor: records::Actor::Master,
        };
        let record = EventRecord::new(ChainLink::genesis(key().session_id), meta, &body).unwrap();
        let encoded = EncodedRecord::encode(record).unwrap();
        let decoded = EncodedRecord::decode_strict(encoded.as_bytes().to_vec()).unwrap();
        assert_eq!(decoded.record().kind(), event.kind());
        let back = SessionEvent::try_from(decoded.record().decode_body().unwrap()).unwrap();
        assert_eq!(back, event);
    }
}

#[test]
fn every_failure_class_round_trips_through_its_stored_code() {
    for class in FailureClass::ALL.iter().copied() {
        let event = turn_finished(TurnEnd::Failed {
            effects: work_queue::Effects::None,
            class,
            message: None,
            detail: None,
        });
        let body = records::TurnFinished::try_from(event.clone()).unwrap();
        assert_eq!(TurnFinished::try_from(body).unwrap(), event);
    }
    let billing = records::TurnFinished::try_from(turn_finished(TurnEnd::Failed {
        effects: work_queue::Effects::None,
        class: FailureClass::ProviderBilling,
        message: None,
        detail: None,
    }))
    .unwrap();
    assert_eq!(
        billing.failure_class,
        Some(records::FailureClass::ProviderBilling)
    );
}

fn started_body() -> records::TurnStarted {
    records::TurnStarted::try_from(turn_started(TurnLineage::New)).unwrap()
}

fn field_of(result: Result<TurnStarted, hn_code_session::Error>) -> &'static str {
    match result.unwrap_err().kind() {
        ErrorKind::InvalidEvent { field } => field,
        other => panic!("{other:?}"),
    }
}

#[test]
fn turn_started_rejects_origin_and_supersedes_that_disagree() {
    let mut body = started_body();
    body.supersedes_turn_id = Some(turn(3));
    assert_eq!(field_of(body.try_into()), "supersedes_turn_id");

    let mut body = started_body();
    body.origin = records::TurnOrigin::Regenerate;
    assert_eq!(field_of(body.try_into()), "supersedes_turn_id");

    let mut body = started_body();
    body.retry_of_item = Some(item(3));
    assert_eq!(field_of(body.try_into()), "retry_of_item");

    let mut body = started_body();
    body.origin = records::TurnOrigin::Retry;
    body.supersedes_turn_id = Some(turn(3));
    assert_eq!(field_of(body.try_into()), "retry_of_item");
}

#[test]
fn unknown_closed_codes_fail_conversion() {
    let mut body = started_body();
    body.mode = records::Mode::Unknown(99);
    assert_eq!(field_of(body.try_into()), "mode");

    let mut body = started_body();
    body.origin = records::TurnOrigin::Unknown(99);
    assert_eq!(field_of(body.try_into()), "origin");
}

#[test]
fn turn_finished_rejects_fields_of_another_outcome() {
    let finished = || records::TurnFinished::try_from(turn_finished(TurnEnd::Completed)).unwrap();
    let invalid = |body: records::TurnFinished| {
        let error = TurnFinished::try_from(body).unwrap_err();
        assert!(
            matches!(error.kind(), ErrorKind::InvalidEvent { .. }),
            "{error:?}"
        );
    };
    let mut body = finished();
    body.failure_class = Some(records::FailureClass::Internal);
    invalid(body);
    let mut body = finished();
    body.outcome = records::TurnOutcome::Failed;
    invalid(body);
    let mut body = finished();
    body.outcome = records::TurnOutcome::Interrupted;
    body.effects = Some(records::Effects::None);
    invalid(body);
    let mut body = finished();
    body.stop_item_id = Some(item(1));
    invalid(body);
    let mut body = finished();
    body.message = Some(text("m"));
    invalid(body);
    let mut body = finished();
    body.provider_detail = Some(text("d"));
    invalid(body);
    let mut body = finished();
    body.outcome = records::TurnOutcome::Unknown(9);
    invalid(body);
}

#[test]
fn matched_rule_requires_a_rule_allowed_decision() {
    let SessionEvent::ToolCallRequested(event) = every_event()
        .into_iter()
        .find(|event| matches!(event, SessionEvent::ToolCallRequested(_)))
        .unwrap()
    else {
        unreachable!()
    };
    let mut body = records::ToolCallRequested::try_from(*event).unwrap();
    body.decision = records::PolicyDecision::NeedsApproval;
    assert!(ToolCallRequested::try_from(body).is_err());
}

#[test]
fn approval_resolved_rejects_a_reason_or_rule_of_another_outcome() {
    let mut body =
        records::ApprovalResolved::try_from(resolved(ApprovalResolution::TimedOut, None)).unwrap();
    body.reason = Some(text("x"));
    assert!(ApprovalResolved::try_from(body.clone()).is_err());
    body.reason = None;
    body.remember_rule_id = Some(RuleId::from_bytes([1; 16]));
    assert!(ApprovalResolved::try_from(body).is_err());
}

#[test]
fn workspace_finished_rejects_a_class_or_effects_of_another_outcome() {
    let mut body = records::WorkspaceActionFinished::try_from(workspace_finished(
        WorkspaceActionEnd::Succeeded,
    ))
    .unwrap();
    body.effects = Some(records::Effects::None);
    assert!(WorkspaceActionFinished::try_from(body.clone()).is_err());
    body.effects = None;
    body.failure_class = Some(records::FailureClass::Internal);
    assert!(WorkspaceActionFinished::try_from(body).is_err());
}

#[test]
fn allow_rule_rejects_unknown_codes_and_a_pattern_on_any() {
    let good = records::AllowRule::try_from(rules().remove(0)).unwrap();
    let mut body = good.clone();
    body.effect = records::Effect::Unknown(9);
    assert!(AllowRule::try_from(body).is_err());
    let mut body = good.clone();
    body.matcher = records::Matcher::Unknown(9);
    assert!(AllowRule::try_from(body).is_err());
    let mut body = good;
    body.matcher = records::Matcher::Any;
    assert!(AllowRule::try_from(body).is_err());
}

#[test]
fn conversions_to_a_body_leave_ext_empty() {
    let body = records::TurnStarted::try_from(turn_started(TurnLineage::New)).unwrap();
    assert_eq!(body.ext, ExtList::empty());
    let body = records::StopApplied::try_from(StopApplied {
        stop_item_id: item(1),
        item_id: item(2),
        result: StopResult::Stopped,
        cleanup_incomplete: false,
    })
    .unwrap();
    assert_eq!(body.ext, ExtList::empty());
}

#[test]
fn debug_output_redacts_user_content() {
    let secret = "s3cret-token";
    let event: SessionEvent = UserMessage {
        turn_id: turn(1),
        message_id: MessageId::from_bytes([1; 16]),
        content: Content::Inline(text(secret)),
        attachments: BoundedVec::empty(),
    }
    .into();
    assert!(!format!("{event:?}").contains(secret));
    let denied: SessionEvent = resolved(ApprovalResolution::Denied, Some(secret)).into();
    assert!(!format!("{denied:?}").contains(secret));
    let failed = TurnEnd::Failed {
        effects: work_queue::Effects::None,
        class: FailureClass::Internal,
        message: Some(text(secret)),
        detail: Some(text(secret)),
    };
    assert!(!format!("{failed:?}").contains(secret));
}

#[test]
fn a_cut_and_its_outcome_must_agree() {
    let cut = records::ReplyCut::ContentFilter;
    let valid = records::TurnFinished::try_from(turn_finished(TurnEnd::CutOff { cut })).unwrap();
    assert!(TurnFinished::try_from(valid.clone()).is_ok());
    let mut without = valid.clone();
    without.cut = None;
    assert!(TurnFinished::try_from(without).is_err());
    let mut completed = valid.clone();
    completed.outcome = records::TurnOutcome::Completed;
    assert!(TurnFinished::try_from(completed).is_err());
    let mut effects = valid;
    effects.effects = Some(records::Effects::None);
    assert!(TurnFinished::try_from(effects).is_err());
}
