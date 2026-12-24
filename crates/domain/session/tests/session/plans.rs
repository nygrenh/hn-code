//! Plans: who may propose one, what may be answered, and what the answer starts.

use event_records::{BoundedText, Content, EventKind as K, ToolStatus};
use hn_code_session::{
    ActorKey, CommandKindText, CommitBuilder, CompletionPath, ConflictCurrent, Error, ErrorKind,
    IdSource, IdempotencyOutcome, IdempotencyRecord, IdempotencyRef, MAX_PLAN_BYTES,
    MAX_PLAN_TITLE_BYTES, ModelChoice, PlanAnswer, PlanChoice, PlanConflict, PlanDecided,
    PlanDecision, PlanDraft, PlanProposed, PlanStanding, PlannedCommit, ResolvedMessage,
    SessionEntity, SessionState, ToolCallCompleted, ValidationRule as Rule, plan_digest,
    re_exports::{Actor, IdempotencyKey, ItemId, Mode, PlanId, PlanStart, TurnId},
};
use proptest::prelude::*;
use work_queue::{
    CarryOutPlan, EditCommand, FinishOutcome, ItemPayload, MoveTo, PlanNote, ProfileChoice,
    SetPolicy, TimeoutChoice, TurnOverrides, TurnPayload,
};

use crate::{
    fixtures::{
        Harness, device, master_id, read_effects, rule_of, seed, tool_completed, turn_payload,
    },
    projection::assert_consistent,
    rows::{kinds, typed},
};

pub fn work(plan: PlanId, leaf: TurnId, start: PlanStart) -> ItemPayload {
    ItemPayload::Turn(TurnPayload::CarryOutPlan(CarryOutPlan {
        plan,
        leaf,
        start,
        note: None,
    }))
}

fn draft(text: &str) -> PlanDraft {
    PlanDraft::new("Add retry", text).unwrap()
}

fn accept(start: PlanStart) -> PlanChoice {
    PlanChoice::Accept { start, note: None }
}

fn in_mode(mode: Mode) -> TurnOverrides {
    TurnOverrides {
        profile: None,
        mode: Some(mode),
    }
}

fn switch_mode(mode: Mode) -> ItemPayload {
    let change = SetPolicy::new(
        Some(mode),
        ProfileChoice::Keep,
        TimeoutChoice::Keep,
        Vec::new(),
    );
    ItemPayload::Turn(TurnPayload::SetPolicy(change.unwrap()))
}

fn plan_conflict<T: std::fmt::Debug>(result: Result<T, Error>) -> PlanConflict {
    match result.unwrap_err().kind() {
        ErrorKind::Conflict {
            entity: SessionEntity::Plan,
            current: ConflictCurrent::Plan(reason),
            ..
        } => reason,
        other => panic!("expected a plan conflict, got {other:?}"),
    }
}

impl Harness {
    /// Starts a turn in "Plan first".
    fn planning(&mut self) -> (ItemId, TurnId) {
        let item = self.enqueue_with(turn_payload(), in_mode(Mode::Plan));
        let turn = self.claim(item);
        (item, turn)
    }

    /// The end of the open script `turn` runs.
    fn script_end(&mut self, turn: TurnId, status: ToolStatus) -> ToolCallCompleted {
        let round = match self.session.state().running().unwrap().open_round() {
            Some(round) => round,
            None if self.session.state().running().unwrap().tools().is_empty() => {
                self.open_round(turn)
            }
            None => self.session.state().running().unwrap().rounds(),
        };
        let call = self.ensure_parent(turn, round);
        let mut end = tool_completed(turn, call, status);
        let run = self.session.state().running().unwrap();
        end.child_digest = Some(run.tools()[&call].digest.clone());
        end
    }

    /// Plans the success of a script that proposed `draft`.
    fn propose(&mut self, turn: TurnId, draft: PlanDraft) -> Result<PlannedCommit, Error> {
        let end = self.script_end(turn, ToolStatus::Ok);
        let event = self
            .session
            .plan_proposed(end.tool_call_id, draft, &mut self.ids)
            .unwrap();
        self.with_plan(event, Some(end))
    }

    fn with_plan(
        &mut self,
        event: PlanProposed,
        end: Option<ToolCallCompleted>,
    ) -> Result<PlannedCommit, Error> {
        self.build(|builder, ids| {
            builder.event(ids.event_id()?, Actor::Master, event)?;
            if let Some(end) = end {
                builder.event(ids.event_id()?, Actor::Master, end)?;
            }
            Ok(())
        })
    }

    /// Commits a plan in the running turn and returns it.
    fn proposed(&mut self, turn: TurnId) -> PlanId {
        let commit = self.propose(turn, draft("the plan")).unwrap();
        let commit = self.commit(commit);
        let round = self.session.state().running().unwrap().rounds();
        self.event(hn_code_session::RoundAdmissionClosed {
            turn_id: turn,
            round,
            admission: event_records::RoundAdmission {
                admitted: 1,
                cutoff: None,
            },
        });
        match typed(&commit.events()[0].record) {
            hn_code_session::SessionEvent::PlanProposed(event) => event.plan_id,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    /// A finished turn that proposed one plan.
    pub fn plan_turn(&mut self) -> (TurnId, PlanId) {
        let (item, turn) = self.planning();
        let plan = self.proposed(turn);
        self.run_rounds(turn, 1);
        self.complete(item, CompletionPath::Completed);
        (turn, plan)
    }

    pub fn answer(&mut self, plan: PlanId, choice: PlanChoice) -> Result<PlannedCommit, Error> {
        let leaf = self.session.state().tree().active_leaf().unwrap();
        self.answer_at(plan, leaf, choice).1
    }

    fn answer_at(
        &mut self,
        plan: PlanId,
        expected_leaf: TurnId,
        choice: PlanChoice,
    ) -> (ItemId, Result<PlannedCommit, Error>) {
        let answer = PlanAnswer {
            plan,
            expected_leaf,
            choice,
        };
        let item = self.item_id();
        let by = self.by();
        let result = self
            .session
            .respond_plan(&answer, item, by, None, &mut self.ids);
        (item, result)
    }

    /// Accepts `plan` after the active leaf and returns the queued work.
    pub fn accept(&mut self, plan: PlanId, start: PlanStart) -> ItemId {
        let leaf = self.session.state().tree().active_leaf().unwrap();
        let (item, commit) = self.answer_at(plan, leaf, accept(start));
        self.commit(commit.unwrap());
        item
    }

    fn standing(&self, plan: PlanId) -> Option<PlanStanding> {
        let standing = self.session.plan_standing(plan);
        let waiting = self.session.waiting_plan().map(|head| head.plan_id);
        assert_eq!(
            waiting == Some(plan),
            standing == Some(PlanStanding::Proposed)
        );
        standing
    }

    fn switch_to(&mut self, leaf: TurnId) {
        let item = self.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }));
        self.apply_switch(item);
    }

    fn apply_switch(&mut self, item: ItemId) {
        let at = self.now();
        let plan = self
            .session
            .apply_set_active_branch(item, at, &mut self.ids)
            .unwrap();
        self.commit(plan);
    }

    fn cancel(&mut self, item: ItemId) {
        let by = self.by();
        let command = EditCommand::Cancel {
            item,
            expected: None,
        };
        let mutations = self.session.queue().edit(&command, by).unwrap();
        let plan = self.build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        });
        self.commit(plan.unwrap());
    }

    fn move_to_head(&mut self, item: ItemId) {
        let by = self.by();
        let expected = self.session.queue().item(item).unwrap().revision();
        let command = EditCommand::Move {
            item,
            expected,
            to: MoveTo::Head,
        };
        let mutations = self.session.queue().edit(&command, by).unwrap();
        let plan = self.build(|builder, _| {
            builder.queue_all(mutations);
            Ok(())
        });
        self.commit(plan.unwrap());
    }

    fn mode(&self) -> Mode {
        self.session.state().policy().mode()
    }

    /// Runs one round of the running turn and completes it.
    fn finish(&mut self, item: ItemId, turn: TurnId) {
        self.run_rounds(turn, 1);
        self.complete(item, CompletionPath::Completed);
    }
}

#[test]
fn a_plan_is_stored_with_the_success_of_its_script() {
    let mut harness = Harness::new();
    let (_, turn) = harness.planning();
    let commit = harness.propose(turn, draft("the plan")).unwrap();
    let commit = harness.commit(commit);
    assert_eq!(kinds(&commit), [K::PLAN_PROPOSED, K::TOOL_CALL_COMPLETED]);
    let row = harness.rows.plans.values().next().unwrap();
    assert_eq!((row.turn_id, row.revises), (turn, None));
    assert_eq!(
        (row.draft.title(), row.draft.body()),
        ("Add retry", "the plan")
    );
    assert_consistent(&harness);
}

#[test]
fn a_plan_needs_the_success_of_its_script_next() {
    let mut harness = Harness::new();
    let (_, turn) = harness.planning();
    let good = harness.script_end(turn, ToolStatus::Ok);
    let failed = ToolCallCompleted {
        status: ToolStatus::Error,
        ..good.clone()
    };
    let event = harness
        .session
        .plan_proposed(good.tool_call_id, draft("a"), &mut harness.ids)
        .unwrap();
    for end in [None, Some(failed)] {
        let result = harness.with_plan(event.clone(), end);
        assert_eq!(rule_of(result), Rule::PlanWithoutScript);
    }
    // A second plan of the same script is not the script's success either.
    let second = harness
        .session
        .plan_proposed(good.tool_call_id, draft("b"), &mut harness.ids)
        .unwrap();
    let result = harness.build(|builder, ids| {
        builder.event(ids.event_id()?, Actor::Master, event)?;
        builder.event(ids.event_id()?, Actor::Master, second)?;
        builder.event(ids.event_id()?, Actor::Master, good)?;
        Ok(())
    });
    assert_eq!(rule_of(result), Rule::PlanWithoutScript);
    assert!(harness.rows.plans.is_empty());
}

#[test]
fn a_plan_outside_plan_first_is_refused() {
    for mode in [Mode::Ask, Mode::Agent] {
        let mut harness = Harness::new();
        let item = harness.enqueue_with(turn_payload(), in_mode(mode));
        let turn = harness.claim(item);
        let result = harness.propose(turn, draft("the plan"));
        assert_eq!(rule_of(result), Rule::PlanOutsidePlanMode, "{mode}");
    }
}

#[test]
fn a_plan_with_a_used_id_a_wrong_version_or_a_busy_script_is_refused() {
    let mut harness = Harness::new();
    let (_, first) = harness.plan_turn();
    let (_, turn) = harness.planning();
    let end = harness.script_end(turn, ToolStatus::Ok);
    let good = harness
        .session
        .plan_proposed(end.tool_call_id, draft("a"), &mut harness.ids)
        .unwrap();
    assert_eq!(good.revises, Some(first));
    let used = PlanProposed {
        plan_id: first,
        ..good.clone()
    };
    let result = harness.with_plan(used, Some(end.clone()));
    assert_eq!(rule_of(result), Rule::DuplicatePlan);
    let unversioned = PlanProposed {
        revises: None,
        ..good.clone()
    };
    let result = harness.with_plan(unversioned, Some(end.clone()));
    assert_eq!(rule_of(result), Rule::PlanMismatch);
    let round = harness.session.state().running().unwrap().rounds();
    let decision = hn_code_session::ToolDecision::AutoAllowed;
    harness.request_tool(turn, round, 1, read_effects(), decision);
    let result = harness.with_plan(good, Some(end));
    assert_eq!(rule_of(result), Rule::InvalidToolCallState);
}

#[test]
fn a_plan_has_a_title_and_a_text_within_their_bounds() {
    let largest = "x".repeat(MAX_PLAN_BYTES);
    let title = "t".repeat(MAX_PLAN_TITLE_BYTES);
    PlanDraft::new(&title, &largest).unwrap();
    let field = |title: &str, body: &str| match PlanDraft::new(title, body).unwrap_err().kind() {
        ErrorKind::InvalidValue { field } => field,
        other => panic!("{other:?}"),
    };
    assert_eq!(field(&title, &format!("{largest}x")), "plan");
    assert_eq!(field(&format!("{title}t"), &largest), "plan_title");
    assert_eq!(field(" \n", "body"), "plan_title");
    assert_eq!(field("title", " \n"), "plan");
    let shown = format!("{:?}", draft("secret words"));
    assert!(
        !shown.contains("secret") && !shown.contains("retry"),
        "{shown}"
    );
}

#[test]
fn the_largest_plan_and_title_fit_in_one_event() {
    let mut harness = Harness::new();
    let (_, turn) = harness.planning();
    let draft = PlanDraft::new(
        &"t".repeat(MAX_PLAN_TITLE_BYTES),
        &"x".repeat(MAX_PLAN_BYTES),
    );
    let commit = harness.propose(turn, draft.unwrap()).unwrap();
    harness.commit(commit);
    assert_consistent(&harness);
}

/// The table of the design: every standing, seen from the active branch.
#[test]
fn a_plan_stands_where_the_active_branch_puts_it() {
    use PlanStanding::{Accepted, Proposed, Rejected, Superseded};
    let mut harness = Harness::new();
    assert_eq!(harness.standing(PlanId::from_bytes([9; 16])), None);
    let (first, one) = harness.plan_turn();
    assert_eq!(harness.standing(one), Some(Proposed));
    harness.turn_of(1);
    assert_eq!(
        harness.standing(one),
        Some(Proposed),
        "talking changes nothing"
    );

    let rejected = harness.answer(one, PlanChoice::Reject).unwrap();
    harness.commit(rejected);
    assert_eq!(harness.standing(one), Some(Rejected));

    let item = harness.accept(one, PlanStart::Continue);
    assert_eq!(harness.standing(one), Some(Accepted), "its start waits");
    harness.cancel(item);
    assert_eq!(harness.standing(one), Some(Proposed), "its start is gone");

    let item = harness.accept(one, PlanStart::Continue);
    let turn = harness.claim(item);
    assert_eq!(harness.standing(one), Some(Accepted), "it runs");
    harness.finish(item, turn);
    harness.turn_of(1);
    assert_eq!(harness.standing(one), Some(Accepted), "it ran");

    let (second, two) = harness.plan_turn();
    assert_eq!(harness.standing(one), Some(Superseded { by: two }));
    assert_eq!(harness.rows.plans[&two].revises, None, "one was done");
    let (_, three) = harness.plan_turn();
    assert_eq!(harness.standing(two), Some(Superseded { by: three }));
    assert_eq!(harness.rows.plans[&three].revises, Some(two));

    harness.switch_to(second);
    assert_eq!(harness.standing(two), Some(Proposed));
    assert_eq!(harness.standing(three), None, "off this branch");
    harness.switch_to(first);
    assert_eq!(harness.standing(one), Some(Proposed), "the work is off it");
    assert_consistent(&harness);
}

#[test]
fn two_branches_may_revise_the_same_plan() {
    let mut harness = Harness::new();
    let (first, one) = harness.plan_turn();
    let (_, left) = harness.plan_turn();
    harness.switch_to(first);
    let (_, right) = harness.plan_turn();
    for plan in [left, right] {
        assert_eq!(harness.rows.plans[&plan].revises, Some(one));
    }
    assert_eq!(harness.standing(right), Some(PlanStanding::Proposed));
    assert_eq!(harness.standing(left), None);
    let result = harness.answer(left, accept(PlanStart::Fresh));
    assert_eq!(plan_conflict(result), PlanConflict::LeafMoved);
    assert_consistent(&harness);
}

#[test]
fn accepting_decides_switches_the_mode_and_queues_the_work_together() {
    let mut plan_first = seed();
    plan_first.mode = Mode::Plan;
    let mut harness = Harness::with_seed(&plan_first);
    let (leaf, plan) = harness.plan_turn();
    let answer = PlanAnswer {
        plan,
        expected_leaf: leaf,
        choice: PlanChoice::Accept {
            start: PlanStart::Continue,
            note: Some(PlanNote::new("mind the tests").unwrap()),
        },
    };
    let (item, by) = (harness.item_id(), harness.by());
    let record = IdempotencyRecord {
        reference: IdempotencyRef {
            actor_key: ActorKey::of(by.by, master_id()),
            key: IdempotencyKey::from_bytes([1; 16]),
        },
        command_kind: CommandKindText::DecidePlan,
        digest: plan_digest(&answer),
        item_id: Some(item),
        outcome: IdempotencyOutcome::new(Vec::new()).unwrap(),
        created_at: by.at,
    };
    let commit = harness
        .session
        .respond_plan(&answer, item, by, Some(record), &mut harness.ids)
        .unwrap();
    let commit = harness.commit(commit);
    assert_eq!(kinds(&commit), [K::PLAN_DECIDED, K::POLICY_SET]);
    assert!(commit.idempotency().is_some());
    assert_eq!(harness.mode(), Mode::Agent);
    let decision = harness.rows.decisions[0];
    assert_eq!((decision.leaf, decision.decided_by), (leaf, device()));
    let row = harness.session.queue().item(item).unwrap();
    assert_eq!(row.overrides(), in_mode(Mode::Agent));
    assert_eq!(row.submitted(), by);

    let turn = harness.claim(item);
    let row = &harness.rows.turns[&turn];
    assert_eq!((row.mode, row.plan_id), (Mode::Agent, Some(plan)));
    let message = harness.rows.messages.values().last().unwrap();
    let note = Content::Inline(BoundedText::new("mind the tests").unwrap());
    assert_eq!(message.content, note);
    assert_consistent(&harness);
}

#[test]
fn a_session_in_do_the_work_keeps_its_policy() {
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let commit = harness.answer(plan, accept(PlanStart::Fresh)).unwrap();
    let commit = harness.commit(commit);
    assert_eq!(kinds(&commit), [K::PLAN_DECIDED]);
}

#[test]
fn a_second_answer_gets_the_first_one() {
    let mut harness = Harness::new();
    let (leaf, plan) = harness.plan_turn();
    let item = harness.accept(plan, PlanStart::Continue);
    let first = PlanConflict::Decided;
    let choices = [
        accept(PlanStart::Continue),
        accept(PlanStart::Fresh),
        PlanChoice::Reject,
    ];
    let refused = |harness: &mut Harness| {
        for choice in choices.clone() {
            assert_eq!(
                plan_conflict(harness.answer_at(plan, leaf, choice).1),
                first
            );
        }
    };
    refused(&mut harness);
    let turn = harness.claim(item);
    refused(&mut harness);
    harness.finish(item, turn);
    refused(&mut harness);
}

#[test]
fn a_rejected_plan_can_be_accepted_but_not_rejected_again() {
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let rejected = harness.answer(plan, PlanChoice::Reject).unwrap();
    let commit = harness.commit(rejected);
    assert_eq!(kinds(&commit), [K::PLAN_DECIDED]);
    assert!(harness.session.queue().items().next().is_none());
    let again = harness.answer(plan, PlanChoice::Reject);
    let first = PlanConflict::Decided;
    assert_eq!(plan_conflict(again), first);
    harness.accept(plan, PlanStart::Fresh);
    assert_consistent(&harness);
}

#[test]
fn an_answer_to_an_old_or_busy_conversation_is_refused() {
    let mut harness = Harness::new();
    let (leaf, one) = harness.plan_turn();
    let unknown = harness.answer(PlanId::from_bytes([9; 16]), PlanChoice::Reject);
    let entity = SessionEntity::Plan;
    assert_eq!(unknown.unwrap_err().kind(), ErrorKind::NotFound { entity });

    let waiting = harness.enqueue(turn_payload());
    for choice in [accept(PlanStart::Continue), PlanChoice::Reject] {
        let busy = harness.answer(one, choice);
        assert_eq!(plan_conflict(busy), PlanConflict::LaneNotEmpty);
    }
    let turn = harness.claim(waiting);
    let busy = harness.answer_at(one, leaf, PlanChoice::Reject).1;
    assert_eq!(plan_conflict(busy), PlanConflict::TurnRunning);
    harness.finish(waiting, turn);
    for choice in [accept(PlanStart::Continue), PlanChoice::Reject] {
        let moved = harness.answer_at(one, leaf, choice).1;
        assert_eq!(plan_conflict(moved), PlanConflict::LeafMoved);
    }
    harness.plan_turn();
    let old = harness.answer(one, accept(PlanStart::Continue));
    assert_eq!(plan_conflict(old), PlanConflict::Superseded);
}

#[test]
fn a_mode_change_moved_ahead_does_not_reach_the_work() {
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let work = harness.accept(plan, PlanStart::Continue);
    let change = harness.enqueue(switch_mode(Mode::Ask));
    harness.move_to_head(change);
    let at = harness.now();
    let applied = harness
        .session
        .apply_set_policy(change, at, &mut harness.ids);
    harness.commit(applied.unwrap());
    let turn = harness.claim(work);
    assert_eq!(harness.rows.turns[&turn].mode, Mode::Agent);
    assert_eq!(harness.mode(), Mode::Ask, "the session's mode as asked");
}

#[test]
fn a_branch_change_moved_ahead_leaves_the_plan_open() {
    for start in PlanStart::ALL {
        let mut harness = Harness::new();
        let first = harness.turn_of(1);
        let (leaf, plan) = harness.plan_turn();
        let work = harness.accept(plan, *start);
        let switch = harness.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch {
            leaf: first,
        }));
        harness.move_to_head(switch);
        harness.apply_switch(switch);
        let claim = harness.turn_claim(work);
        let refused = harness.session.claim_turn(claim, &mut harness.ids);
        assert_eq!(plan_conflict(refused), PlanConflict::LeafMoved);

        let by = harness.by();
        let outcome = FinishOutcome::Failed {
            class: work_queue::FailureClass::Rejected,
            message: None,
        };
        let queue = harness.session.queue();
        let failed = queue.claim_and_finish(work, outcome, by).unwrap();
        let commit = harness.build(|builder, _| {
            builder.queue_all(failed);
            Ok(())
        });
        harness.commit(commit.unwrap());
        harness.switch_to(leaf);
        assert_eq!(harness.standing(plan), Some(PlanStanding::Proposed));
        harness.accept(plan, *start);
        assert_consistent(&harness);
    }
}

#[test]
fn a_plan_can_be_carried_out_again_from_where_it_was_made() {
    let mut harness = Harness::new();
    let (leaf, plan) = harness.plan_turn();
    let item = harness.accept(plan, PlanStart::Continue);
    let here = harness.claim(item);
    harness.finish(item, here);
    harness.switch_to(leaf);
    let (item, fresh, root) = harness.start_fresh(plan);
    assert_eq!(harness.rows.turns[&fresh].parent_turn_id, Some(leaf));
    assert_eq!(harness.in_effect(here), None);
    harness.finish(item, fresh);

    // An ordinary message after the planning turn still reads the discussion.
    harness.switch_to(leaf);
    let talk = harness.turn_of(1);
    let row = &harness.rows.turns[&talk];
    assert_eq!((row.entry.root, row.plan_id), (None, None));
    assert_eq!(harness.in_effect(fresh), Some(root));
    assert_consistent(&harness);
}

#[test]
fn a_start_without_a_model_is_stored_whole_and_retried_as_accepted() {
    for start in PlanStart::ALL {
        let mut harness = Harness::new();
        let (leaf, plan) = harness.plan_turn();
        let item = harness.accept(plan, *start);
        let mut claim = harness.turn_claim(item);
        claim.model = None::<ModelChoice>;
        let commit = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
        let commit = harness.commit(commit);
        let fresh = *start == PlanStart::Fresh;
        let mut expected = vec![K::TURN_STARTED, K::USER_MESSAGE];
        expected.extend(fresh.then_some(K::CONTEXT_ROOT_CREATED));
        expected.push(K::TURN_FINISHED);
        assert_eq!(kinds(&commit), expected);
        assert_consistent(&harness);
        let failed = harness.rows.active_leaf.unwrap();

        let retry = harness.retry_failed(item, work(plan, leaf, *start));
        let turn = harness.claim(retry);
        let (old, new) = (&harness.rows.turns[&failed], &harness.rows.turns[&turn]);
        assert_eq!((new.entry, new.plan_id), (old.entry, Some(plan)));
        assert_eq!(new.entry.root.is_some(), fresh);
        assert_eq!(new.supersedes_turn_id, Some(failed));
        assert_consistent(&harness);
    }
}

#[test]
fn regenerating_and_editing_the_work_keep_plan_and_start() {
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let (item, turn, root) = harness.start_fresh(plan);
    harness.finish(item, turn);
    let edited = TurnPayload::EditAndResend {
        turn,
        message: work_queue::TurnMessage::new(
            work_queue::MessageContent::inline("").unwrap(),
            Vec::new(),
        )
        .unwrap(),
    };
    for payload in [TurnPayload::Regenerate { turn }, edited] {
        let item = harness.enqueue(ItemPayload::Turn(payload));
        let mut claim = harness.turn_claim(item);
        claim.message = ResolvedMessage::from_note(None).unwrap();
        let commit = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
        harness.commit(commit);
        let again = harness.rows.active_leaf.unwrap();
        let row = &harness.rows.turns[&again];
        assert_eq!((row.entry.root, row.plan_id), (Some(root), Some(plan)));
        harness.finish(item, again);
        assert_eq!(harness.standing(plan), Some(PlanStanding::Accepted));
    }
    assert_consistent(&harness);
}

#[test]
fn a_cancelled_start_is_retried_only_while_its_decision_holds() {
    let mut harness = Harness::new();
    let (leaf, plan) = harness.plan_turn();
    let payload = work(plan, leaf, PlanStart::Continue);
    let first = harness.accept(plan, PlanStart::Continue);
    harness.cancel(first);
    let rejected = harness.answer(plan, PlanChoice::Reject).unwrap();
    harness.commit(rejected);
    let retry = harness.retry_failed(first, payload.clone());
    let claim = harness.turn_claim(retry);
    let refused = harness.session.claim_turn(claim, &mut harness.ids);
    assert_eq!(plan_conflict(refused), PlanConflict::LeafMoved);
    harness.cancel(retry);

    let second = harness.accept(plan, PlanStart::Continue);
    harness.cancel(second);
    let retry = harness.retry_failed(second, payload);
    let turn = harness.claim(retry);
    let row = &harness.rows.turns[&turn];
    assert_eq!((row.plan_id, row.parent_turn_id), (Some(plan), Some(leaf)));
}

#[test]
fn an_empty_message_is_only_for_a_turn_with_a_plan() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let mut claim = harness.turn_claim(item);
    claim.message = ResolvedMessage::from_note(None).unwrap();
    let refused = harness.session.claim_turn(claim, &mut harness.ids);
    assert_eq!(rule_of(refused), Rule::EmptyUserMessage);
}

/// Composes a decision event by hand, past the checks of `respond_plan`.
fn decide(
    harness: &mut Harness,
    event: PlanDecided,
    more: impl FnOnce(&mut CommitBuilder<'_>),
) -> Result<PlannedCommit, Error> {
    harness.build(|builder, ids| {
        builder.event(ids.event_id()?, device(), event)?;
        more(builder);
        Ok(())
    })
}

#[test]
fn a_stored_decision_follows_the_same_rules() {
    let mut harness = Harness::new();
    let (leaf, plan) = harness.plan_turn();
    let reject = PlanDecided {
        plan_id: plan,
        leaf_turn_id: leaf,
        decision: PlanDecision::Rejected,
    };
    let unknown = PlanDecided {
        plan_id: PlanId::from_bytes([9; 16]),
        ..reject
    };
    let result = decide(&mut harness, unknown, |_| {});
    assert_eq!(rule_of(result), Rule::UnknownPlan);
    let elsewhere = PlanDecided {
        leaf_turn_id: TurnId::from_bytes([9; 16]),
        ..reject
    };
    let result = decide(&mut harness, elsewhere, |_| {});
    assert_eq!(rule_of(result), Rule::NotIdleLeaf);
    let startless = PlanDecided {
        decision: PlanDecision::Accepted {
            start: PlanStart::Fresh,
            item: ItemId::from_bytes([9; 16]),
        },
        ..reject
    };
    let result = decide(&mut harness, startless, |_| {});
    assert_eq!(rule_of(result), Rule::PlanWithoutStart);

    let done = decide(&mut harness, reject, |_| {}).unwrap();
    harness.commit(done);
    let result = decide(&mut harness, reject, |_| {});
    assert_eq!(rule_of(result), Rule::PlanNotOpen);
    let (_, newer) = harness.plan_turn();
    let leaf_turn_id = harness.rows.active_leaf.unwrap();
    let old = PlanDecided {
        leaf_turn_id,
        ..reject
    };
    let result = decide(&mut harness, old, |_| {});
    assert_eq!(rule_of(result), Rule::PlanNotOpen);
    let (_, running) = harness.start_turn();
    let busy = PlanDecided {
        plan_id: newer,
        leaf_turn_id: running,
        ..reject
    };
    let result = decide(&mut harness, busy, |_| {});
    assert_eq!(rule_of(result), Rule::NotIdleLeaf);
}

#[test]
fn restore_refuses_plans_that_contradict_the_tree() {
    let mut harness = Harness::new();
    let (_, one) = harness.plan_turn();
    let (_, two) = harness.plan_turn();
    let item = harness.accept(two, PlanStart::Continue);
    let turn = harness.claim(item);
    harness.finish(item, turn);
    let good = harness.rows.snapshot(&harness.session);
    SessionState::restore(&good).unwrap();
    let detail = |change: &dyn Fn(&mut hn_code_session::SessionSnapshot)| {
        let mut snapshot = good.clone();
        change(&mut snapshot);
        match SessionState::restore(&snapshot).unwrap_err().kind() {
            ErrorKind::Corrupt {
                entity: SessionEntity::Plan,
                detail,
            } => detail,
            other => panic!("expected a corrupt plan, got {other:?}"),
        }
    };
    let nowhere = TurnId::from_bytes([9; 16]);
    let at = |id| {
        good.plans
            .iter()
            .position(|plan| plan.plan_id == id)
            .unwrap()
    };
    assert_eq!(detail(&|it| it.plans[at(one)].turn_id = nowhere), "turn");
    assert_eq!(
        detail(&|it| it.plans[at(one)].revises = Some(two)),
        "revises"
    );
    assert_eq!(
        detail(&|it| it.plan_decisions[0].leaf = nowhere),
        "decision"
    );
    let gone = |it: &mut hn_code_session::SessionSnapshot| {
        it.plans.remove(at(two));
        it.plan_decisions.clear();
    };
    assert_eq!(detail(&gone), "turn_plan");
}

#[test]
fn every_part_of_an_answer_changes_its_digest() {
    let note = |text: &str| Some(PlanNote::new(text).unwrap());
    let choice = |start, note| PlanChoice::Accept { start, note };
    let answer = |plan, leaf, choice| PlanAnswer {
        plan: PlanId::from_bytes([plan; 16]),
        expected_leaf: TurnId::from_bytes([leaf; 16]),
        choice,
    };
    let answers = [
        answer(1, 1, PlanChoice::Reject),
        answer(2, 1, PlanChoice::Reject),
        answer(1, 2, PlanChoice::Reject),
        answer(1, 1, choice(PlanStart::Continue, None)),
        answer(1, 1, choice(PlanStart::Fresh, None)),
        answer(1, 1, choice(PlanStart::Continue, note("a"))),
        answer(1, 1, choice(PlanStart::Continue, note("b"))),
    ];
    let digests: std::collections::HashSet<_> = answers.iter().map(plan_digest).collect();
    assert_eq!(digests.len(), answers.len());
    assert_eq!(plan_digest(&answers[5]), plan_digest(&answers[5].clone()));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    /// Whatever turns do, in whatever mode, only an answer to a plan moves the session's mode.
    #[test]
    fn no_turn_changes_the_mode(
        first in 0usize..3,
        steps in proptest::collection::vec((0usize..3, any::<bool>(), any::<bool>()), 1..8),
    ) {
        let mut seed = seed();
        seed.mode = Mode::ALL[first];
        let mut harness = Harness::with_seed(&seed);
        for (mode, propose, fail) in steps {
            let mode = Mode::ALL[mode];
            let item = harness.enqueue_with(turn_payload(), in_mode(mode));
            let turn = harness.claim(item);
            if propose && mode == Mode::Plan {
                harness.proposed(turn);
            } else {
                let round = harness.open_round(turn);
                let id = harness.fresh();
                let decision = hn_code_session::ToolDecision::AutoAllowed;
                let call = harness.request_tool(turn, round, id, read_effects(), decision);
                harness.start_tool(turn, call, id);
                harness.finish_tool(turn, call, ToolStatus::Ok);
                harness.finish_parent(turn);
            }
            harness.complete(item, if fail {
                CompletionPath::Failed {
                    class: work_queue::FailureClass::Internal,
                    message: None,
                    detail: None,
                }
            } else {
                CompletionPath::Completed
            });
            prop_assert_eq!(harness.mode(), seed.mode);
        }
        let (_, plan) = harness.plan_turn();
        prop_assert_eq!(harness.mode(), seed.mode);
        harness.accept(plan, PlanStart::Continue);
        prop_assert_eq!(harness.mode(), Mode::Agent);
    }
}
