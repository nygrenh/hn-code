//! The validation table: each row refuses its violation before commit.

use event_records::{
    BlockAbortReason, BlockKind, BoundedText, BoundedVec, BranchCause, Content, EffectSet,
    FinishReason, ItemState, StopResult, StopTarget, ToolStatus, Usage,
};
use hn_code_session::{
    ActiveBranchSet, AllowRuleAdded, ApprovalRequested, BlockAborted, BlockStarted, ErrorKind,
    MessageSource, ModelCallCompleted, ModelCallStarted, PolicySet, Recovered, SessionCreated,
    SessionEvent, SessionLimit, SteerDelivered, StopApplied, StopRequested, TitleSet, TitleSource,
    ToolCallStarted, ToolDecision, TurnEnd, TurnFinished, TurnLineage, TurnStarted, UserMessage,
    ValidationRule as Rule, WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceActionStarted,
    project,
    re_exports::{
        Actor, ApprovalId, AttemptId, BlockId, EventId, ItemId, MasterId, MessageId, Mode, RuleId,
        Title, ToolCallId, TurnId,
    },
};
use work_queue::{ItemPayload, TurnPayload};

use crate::fixtures::{
    Harness, master_id, profile, project_id, read_effects, rule_of, tool_request, turn_payload,
    write_effects,
};

fn try_event(
    harness: &Harness,
    event: impl Into<SessionEvent>,
) -> Result<(), hn_code_session::Error> {
    let mut builder = harness
        .session
        .begin(harness.session.summary().unwrap().last_activity_at);
    builder
        .event(EventId::from_bytes([0xee; 16]), Actor::Master, event)
        .map(|_| ())
}

fn started(
    turn: TurnId,
    item: ItemId,
    parent: Option<TurnId>,
    lineage: TurnLineage,
) -> TurnStarted {
    TurnStarted {
        turn_id: turn,
        item_id: item,
        parent_turn_id: parent,
        lineage,
        profile_id: Some(profile()),
        provider_kind: BoundedText::new("openai").unwrap(),
        model: BoundedText::new("gpt").unwrap(),
        mode: Mode::Agent,
        start: hn_code_session::ContextStart::default(),
        plan_id: None,
    }
}

fn new_turn_id(n: u8) -> TurnId {
    TurnId::from_bytes([n; 16])
}

fn finished(turn: TurnId, rounds: u32) -> TurnFinished {
    TurnFinished {
        turn_id: turn,
        end: TurnEnd::Completed,
        cleanup_incomplete: false,
        rounds,
        usage: Usage::default(),
        active_ms: 0,
        wall_ms: 0,
        changes: None,
    }
}

#[test]
fn genesis_is_first_once_and_bound_to_this_master() {
    let harness = Harness::new();
    let created = SessionCreated {
        master_id: master_id(),
        project_id: project_id(),
        mode: Mode::Ask,
        default_profile_id: None,
    };
    assert_eq!(
        rule_of(try_event(&harness, created)),
        Rule::MisplacedGenesis
    );

    let mut seed = crate::fixtures::seed();
    seed.key.master_id = MasterId::from_bytes([9; 32]);
    let log = &harness.log;
    let state = hn_code_session::SessionState::empty(seed.key).unwrap();
    assert_eq!(
        rule_of(project(&state, log.first().unwrap().record())),
        Rule::ForeignMaster
    );
}

#[test]
fn a_chain_must_start_with_genesis_and_have_no_gap() {
    let mut harness = Harness::new();
    harness.finished_turn();
    let log = harness.log.clone();
    let empty = hn_code_session::SessionState::empty(crate::fixtures::key()).unwrap();
    assert_eq!(rule_of(project(&empty, log[1].record())), Rule::SequenceGap);

    let state = harness.session.state();
    assert_eq!(rule_of(project(state, log[1].record())), Rule::SequenceGap);

    let foreign = hn_code_session::SessionKey {
        session_id: hn_code_session::re_exports::SessionId::from_bytes([9; 16]),
        master_id: master_id(),
    };
    let other = hn_code_session::SessionState::empty(foreign).unwrap();
    assert_eq!(
        rule_of(project(&other, log[0].record())),
        Rule::ForeignSession
    );
}

#[test]
fn turn_started_with_an_unknown_parent_is_refused() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let event = started(
        new_turn_id(1),
        item,
        Some(new_turn_id(99)),
        TurnLineage::New,
    );
    assert_eq!(rule_of(try_event(&harness, event)), Rule::UnknownParent);
}

#[test]
fn turn_started_with_a_running_parent_is_refused() {
    let mut harness = Harness::new();
    let (_, running) = harness.start_turn();
    let item = harness.enqueue(turn_payload());
    let event = started(new_turn_id(1), item, Some(running), TurnLineage::New);
    assert_eq!(rule_of(try_event(&harness, event)), Rule::RunningParent);
}

#[test]
fn a_second_running_turn_is_refused() {
    let mut harness = Harness::new();
    harness.start_turn();
    let item = harness.enqueue(turn_payload());
    let event = started(new_turn_id(1), item, None, TurnLineage::New);
    assert_eq!(
        rule_of(try_event(&harness, event)),
        Rule::TurnAlreadyRunning
    );
}

#[test]
fn a_reused_turn_or_item_is_refused() {
    let mut harness = Harness::new();
    let (item, turn) = harness.finished_turn();
    let event = started(
        turn,
        ItemId::from_bytes([50; 16]),
        Some(turn),
        TurnLineage::New,
    );
    assert_eq!(rule_of(try_event(&harness, event)), Rule::DuplicateTurn);
    let event = started(new_turn_id(1), item, Some(turn), TurnLineage::New);
    assert_eq!(rule_of(try_event(&harness, event)), Rule::DuplicateTurn);
}

#[test]
fn supersedes_must_exist_and_share_the_parent() {
    let mut harness = Harness::new();
    harness.finished_turn();
    let (_, second) = harness.finished_turn();
    let item = harness.enqueue(turn_payload());

    let unknown = TurnLineage::Regenerate {
        supersedes: new_turn_id(99),
    };
    let event = started(new_turn_id(1), item, Some(second), unknown);
    assert_eq!(rule_of(try_event(&harness, event)), Rule::UnknownSupersedes);

    // `second`'s parent is `first`, not `second`.
    let other = TurnLineage::Edit { supersedes: second };
    let event = started(new_turn_id(1), item, Some(second), other);
    assert_eq!(
        rule_of(try_event(&harness, event)),
        Rule::SupersedesDifferentParent
    );
}

/// Composes a claim that leaves the active leaf, up to the given number of follow-ups.
fn branch_claim(
    with_branch_set: bool,
) -> Result<hn_code_session::PlannedCommit, hn_code_session::Error> {
    let mut harness = Harness::new();
    let (_, first) = harness.finished_turn();
    let (_, second) = harness.finished_turn();
    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate { turn: second }));
    let now = harness.now();
    let by = work_queue::Attribution {
        by: Actor::Master,
        at: now,
    };
    let claim = harness.session.queue().claim(item, by).unwrap();
    let turn = new_turn_id(1);
    let mut builder = harness.session.begin(now);
    let id = |n: u8| EventId::from_bytes([n; 16]);
    let lineage = TurnLineage::Regenerate { supersedes: second };
    builder
        .event(
            id(101),
            Actor::Master,
            started(turn, item, Some(first), lineage),
        )
        .unwrap();
    let (content, attachments) = (
        Content::Inline(BoundedText::new("hi").unwrap()),
        BoundedVec::empty(),
    );
    builder
        .event(
            id(102),
            Actor::Master,
            UserMessage {
                turn_id: turn,
                message_id: MessageId::from_bytes([1; 16]),
                content,
                attachments,
            },
        )
        .unwrap();
    if with_branch_set {
        builder
            .event(
                id(103),
                Actor::Master,
                ActiveBranchSet {
                    leaf_turn_id: turn,
                    item_id: None,
                    cause: BranchCause::BranchStarted,
                },
            )
            .unwrap();
    }
    builder.queue(claim);
    builder.finish()
}

#[test]
fn branch_start_without_active_branch_set_is_refused_before_commit() {
    assert_eq!(
        rule_of(branch_claim(false)),
        Rule::BranchStartWithoutActiveBranchSet
    );
    let plan = branch_claim(true).unwrap();
    assert_eq!(plan.commit().summary().active_leaf, Some(new_turn_id(1)));
}

#[test]
fn another_event_cannot_precede_a_required_follow_up() {
    let mut harness = Harness::new();
    let (_, first) = harness.finished_turn();
    let (_, second) = harness.finished_turn();
    let item = harness.enqueue(turn_payload());
    let now = harness.now();
    let mut builder = harness.session.begin(now);
    let lineage = TurnLineage::Regenerate { supersedes: second };
    let id = EventId::from_bytes([1; 16]);
    builder
        .event(
            id,
            Actor::Master,
            started(new_turn_id(1), item, Some(first), lineage),
        )
        .unwrap();
    let title = TitleSet {
        title: Title::new("t").unwrap(),
        source: TitleSource::Auto,
        item_id: None,
    };
    assert_eq!(
        rule_of(builder.event(id, Actor::Master, title)),
        Rule::MisplacedUserMessage
    );
}

#[test]
fn a_profileless_turn_must_fail_in_its_commit() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let now = harness.now();
    let by = work_queue::Attribution {
        by: Actor::Master,
        at: now,
    };
    let claim = harness.session.queue().claim(item, by).unwrap();
    let mut builder = harness.session.begin(now);
    let id = EventId::from_bytes([1; 16]);
    let mut event = started(new_turn_id(1), item, None, TurnLineage::New);
    event.profile_id = None;
    builder.event(id, Actor::Master, event).unwrap();
    builder
        .event(
            id,
            Actor::Master,
            UserMessage {
                turn_id: new_turn_id(1),
                message_id: MessageId::from_bytes([1; 16]),
                content: Content::Inline(BoundedText::new("hi").unwrap()),
                attachments: BoundedVec::empty(),
            },
        )
        .unwrap();
    builder.queue(claim);
    assert_eq!(rule_of(builder.finish()), Rule::NoProfileNotFailed);
}

#[test]
fn user_message_outside_a_claim_is_refused() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let event = UserMessage {
        turn_id: turn,
        message_id: MessageId::from_bytes([9; 16]),
        content: Content::Inline(BoundedText::new("hi").unwrap()),
        attachments: BoundedVec::empty(),
    };
    assert_eq!(
        rule_of(try_event(&harness, event)),
        Rule::MisplacedUserMessage
    );
}

#[test]
fn active_branch_set_needs_a_known_leaf_and_a_real_branch_start() {
    let mut harness = Harness::new();
    let (_, turn) = harness.finished_turn();
    let unknown = ActiveBranchSet {
        leaf_turn_id: new_turn_id(99),
        item_id: None,
        cause: BranchCause::Explicit,
    };
    assert_eq!(rule_of(try_event(&harness, unknown)), Rule::UnknownLeaf);
    let stray = ActiveBranchSet {
        leaf_turn_id: turn,
        item_id: None,
        cause: BranchCause::BranchStarted,
    };
    assert_eq!(
        rule_of(try_event(&harness, stray)),
        Rule::UnexpectedBranchCause
    );
}

#[test]
fn turn_finished_needs_everything_closed() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    assert_eq!(
        rule_of(try_event(&harness, finished(new_turn_id(9), 0))),
        Rule::TurnNotRunning
    );

    let round = harness.open_round(turn);
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::ModelCallLeft
    );

    let block = harness.open_block(turn, round, 1);
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::OpenBlockLeft
    );
    harness.event(BlockAborted {
        turn_id: turn,
        block_id: block,
        reason: BlockAbortReason::ProviderError,
    });

    let approval = harness.pending_approval(turn, round, 2);
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::PendingApprovalLeft
    );
    let plan = harness
        .session
        .time_out_approval(approval, crate::fixtures::at(100), &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::ToolCallLeft
    );

    harness.finish_tool(
        turn,
        ToolCallId::from_bytes([2; 16]),
        ToolStatus::ApprovalTimedOut,
    );
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::ToolCallLeft
    );
    harness.finish_parent(turn);
    assert_eq!(
        rule_of(try_event(&harness, finished(turn, 0))),
        Rule::RoundsMismatch
    );
    try_event(&harness, finished(turn, 1)).unwrap();
}

#[test]
fn rounds_go_up_by_one_with_one_call_open() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let call = |round| ModelCallStarted {
        turn_id: turn,
        round,
        profile_id: profile(),
        model: BoundedText::new("gpt").unwrap(),
        context_root_id: None,
        context_bytes: 0,
        context_turns: 0,
    };
    assert_eq!(rule_of(try_event(&harness, call(2))), Rule::InvalidRound);
    let round = harness.open_round(turn);
    assert_eq!(rule_of(try_event(&harness, call(2))), Rule::InvalidRound);
    let completed = |round| ModelCallCompleted {
        turn_id: turn,
        round,
        status: event_records::ModelCallStatus::Ok,
        finish_reason: None,
        intent_count: 0,
        error_class: None,
        usage: Usage::default(),
        latency_ms: 0,
        first_event_ms: None,
        served_model: None,
        served_provider: None,
        replay: None,
    };
    assert_eq!(
        rule_of(try_event(&harness, completed(2))),
        Rule::NoOpenModelCall
    );
    harness.close_round(turn, round, FinishReason::ToolUse);
    assert_eq!(
        rule_of(try_event(&harness, completed(1))),
        Rule::NoOpenModelCall
    );
}

#[test]
fn a_later_round_has_no_count_limit() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.close_round(turn, round, FinishReason::EndTurn);
    let event = ModelCallStarted {
        turn_id: turn,
        round: 2,
        profile_id: profile(),
        model: BoundedText::new("gpt").unwrap(),
        context_root_id: None,
        context_bytes: 0,
        context_turns: 0,
    };
    assert!(try_event(&harness, event).is_ok());
}

#[test]
fn block_rows_enforce_order_bound_and_state() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let block = |id: u8, round: u32, ordinal: u32| BlockStarted {
        turn_id: turn,
        block_id: BlockId::from_bytes([id; 16]),
        round,
        ordinal,
        kind: BlockKind::Text,
    };
    assert_eq!(
        rule_of(try_event(&harness, block(1, round, 1))),
        Rule::InvalidBlockOrder
    );
    assert_eq!(
        rule_of(try_event(&harness, block(1, round + 1, 0))),
        Rule::InvalidBlockOrder
    );
    for id in 1..=4 {
        harness.open_block(turn, round, id);
    }
    assert_eq!(
        rule_of(try_event(&harness, block(5, round, 4))),
        Rule::TooManyOpenBlocks
    );
    harness.event(BlockAborted {
        turn_id: turn,
        block_id: BlockId::from_bytes([1; 16]),
        reason: BlockAbortReason::ProviderError,
    });
    assert_eq!(
        rule_of(try_event(&harness, block(1, round, 4))),
        Rule::DuplicateBlock
    );
    let aborted = BlockAborted {
        turn_id: turn,
        block_id: BlockId::from_bytes([1; 16]),
        reason: BlockAbortReason::ProviderError,
    };
    assert_eq!(rule_of(try_event(&harness, aborted)), Rule::BlockNotOpen);
}

#[test]
fn tool_calls_stay_in_their_round_and_keep_decisions_consistent() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let auto = ToolDecision::AutoAllowed;
    assert_eq!(
        rule_of(try_event(
            &harness,
            tool_request(turn, 1, 1, read_effects(), auto)
        )),
        Rule::InvalidToolCallOrder
    );
    let round = harness.open_round(turn);
    harness.request_tool(turn, round, 1, read_effects(), auto);
    let mut duplicate = harness.child_request(turn, round, 2, read_effects(), auto);
    duplicate.tool_call_id = ToolCallId::from_bytes([1; 16]);
    assert_eq!(
        rule_of(try_event(&harness, duplicate)),
        Rule::DuplicateToolCall
    );
    let mut used = harness.child_request(turn, round, 2, read_effects(), auto);
    if let event_records::ToolOrigin::Script { ordinal, .. } = &mut used.origin {
        *ordinal = 0;
    }
    assert_eq!(
        rule_of(try_event(&harness, used)),
        Rule::InvalidToolCallOrder
    );

    let write = write_effects();
    assert_eq!(
        rule_of(try_event(
            &harness,
            harness.child_request(turn, round, 3, write, auto)
        )),
        Rule::DecisionMismatch
    );
    let dead_rule = ToolDecision::RuleAllowed(RuleId::from_bytes([9; 16]));
    assert_eq!(
        rule_of(try_event(
            &harness,
            harness.child_request(turn, round, 3, write, dead_rule)
        )),
        Rule::DecisionMismatch
    );
}

#[test]
fn a_rule_decision_must_follow_from_the_stored_subject() {
    use event_records::ToolSubject;
    use work_queue::{
        AllowMatcher, AllowRuleSpec, AllowRuleTool, Effect, PolicyRuleChange, ProfileChoice,
        RulePattern, SetPolicy, TimeoutChoice,
    };
    fn texts<const N: usize, const M: usize>(
        values: &[&str],
    ) -> event_records::BoundedVec<BoundedText<N>, M> {
        let values = values.iter().map(|text| BoundedText::new(*text).unwrap());
        event_records::BoundedVec::new(values.collect()).unwrap()
    }
    let argv = |words: &[&str], omitted| ToolSubject::Argv {
        words: texts(words),
        omitted,
    };
    let paths = |paths: &[&str], omitted| ToolSubject::Paths {
        paths: texts(paths),
        omitted,
    };
    let command = |text: &str| ToolSubject::OpaqueCommand {
        text: BoundedText::new(text).unwrap(),
        omitted_bytes: 0,
    };
    let prefix = || AllowMatcher::ArgvPrefix(RulePattern::new("cargo test").unwrap());
    let glob = || AllowMatcher::PathGlob(RulePattern::new("src/**").unwrap());
    for (matcher, subject, allowed) in [
        (prefix(), argv(&["cargo", "test"], 0), true),
        (prefix(), argv(&["cargo", "test"], u32::MAX), true),
        (prefix(), argv(&["cargo"], 1), false),
        (prefix(), argv(&[], 2), false),
        (prefix(), command("cargo test"), false),
        (glob(), paths(&["src/a"], 0), true),
        (glob(), paths(&["src/a"], 1), false),
        (glob(), paths(&[], 1), false),
    ] {
        let mut harness = Harness::new();
        let spec = AllowRuleSpec {
            tool: AllowRuleTool::new("edit").unwrap(),
            effect: Effect::WriteWorkspace,
            matcher,
            environment: None,
        };
        let rules = vec![PolicyRuleChange::Add(spec)];
        let change = SetPolicy::new(None, ProfileChoice::Keep, TimeoutChoice::Keep, rules);
        let policy = harness.session.state().policy().clone();
        let set = policy.plan_set(None, &change.unwrap(), &mut harness.ids);
        harness.event(set.unwrap());
        let rule = harness.session.state().policy().rules().next().unwrap().id;
        let (_, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        harness.ensure_parent(turn, round);
        let request = |decision| {
            let mut request = harness.child_request(turn, round, 1, write_effects(), decision);
            request.subject = subject.clone();
            request
        };
        let by_rule = request(ToolDecision::RuleAllowed(rule));
        let asking = request(ToolDecision::NeedsApproval);
        // Asking although a rule allows is stricter, so it always stands.
        assert!(try_event(&harness, asking.clone()).is_ok(), "{subject:?}");
        let right = if allowed {
            by_rule
        } else {
            assert_eq!(
                rule_of(try_event(&harness, by_rule)),
                Rule::DecisionMismatch,
                "{subject:?}"
            );
            asking
        };
        harness.event(right);
        let live = harness.session.state();
        let (rebuilt, _) =
            hn_code_session::rebuild(crate::fixtures::key(), harness.log.iter()).unwrap();
        assert_eq!(&rebuilt, live);
        let rows = harness.rows.snapshot(&harness.session);
        assert_eq!(
            &hn_code_session::SessionState::restore(&rows).unwrap(),
            live
        );
    }
}

#[test]
fn an_unknown_tool_is_refused_cleanly_in_every_mode() {
    // The engine records an unknown tool as `External` and `NotPermitted`.
    let external = EffectSet::default().with(event_records::Effect::External);
    for mode in [Mode::Ask, Mode::Plan, Mode::Agent] {
        let mut seed = crate::fixtures::seed();
        seed.mode = mode;
        let mut harness = Harness::with_seed(&seed);
        let (_, turn) = harness.start_turn();
        let round = harness.open_round(turn);
        let call = harness.request_tool(turn, round, 1, external, ToolDecision::NotPermitted);
        harness.finish_tool(turn, call, ToolStatus::NotPermitted);
        let offered_read =
            harness.child_request(turn, round, 2, read_effects(), ToolDecision::NotPermitted);
        assert_eq!(
            rule_of(try_event(&harness, offered_read)),
            Rule::InvalidToolCallOrder,
            "{mode:?}"
        );
    }
}

#[test]
fn a_not_permitted_decision_is_required_when_the_mode_forbids_the_effect() {
    let mut seed = crate::fixtures::seed();
    seed.mode = Mode::Plan;
    let mut harness = Harness::with_seed(&seed);
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    harness.ensure_parent(turn, round);
    let approval =
        harness.child_request(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
    assert_eq!(
        rule_of(try_event(&harness, approval)),
        Rule::DecisionMismatch
    );
    let refused =
        harness.child_request(turn, round, 1, write_effects(), ToolDecision::NotPermitted);
    try_event(&harness, refused).unwrap();
}

#[test]
fn a_tool_starts_only_when_allowed_or_approved() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let start = |call: ToolCallId| ToolCallStarted {
        turn_id: turn,
        tool_call_id: call,
        attempt_id: AttemptId::from_bytes([1; 16]),
        deadline_ms: 1,
        deadline_class: event_records::ToolDeadline::Native,
        environment: None,
    };
    assert_eq!(
        rule_of(try_event(&harness, start(ToolCallId::from_bytes([9; 16])))),
        Rule::InvalidToolCallState
    );
    let waiting =
        harness.request_tool(turn, round, 1, write_effects(), ToolDecision::NeedsApproval);
    assert_eq!(
        rule_of(try_event(&harness, start(waiting))),
        Rule::InvalidToolCallState
    );
}

#[test]
fn a_tool_that_never_ran_cannot_report_a_run_status() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let call = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    let completed = crate::fixtures::tool_completed(turn, call, ToolStatus::Ok);
    assert_eq!(
        rule_of(try_event(&harness, completed)),
        Rule::InvalidToolCallState
    );
    harness.finish_tool(turn, call, ToolStatus::Cancelled);
    let again = crate::fixtures::tool_completed(turn, call, ToolStatus::Cancelled);
    assert_eq!(
        rule_of(try_event(&harness, again)),
        Rule::InvalidToolCallState
    );
}

#[test]
fn approvals_bind_each_child_independently() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let round = harness.open_round(turn);
    let request = |approval: u8, call: ToolCallId| ApprovalRequested {
        approval_id: ApprovalId::from_bytes([approval; 16]),
        turn_id: turn,
        tool_call_id: call,
        tool_name: BoundedText::new("edit").unwrap(),
        effects: write_effects(),
        args_preview: BoundedText::new("{}").unwrap(),
        args: None,
        args_digest: integrity_base::BlobDigest::of(b"{}"),
        args_size: 2,
        environment: None,
        remember_scopes: event_records::BoundedVec::default(),
        timeout_at: None,
        proposed_diff: None,
    };
    let read = harness.request_tool(turn, round, 1, read_effects(), ToolDecision::AutoAllowed);
    assert_eq!(
        rule_of(try_event(&harness, request(1, read))),
        Rule::InvalidApprovalRequest
    );
    let first = harness.pending_approval(turn, round, 2);
    let other = harness.request_tool(turn, round, 3, write_effects(), ToolDecision::NeedsApproval);
    try_event(&harness, request(9, other)).unwrap();
    let reused = ApprovalRequested {
        approval_id: first,
        ..request(9, other)
    };
    assert_eq!(
        rule_of(try_event(&harness, reused)),
        Rule::DuplicateApproval
    );
}

#[test]
fn policy_rows_refuse_dead_removals_and_reused_ids() {
    let mut harness = Harness::new();
    let policy = |added: Vec<hn_code_session::AllowRule>, removed: Vec<RuleId>| PolicySet {
        item_id: None,
        mode: Mode::Agent,
        default_profile_id: None,
        approval_timeout: None,
        rules_added: added,
        rules_removed: removed,
    };
    let id = RuleId::from_bytes([1; 16]);
    let rule = hn_code_session::AllowRule {
        id,
        tool: work_queue::AllowRuleTool::new("t").unwrap(),
        effect: work_queue::Effect::RunProcess,
        matcher: work_queue::AllowMatcher::Any,
        environment: None,
    };
    assert_eq!(
        rule_of(try_event(&harness, policy(vec![], vec![id]))),
        Rule::RuleNotLive
    );
    assert_eq!(
        rule_of(try_event(
            &harness,
            policy(vec![rule.clone(), rule.clone()], vec![])
        )),
        Rule::DuplicateRule
    );
    harness.event(policy(vec![rule.clone()], vec![]));
    harness.event(policy(vec![], vec![id]));
    assert_eq!(
        rule_of(try_event(&harness, policy(vec![rule], vec![]))),
        Rule::DuplicateRule
    );
    assert_eq!(
        rule_of(try_event(&harness, policy(vec![], vec![id]))),
        Rule::RuleNotLive
    );
}

#[test]
fn live_rule_count_is_bounded() {
    let mut harness = Harness::new();
    let rule = |n: u16| hn_code_session::AllowRule {
        id: {
            let mut bytes = [0; 16];
            bytes[..2].copy_from_slice(&n.to_be_bytes());
            RuleId::from_bytes(bytes)
        },
        tool: work_queue::AllowRuleTool::new("t").unwrap(),
        effect: work_queue::Effect::RunProcess,
        matcher: work_queue::AllowMatcher::Any,
        environment: None,
    };
    let event = |range: std::ops::Range<u16>| PolicySet {
        item_id: None,
        mode: Mode::Agent,
        default_profile_id: None,
        approval_timeout: None,
        rules_added: range.map(rule).collect(),
        rules_removed: Vec::new(),
    };
    for chunk in 0..8 {
        harness.event(event(chunk * 32..(chunk + 1) * 32));
    }
    let error = try_event(&harness, event(256..257)).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::LimitExceeded {
            limit: SessionLimit::LiveRules
        }
    );
}

#[test]
fn allow_rule_added_needs_the_approval_that_remembered_it() {
    let harness = Harness::new();
    let event = AllowRuleAdded {
        rule: hn_code_session::AllowRule {
            id: RuleId::from_bytes([1; 16]),
            tool: work_queue::AllowRuleTool::new("t").unwrap(),
            effect: work_queue::Effect::RunProcess,
            matcher: work_queue::AllowMatcher::Any,
            environment: None,
        },
        approval_id: None,
    };
    assert_eq!(rule_of(try_event(&harness, event)), Rule::UnrememberedRule);
}

#[test]
fn steer_needs_the_next_round_and_its_delivery() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let steer = |before_round| SteerDelivered {
        turn_id: turn,
        item_id: ItemId::from_bytes([9; 16]),
        message_id: MessageId::from_bytes([9; 16]),
        before_round,
        content: Content::Inline(BoundedText::new("s").unwrap()),
        attachments: BoundedVec::empty(),
    };
    assert_eq!(
        rule_of(try_event(&harness, steer(2))),
        Rule::InvalidSteerRound
    );
    let plan = harness.build(|builder, ids| {
        builder.event(ids_event(ids), Actor::Master, steer(1))?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::SteerMismatch);
}

fn ids_event(ids: &mut crate::fixtures::Ids) -> EventId {
    hn_code_session::IdSource::event_id(ids).unwrap()
}

#[test]
fn a_finish_needs_a_started_action() {
    let harness = Harness::new();
    let finished = WorkspaceActionFinished {
        item_id: ItemId::from_bytes([9; 16]),
        end: WorkspaceActionEnd::Succeeded,
        exit_code: None,
        output: None,
        output_preview: BoundedText::default(),
        duration_ms: 0,
    };
    assert_eq!(
        rule_of(try_event(&harness, finished)),
        Rule::NoStartedWorkspaceAction
    );
}

#[test]
fn a_workspace_action_needs_a_claimed_item() {
    let mut harness = Harness::new();
    let event = WorkspaceActionStarted {
        item_id: ItemId::from_bytes([9; 16]),
        attempt_id: AttemptId::from_bytes([1; 16]),
        summary: BoundedText::default(),
    };
    let plan = harness.build(|builder, ids| {
        builder.event(ids_event(ids), Actor::Master, event)?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::ItemNotClaimed);
}

#[test]
fn stop_rows_are_checked() {
    let mut harness = Harness::new();
    let target = StopTarget {
        item_id: ItemId::from_bytes([1; 16]),
        prior: ItemState::Succeeded,
        result: ItemState::Stopped,
    };
    let requested = StopRequested {
        stop_item_id: ItemId::from_bytes([2; 16]),
        scope: event_records::StopScope::Everything,
        target_item_id: None,
        targets: BoundedVec::new(vec![target]).unwrap(),
    };
    assert_eq!(
        rule_of(try_event(&harness, requested)),
        Rule::InvalidStopTarget
    );

    let applied = StopApplied {
        stop_item_id: ItemId::from_bytes([2; 16]),
        item_id: ItemId::from_bytes([1; 16]),
        result: StopResult::Stopped,
        cleanup_incomplete: false,
    };
    let plan = harness.build(|builder, ids| {
        builder.event(ids_event(ids), Actor::Master, applied)?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::TargetNotStopping);
}

#[test]
fn recovered_comes_first_in_its_commit() {
    let mut harness = Harness::new();
    let title = TitleSet {
        title: Title::new("t").unwrap(),
        source: TitleSource::Auto,
        item_id: None,
    };
    let recovered = Recovered {
        reason: event_records::RecoveryReason::Crash,
        prior_fence: 0,
        items: BoundedVec::empty(),
    };
    let plan = harness.build(|builder, ids| {
        builder.event(ids_event(ids), Actor::Master, title)?;
        builder.event(ids_event(ids), Actor::Master, recovered)?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::MisplacedRecovered);
}

#[test]
fn an_event_naming_an_unknown_item_is_refused() {
    let mut harness = Harness::new();
    let title = TitleSet {
        title: Title::new("t").unwrap(),
        source: TitleSource::Auto,
        item_id: Some(ItemId::from_bytes([9; 16])),
    };
    let plan = harness.build(|builder, ids| {
        builder.event(ids_event(ids), Actor::Master, title)?;
        Ok(())
    });
    assert_eq!(rule_of(plan), Rule::UnknownItem);
}

#[test]
fn an_empty_commit_is_refused() {
    let mut harness = Harness::new();
    assert_eq!(rule_of(harness.build(|_, _| Ok(()))), Rule::EmptyCommit);
}

#[test]
fn the_largest_steer_fits_the_event_bound_and_reaches_validation() {
    let harness = Harness::new();
    let attachments: Vec<_> = (0..16)
        .map(|n: u8| event_records::AttachmentRef {
            blob: event_records::BlobRef {
                digest: integrity_base::BlobDigest::of(&[n]),
                size: 1,
                media_type: event_records::MediaType::new(format!("a/{}", "b".repeat(125)))
                    .unwrap(),
            },
            name: event_records::AttachmentName::new("n".repeat(255)).unwrap(),
        })
        .collect();
    let event = SteerDelivered {
        turn_id: new_turn_id(1),
        item_id: ItemId::from_bytes([1; 16]),
        message_id: MessageId::from_bytes([1; 16]),
        before_round: 1,
        content: Content::Inline(BoundedText::new("x".repeat(24_576)).unwrap()),
        attachments: BoundedVec::new(attachments).unwrap(),
    };
    // The body bound keeps it under the event limit; validation then decides.
    assert_eq!(rule_of(try_event(&harness, event)), Rule::TurnNotRunning);
}

#[test]
fn placement_of_a_retried_item_supersedes_its_turn_under_the_same_parent() {
    let mut harness = Harness::new();
    let (_, first) = harness.finished_turn();
    let item = harness.enqueue(turn_payload());
    let failed_turn = harness.claim(item);
    harness.complete(
        item,
        hn_code_session::CompletionPath::Failed {
            class: work_queue::FailureClass::Internal,
            message: None,
            detail: None,
        },
    );
    // The terminal row comes from the store in production.
    let failed_row = work_queue::WorkItem::try_from(terminal_parts(&mut harness, item)).unwrap();
    let retry = work_queue::RetryCommand {
        item,
        overrides: None,
    };
    let retry_id = harness.item_id();
    let by = harness.by();
    let mutation = harness
        .session
        .queue()
        .retry(retry_id, &retry, &failed_row, by)
        .unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    let row = harness.session.queue().item(retry_id).unwrap().clone();
    let placement = harness.session.placement(&row).unwrap();
    assert_eq!(placement.parent, Some(first));
    assert_eq!(
        placement.lineage,
        TurnLineage::Retry {
            supersedes: failed_turn,
            retry_of_item: item,
        }
    );
    assert!(placement.branch_start, "the failed turn is the active leaf");
    let turn = harness.claim(retry_id);
    assert_eq!(harness.session.state().tree().active_leaf(), Some(turn));
    assert_eq!(
        harness.session.state().tree().active_path(),
        vec![first, turn]
    );
}

pub fn terminal_parts(harness: &mut Harness, item: ItemId) -> work_queue::WorkItemParts {
    let by = harness.by();
    work_queue::WorkItemParts {
        id: item,
        lane: work_queue::Lane::Turn,
        payload: turn_payload(),
        state: work_queue::ItemState::Failed {
            class: work_queue::FailureClass::Internal,
            message: None,
        },
        position: work_queue::LanePosition::new(1),
        delivery: work_queue::Delivery::NextTurn,
        overrides: work_queue::TurnOverrides::default(),
        retry_of: None,
        revision: work_queue::ItemRevision::INITIAL,
        resources: work_queue::admission_resources(&turn_payload()),
        submitted: by,
        edited: None,
        claimed_at: Some(by.at),
        cancel_requested_at: None,
        finished_at: Some(by.at),
    }
}

#[test]
fn regenerate_reads_the_original_message_and_branches() {
    let mut harness = Harness::new();
    let (_, first) = harness.finished_turn();
    let (_, second) = harness.finished_turn();
    let payload = ItemPayload::Turn(TurnPayload::Regenerate { turn: second });
    let item = harness.enqueue(payload);
    let row = harness.session.queue().item(item).unwrap().clone();
    assert_eq!(
        harness.session.message_source(&row),
        Some(MessageSource::OriginalOf(second))
    );
    let turn = harness.claim(item);
    let tree = harness.session.state().tree();
    assert_eq!(tree.active_path(), vec![first, turn]);
    assert_eq!(tree.siblings(turn), vec![second, turn]);
}

#[test]
fn placement_rejects_a_replaced_turn_that_does_not_exist() {
    let mut harness = Harness::new();
    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate {
        turn: new_turn_id(99),
    }));
    let row = harness.session.queue().item(item).unwrap().clone();
    let error = harness.session.placement(&row).unwrap_err();
    assert_eq!(
        error.kind(),
        ErrorKind::NotFound {
            entity: hn_code_session::SessionEntity::Turn
        }
    );
}
