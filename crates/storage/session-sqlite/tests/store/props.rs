//! End to end: a random commit sequence reloads equal to memory, and rebuild equals incremental.
use event_records::{
    BlockAbortReason, BoundedText, Content, FinishReason, GitRev, RecoveryReason, ToolStatus,
    WorkspaceAction,
};
use hn_code_session_sqlite::SqliteSessionStore;
use proptest::prelude::*;
use session::{
    ActorInstance, ApprovalDecision, BlockAborted, BlockCompleted, Completion, CompletionPath,
    RecoveryInput, ResolvedMessage, Session, SessionDb, SessionStore, StopOrigin, ToolDecision,
    WorkspaceActionEnd, WorkspaceActionFinished, WorkspaceEnd, WorkspacePrepared,
    re_exports::{Actor, AttemptId, ItemId, TurnId},
};
use work_queue::{
    AllowMatcher, AllowRuleSpec, AllowRuleTool, AttemptAction, AttemptState, CommitMessage,
    Delivery, EditCommand, Effect, EnqueueCommand, ExecutionAttempt, FailureClass, InterruptReason,
    ItemPayload, Lane, MessageContent, MoveTo, PolicyRuleChange, ProfileChoice, SetPolicy,
    StopScope, TimeoutChoice, Title, TurnMessage, TurnOverrides, TurnPayload, WorkspacePayload,
};

use crate::{
    rebuild::assert_rebuild_matches,
    support::{Fixture, at, message, project_id, read_effects, turn_payload},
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
    Crash,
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
        1 => Just(Step::Crash),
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
        fixture
            .close_round(turn, round, FinishReason::ToolUse)
            .await;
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
        ApprovalDecision::Approve {
            remember: Some(AllowRuleSpec {
                tool: AllowRuleTool::new("edit").unwrap(),
                effect: Effect::WriteWorkspace,
                matcher: AllowMatcher::Any,
            }),
        }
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
        active_ms: 0,
        wall_ms: 0,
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
        effect: Effect::ReadWorkspace,
        matcher: AllowMatcher::Any,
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
    let item = fixture
        .enqueue(ItemPayload::Workspace(WorkspacePayload::Commit {
            message: CommitMessage::new("save").unwrap(),
        }))
        .await;
    if fixture.session.state().workspace().is_none() {
        let attempt = AttemptId::from_bytes([u8::MAX; 16]);
        let plan = fixture
            .build(|builder, _| {
                builder.attempt_started(ExecutionAttempt {
                    id: attempt,
                    item,
                    action: AttemptAction::WorkspacePrepare,
                    state: AttemptState::Started,
                });
                Ok(())
            })
            .unwrap();
        fixture.commit(plan).await;
        let plan = fixture
            .build(|builder, ids| {
                use session::IdSource;
                builder.event(
                    ids.event_id()?,
                    Actor::Master,
                    WorkspacePrepared {
                        project_id: project_id(),
                        branch: BoundedText::new("hn-code/x").unwrap(),
                        base_revision: GitRev::new("a".repeat(40)).unwrap(),
                        attempt_id: attempt,
                    },
                )?;
                Ok(())
            })
            .unwrap();
        fixture.commit(plan).await;
    }
    let id = fixture.fresh();
    let now = fixture.now();
    let plan = fixture
        .session
        .claim_workspace_action(
            item,
            AttemptId::from_bytes([id; 16]),
            BoundedText::new("commit").unwrap(),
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
        action: WorkspaceAction::Commit,
        end,
        exit_code: Some(0),
        revision_before: None,
        revision_after: Some(GitRev::new("b".repeat(40)).unwrap()),
        output: None,
        output_preview: BoundedText::default(),
        diff: None,
        duration_ms: 1,
    };
    let now = fixture.now();
    let plan = fixture
        .session
        .finish_workspace_action(WorkspaceEnd { event, stop: None }, now, &mut fixture.ids)
        .unwrap();
    fixture.commit(plan).await;
}

/// Starts a tool, then reopens the store as a crashed actor would and recovers.
async fn run_crash(fixture: &mut Fixture) {
    let (_, turn) = fixture.start_turn().await;
    let round = fixture.open_round(turn).await;
    let id = fixture.fresh();
    let call = fixture
        .request_tool(turn, round, id, read_effects(), ToolDecision::AutoAllowed)
        .await;
    fixture.start_tool(turn, call, id).await;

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
    assert_eq!(snapshot.attempts.len(), 1);
    let attempts = snapshot.attempts.clone();
    let session =
        Session::restore(snapshot, session::re_exports::QueueLimits::default(), 64).unwrap();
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
    fixture.session = next;
    fixture.lease = lease;
    drop(db);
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
        Step::Crash => run_crash(fixture).await,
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
            assert_rebuild_matches(&fixture).await;
        });
    }
}
