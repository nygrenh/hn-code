//! End to end: a random commit sequence reloads equal to memory, and rebuild equals incremental.
use crate::support::command_payload;
use event_records::{BlockAbortReason, BoundedText, Content, RecoveryReason, ToolStatus};
use hn_code_session_sqlite::SqliteSessionStore;
use proptest::prelude::*;
use session::{
    ActorInstance, ApprovalDecision, BlockAborted, BlockCompleted, Completion, CompletionPath,
    PlanChoice, RecoveryInput, ResolvedMessage, RootPlace, Session, SessionDb, SessionStore,
    StopOrigin, ToolDecision, WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceEnd,
    re_exports::{ApprovalId, AttemptId, ItemId, PlanId, ToolCallId, TurnId},
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, Delivery, EditCommand, Effect, EnqueueCommand,
    FailureClass, InterruptReason, ItemPayload, Lane, MessageContent, MoveTo, PlanNote, PlanStart,
    PolicyRuleChange, ProfileChoice, SetPolicy, StopScope, TimeoutChoice, Title, TurnMessage,
    TurnOverrides, TurnPayload,
};

use crate::{
    rebuild::assert_rebuild_matches,
    roots::before,
    support::{Fixture, at, message, read_effects, turn_payload},
};

#[derive(Clone, Debug)]
enum Step {
    Turn,
    Fail,
    Regenerate(usize),
    Edit(usize),
    Switch(usize),
    Rounds(u8),
    Approval(bool),
    Stop,
    Title,
    Policy,
    Steer,
    Reorder,
    Workspace(u8),
    Children(u8),
    Crash(u8, u8),
    Summary(usize),
    MidSummary(u8, usize),
    /// A summary that a crash interrupts, or that fails.
    LostSummary(bool),
    Select(usize),
    Plan(Option<PlanStart>, bool),
    Accept(usize, PlanStart),
    Reject(usize),
}

fn plan_start() -> impl Strategy<Value = PlanStart> {
    prop_oneof![Just(PlanStart::Continue), Just(PlanStart::Fresh)]
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        3 => Just(Step::Turn),
        1 => Just(Step::Fail),
        1 => any::<usize>().prop_map(Step::Regenerate),
        1 => any::<usize>().prop_map(Step::Edit),
        1 => any::<usize>().prop_map(Step::Switch),
        1 => (1u8..3).prop_map(Step::Rounds),
        1 => any::<bool>().prop_map(Step::Approval),
        1 => Just(Step::Stop),
        1 => Just(Step::Title),
        1 => Just(Step::Policy),
        1 => Just(Step::Steer),
        1 => Just(Step::Reorder),
        1 => (0u8..3).prop_map(Step::Workspace),
        2 => any::<u8>().prop_map(Step::Children),
        2 => (any::<u8>(), 0u8..9).prop_map(|(mask, cut)| Step::Crash(mask, cut)),
        2 => any::<usize>().prop_map(Step::Summary),
        2 => (0u8..3, any::<usize>()).prop_map(|(rounds, at)| Step::MidSummary(rounds, at)),
        1 => any::<bool>().prop_map(Step::LostSummary),
        2 => any::<usize>().prop_map(Step::Select),
        3 => (proptest::option::of(plan_start()), any::<bool>()).prop_map(|(it, ok)| Step::Plan(it, ok)),
        1 => (any::<usize>(), plan_start()).prop_map(|(index, start)| Step::Accept(index, start)),
        1 => any::<usize>().prop_map(Step::Reject),
    ]
}

fn pick(fixture: &Fixture, index: usize) -> Option<TurnId> {
    let turns: Vec<_> = fixture
        .session
        .state()
        .tree()
        .turns()
        .map(|turn| turn.turn_id)
        .collect();
    if turns.is_empty() {
        None
    } else {
        Some(turns[index % turns.len()])
    }
}

fn edited() -> TurnMessage {
    TurnMessage::new(MessageContent::inline("edited").unwrap(), Vec::new()).unwrap()
}

async fn run_turn_items(fixture: &mut Fixture, payload: ItemPayload) {
    let item = fixture.enqueue(payload).await;
    fixture.claim(item).await;
    fixture.complete(item, CompletionPath::Completed).await;
}

async fn run_rounds(fixture: &mut Fixture, rounds: u8) {
    let (item, turn) = fixture.start_turn().await;
    for n in 0..rounds {
        let round = fixture.open_round(turn).await;
        let id = fixture.fresh();
        let block = fixture.open_block(turn, round, id, u32::from(n)).await;
        if n % 2 == 0 {
            fixture
                .event(BlockCompleted {
                    turn_id: turn,
                    block_id: block,
                    content: Content::Inline(BoundedText::new("text").unwrap()),
                    partial: false,
                })
                .await;
        } else {
            fixture
                .event(BlockAborted {
                    turn_id: turn,
                    block_id: block,
                    reason: BlockAbortReason::ProviderError,
                })
                .await;
        }
        let id = fixture.fresh();
        let call = fixture
            .request_tool(turn, round, id, read_effects(), ToolDecision::AutoAllowed)
            .await;
        fixture.start_tool(turn, call, id).await;
        fixture.assert_reloads().await;
        fixture.finish_tool(turn, call, ToolStatus::Ok).await;
        fixture.finish_parent(turn).await;
    }
    fixture.assert_reloads().await;
    fixture.complete(item, CompletionPath::Completed).await;
}

async fn run_approval(fixture: &mut Fixture, approve: bool) {
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let id = fixture.fresh();
    let approval = fixture.pending_approval(turn, round, id).await;
    fixture.assert_reloads().await;
    let decision = if approve {
        ApprovalDecision::Approve { remember: None }
    } else {
        ApprovalDecision::Deny { reason: None }
    };
    let by = fixture.by();
    let plan = fixture
        .session
        .respond_approval(approval, &decision, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    fixture.complete(item, CompletionPath::Completed).await;
}

async fn run_stop(fixture: &mut Fixture) {
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let id = fixture.fresh();
    fixture.pending_approval(turn, round, id).await;
    let queued = fixture.enqueue(turn_payload()).await;
    let stop_item = fixture.item_id();
    let by = fixture.by();
    let plan = fixture
        .session
        .stop(stop_item, StopScope::Everything, by, None, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
    fixture.assert_reloads().await;
    assert!(fixture.session.queue().item(queued).is_none());
    let completion = Completion {
        item,
        path: CompletionPath::Stopped {
            drain_timeout: false,
        },
        stop: Some(StopOrigin {
            stop_item,
            by: by.by,
        }),
        open_blocks: Vec::new(),
        spools: Vec::new(),
        active_ms: 0,
        wall_ms: 0,
        changes: None,
        cleanup_incomplete: false,
        at: fixture.now(),
    };
    let plan = fixture
        .session
        .complete_turn(completion, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
}

async fn run_policy(fixture: &mut Fixture) {
    let removable: Option<_> = fixture
        .session
        .state()
        .policy()
        .rules()
        .next()
        .map(|r| r.id);
    let mut rules = vec![PolicyRuleChange::Add(AllowRuleSpec {
        tool: AllowRuleTool::new("*").unwrap(),
        effect: Effect::RunProcess,
        matcher: AllowMatcher::Any,
        environment: None,
    })];
    rules.extend(removable.map(PolicyRuleChange::Remove));
    let policy = SetPolicy::new(
        None,
        ProfileChoice::Keep,
        TimeoutChoice::Set(work_queue::ApprovalTimeout::from_millis(60_000).unwrap()),
        rules,
    )
    .unwrap();
    let item = fixture
        .enqueue(ItemPayload::Turn(TurnPayload::SetPolicy(policy)))
        .await;
    let at = fixture.now();
    let plan = fixture
        .session
        .apply_set_policy(item, at, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
}

async fn run_steer(fixture: &mut Fixture) {
    let (item, _) = fixture.start_turn().await;
    let command = EnqueueCommand::new(
        Lane::Turn,
        turn_payload(),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .unwrap();
    for _ in 0..2 {
        let steer = fixture.item_id();
        let plan = fixture.enqueue_plan(steer, &command);
        fixture.commit(plan).await;
    }
    let at = fixture.now();
    let plan = fixture
        .session
        .deliver_steer(
            at,
            &|_| Ok::<ResolvedMessage, _>(message()),
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    let steer = fixture.item_id();
    let plan = fixture.enqueue_plan(steer, &command);
    fixture.commit(plan).await;
    fixture.complete(item, CompletionPath::Completed).await;
    fixture.assert_reloads().await;
    let by = fixture.by();
    let edit = EditCommand::Cancel {
        item: steer,
        expected: None,
    };
    let mutations = fixture.session.queue().edit(&edit, by).unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;
}

async fn run_reorder(fixture: &mut Fixture) {
    let first = fixture.enqueue(turn_payload()).await;
    let second = fixture.enqueue(turn_payload()).await;
    let by = fixture.by();
    let edit = EditCommand::Move {
        item: second,
        expected: fixture.session.queue().item(second).unwrap().revision(),
        to: MoveTo::Head,
    };
    let mutations = fixture.session.queue().edit(&edit, by).unwrap();
    let plan = fixture
        .build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        })
        .unwrap();
    fixture.commit(plan).await;
    fixture.assert_reloads().await;
    for item in [first, second] {
        let by = fixture.by();
        let edit = EditCommand::Cancel {
            item,
            expected: None,
        };
        let mutations = fixture.session.queue().edit(&edit, by).unwrap();
        let plan = fixture
            .build(|builder, _| {
                builder.queue_all(mutations);
                Ok(())
            })
            .unwrap();
        fixture.commit(plan).await;
    }
}

async fn run_workspace(fixture: &mut Fixture, choice: u8) {
    let item = fixture.enqueue(command_payload()).await;
    let id = fixture.fresh();
    let now = fixture.now();
    let plan = fixture
        .session
        .claim_workspace_action(
            item,
            AttemptId::from_bytes([id; 16]),
            BoundedText::new("make").unwrap(),
            now,
            &mut fixture.ids,
        )
        .unwrap();
    fixture.commit(plan).await;
    fixture.assert_reloads().await;
    let end = if choice == 0 {
        WorkspaceActionEnd::Succeeded
    } else {
        WorkspaceActionEnd::Failed {
            class: FailureClass::WorkspaceError,
        }
    };
    let event = WorkspaceActionFinished {
        item_id: item,
        end,
        exit_code: Some(0),
        output: None,
        output_preview: BoundedText::default(),
        duration_ms: 1,
    };
    let now = fixture.now();
    let plan = fixture
        .session
        .finish_workspace_action(WorkspaceEnd { event, stop: None }, now, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
}

/// Runs `cut` facts of a script with two approved writes, interleaved by `mask`.
async fn interleave(fixture: &mut Fixture, mask: u8, cut: u8) -> (ItemId, TurnId, [u8; 2]) {
    let (item, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let ids = [fixture.fresh(), fixture.fresh()];
    let mut phases = [0u8; 2];
    for bit in 0..cut {
        let mut index = usize::from((mask >> bit) & 1);
        if phases[index] == 4 {
            index = 1 - index;
        }
        let id = ids[index];
        let call = ToolCallId::from_bytes([id; 16]);
        match phases[index] {
            0 => {
                fixture.pending_approval(turn, round, id).await;
            }
            1 => {
                let by = fixture.by();
                let approval = ApprovalId::from_bytes([id; 16]);
                let decision = ApprovalDecision::Approve { remember: None };
                let plan = fixture
                    .session
                    .respond_approval(approval, &decision, by, None, &mut fixture.ids)
                    .unwrap();
                fixture.commit(plan).await;
            }
            2 => {
                fixture.start_tool(turn, call, id).await;
            }
            _ => fixture.finish_tool(turn, call, ToolStatus::Ok).await,
        }
        phases[index] += 1;
        fixture.assert_reloads().await;
    }
    (item, turn, phases)
}

async fn run_children(fixture: &mut Fixture, mask: u8) {
    let (item, turn, _) = interleave(fixture, mask, 8).await;
    fixture.finish_parent(turn).await;
    fixture.complete(item, CompletionPath::Completed).await;
}

/// Cuts a script between two commits, then reopens the store as a crashed actor would
/// and recovers.
async fn run_crash(fixture: &mut Fixture, mask: u8, cut: u8) {
    let (_, turn, phases) = interleave(fixture, mask, cut).await;
    let id = fixture.fresh();
    let open = phases.iter().filter(|phase| **phase == 3).count();

    let db = SqliteSessionStore::new()
        .open(&fixture.path, session::OpenMode::Writer)
        .await
        .unwrap();
    let lease = db
        .acquire(ActorInstance::from_bytes([id; 16]), at(fixture.clock))
        .await
        .unwrap();
    assert!(!lease.prior_clean());
    let snapshot = db.load().await.unwrap();
    assert_eq!(
        snapshot.attempts.len(),
        open + usize::from(phases != [0; 2])
    );
    let attempts = snapshot.attempts.clone();
    let session = Session::restore(snapshot, session::re_exports::QueueLimits::default()).unwrap();
    let input = RecoveryInput {
        reason: InterruptReason::Crash,
        recovery_reason: RecoveryReason::Crash,
        prior_fence: lease.fence().get() - 1,
        attempts,
        spools: Vec::new(),
        at: fixture.now(),
    };
    let (commit, next) = session
        .recover(&input, &mut fixture.ids)
        .unwrap()
        .into_parts();
    db.commit(&lease, commit).await.unwrap();
    let closed = db.load().await.unwrap();
    assert!(closed.attempts.is_empty() && closed.running.is_none());
    assert!(next.state().tree().turn(turn).is_some());
    fixture.session = next;
    fixture.lease = lease;
    drop(db);
}

async fn pick_plan(fixture: &Fixture, index: usize) -> Option<PlanId> {
    let plans = fixture.db.load().await.unwrap().plans;
    let picked = index.checked_rem(plans.len())?;
    Some(plans[picked].plan_id)
}

/// Accepts `plan` if the session allows it, and carries it out.
async fn run_plan(fixture: &mut Fixture, plan: PlanId, start: PlanStart, succeeds: bool) {
    let choice = PlanChoice::Accept {
        start,
        note: Some(PlanNote::new("be quick").unwrap()),
    };
    let Ok(commit) = fixture.answer(plan, choice) else {
        return;
    };
    fixture.commit(commit).await;
    let item = fixture.session.queue().lane_items(&Lane::Turn)[0].id();
    fixture.assert_reloads().await;
    let turn = fixture.carry_out(item).await;
    fixture.assert_reloads().await;
    fixture.run_rounds(turn, 1).await;
    let path = if succeeds {
        CompletionPath::Completed
    } else {
        CompletionPath::Failed {
            class: FailureClass::ProviderUnavailable,
            message: None,
            detail: None,
        }
    };
    fixture.complete(item, path).await;
}

async fn apply_step(fixture: &mut Fixture, step: Step) {
    match step {
        Step::Turn => {
            let (item, _) = fixture.start_turn().await;
            fixture.complete(item, CompletionPath::Completed).await;
        }
        Step::Fail => {
            let (item, _) = fixture.start_turn().await;
            let path = CompletionPath::Failed {
                class: FailureClass::ProviderUnavailable,
                message: Some(work_queue::FailureMessage::truncated("down")),
                detail: None,
            };
            fixture.complete(item, path).await;
        }
        Step::Regenerate(index) => {
            if let Some(turn) = pick(fixture, index) {
                let payload = ItemPayload::Turn(TurnPayload::Regenerate { turn });
                run_turn_items(fixture, payload).await;
            }
        }
        Step::Edit(index) => {
            if let Some(turn) = pick(fixture, index) {
                let payload = ItemPayload::Turn(TurnPayload::EditAndResend {
                    turn,
                    message: edited(),
                });
                run_turn_items(fixture, payload).await;
            }
        }
        Step::Switch(index) => {
            if let Some(leaf) = pick(fixture, index) {
                let item = fixture
                    .enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }))
                    .await;
                let at = fixture.now();
                let plan = fixture
                    .session
                    .apply_set_active_branch(item, at, &mut fixture.ids)
                    .unwrap();
                fixture.commit(plan).await;
            }
        }
        Step::Rounds(rounds) => run_rounds(fixture, rounds).await,
        Step::Approval(approve) => run_approval(fixture, approve).await,
        Step::Stop => run_stop(fixture).await,
        Step::Title => {
            let item: ItemId = fixture.item_id();
            let by = fixture.by();
            let title = Title::new("renamed").unwrap();
            let plan = fixture
                .session
                .set_title(item, title, by, None, &mut fixture.ids)
                .unwrap();
            fixture.commit(plan).await;
        }
        Step::Policy => run_policy(fixture).await,
        Step::Steer => run_steer(fixture).await,
        Step::Reorder => run_reorder(fixture).await,
        Step::Workspace(choice) => run_workspace(fixture, choice).await,
        Step::Children(mask) => run_children(fixture, mask).await,
        Step::Crash(mask, cut) => run_crash(fixture, mask, cut).await,
        Step::Summary(choice) => {
            if let Some(leaf) = fixture.session.state().tree().active_leaf() {
                fixture
                    .any_summary(RootPlace::AfterTurn(leaf), choice)
                    .await;
            }
        }
        Step::MidSummary(rounds, choice) => {
            let (item, turn) = fixture.start_turn().await;
            fixture.run_rounds(turn, rounds.into()).await;
            let place = before(turn, u32::from(rounds) + 1);
            fixture.any_summary(place, choice).await;
            fixture.assert_reloads().await;
            fixture.run_rounds(turn, 1).await;
            fixture.complete(item, CompletionPath::Completed).await;
        }
        Step::LostSummary(crash) => {
            if fixture.session.state().tree().active_leaf().is_some() {
                fixture.lost_summary(crash).await;
            }
        }
        Step::Select(choice) => fixture.any_selection(choice).await,
        Step::Plan(start, succeeds) => {
            let (_, plan) = fixture.plan_turn().await;
            fixture.assert_reloads().await;
            if let Some(start) = start {
                run_plan(fixture, plan, start, succeeds).await;
            }
        }
        Step::Accept(index, start) => {
            if let Some(plan) = pick_plan(fixture, index).await {
                run_plan(fixture, plan, start, true).await;
            }
        }
        Step::Reject(index) => {
            if let Some(plan) = pick_plan(fixture, index).await
                && let Ok(commit) = fixture.answer(plan, PlanChoice::Reject)
            {
                fixture.commit(commit).await;
            }
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(12))]

    #[test]
    fn a_random_commit_sequence_reloads_equal_and_rebuilds_equal(
        steps in proptest::collection::vec(step(), 1..10)
    ) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_time()
            .build()
            .unwrap();
        runtime.block_on(async {
            let mut fixture = Fixture::new().await;
            for step in steps {
                apply_step(&mut fixture, step).await;
                fixture.assert_reloads().await;
            }
            fixture.db.verify_chain().await.unwrap();
            fixture.assert_reads_match_a_full_walk().await;
            assert_rebuild_matches(&fixture).await;
        });
    }
}
