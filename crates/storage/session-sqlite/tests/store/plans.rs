//! Plans through the store: proposing, answering, carrying out, reload and rebuild.
use event_records::RecoveryReason;
use hn_code_session_sqlite::SqliteSessionStore;
use session::{
    ActorInstance, CompletionPath, Error, IdSource, OpenMode, PlanAnswer, PlanChoice, PlanDecision,
    PlanDraft, PlanStanding, PlannedCommit, RecoveryInput, ResolvedMessage, Session, SessionDb,
    SessionEntity, SessionStore,
    re_exports::{Actor, ItemId, Mode, PlanId, QueueLimits, TurnId},
};
use work_queue::{
    Delivery, EnqueueCommand, InterruptReason, ItemPayload, Lane, PlanNote, PlanStart,
    TurnOverrides, TurnPayload,
};

use crate::{
    rebuild::assert_rebuild_matches,
    roots::{KEEP, WHOLE},
    support::{Fixture, assert_corrupt, at, turn_payload},
};

pub const PLAN_TITLE: &str = "Add retry";
pub const PLAN_BODY: &str = "1. Change the client.\n2. Test it.";

impl Fixture {
    /// Starts a turn in "Plan first".
    async fn planning(&mut self) -> (ItemId, TurnId) {
        let overrides = TurnOverrides {
            profile: None,
            mode: Some(Mode::Plan),
        };
        let command =
            EnqueueCommand::new(Lane::Turn, turn_payload(), overrides, Delivery::NextTurn).unwrap();
        let item = self.item_id();
        let commit = self.enqueue_plan(item, &command);
        self.commit(commit).await;
        let turn = self.claim(item).await;
        (item, turn)
    }

    /// Plans the success of the open script together with the plan it proposed.
    fn propose(&mut self, turn: TurnId) -> (u32, PlannedCommit) {
        let (round, end) = self.parent_end(turn).expect("a script");
        let draft = PlanDraft::new(PLAN_TITLE, PLAN_BODY).unwrap();
        let event = self
            .session
            .plan_proposed(end.tool_call_id, draft, &mut self.ids)
            .unwrap();
        let commit = self.build(|builder, ids| {
            builder.event(ids.event_id()?, Actor::Master, event)?;
            builder.event(ids.event_id()?, Actor::Master, end)?;
            Ok(())
        });
        (round, commit.unwrap())
    }

    /// A finished turn that proposed one plan.
    pub async fn plan_turn(&mut self) -> (TurnId, PlanId) {
        let (item, turn) = self.planning().await;
        let round = self.open_round(turn).await;
        self.ensure_parent(turn, round).await;
        let (round, commit) = self.propose(turn);
        self.commit(commit).await;
        self.close_admission(turn, round).await;
        self.run_rounds(turn, 1).await;
        self.complete(item, CompletionPath::Completed).await;
        let plans = self.db.load().await.expect("load").plans;
        (turn, plans.last().expect("a plan").plan_id)
    }

    /// Plans an answer from the active leaf.
    pub fn answer(&mut self, plan: PlanId, choice: PlanChoice) -> Result<PlannedCommit, Error> {
        let answer = PlanAnswer {
            plan,
            expected_leaf: self.session.state().tree().active_leaf().unwrap(),
            choice,
        };
        let item = self.item_id();
        let by = self.by();
        self.session
            .respond_plan(&answer, item, by, None, &mut self.ids)
    }

    /// Accepts `plan` and returns the queued work.
    pub async fn accept(&mut self, plan: PlanId, start: PlanStart) -> ItemId {
        let choice = PlanChoice::Accept { start, note: None };
        let commit = self.answer(plan, choice).unwrap();
        self.commit(commit).await;
        self.session.queue().lane_items(&Lane::Turn)[0].id()
    }

    /// Claims the work of an accepted plan with the message the actor makes of its note.
    pub async fn carry_out(&mut self, item: ItemId) -> TurnId {
        let ItemPayload::Turn(TurnPayload::CarryOutPlan(work)) =
            self.session.queue().item(item).unwrap().payload().clone()
        else {
            panic!("the item carries out a plan");
        };
        let message = ResolvedMessage::from_note(work.note.as_ref()).unwrap();
        self.claim_with(item, message).await
    }

    pub async fn switch_to(&mut self, leaf: TurnId) {
        let payload = ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf });
        let item = self.enqueue(payload).await;
        let at = self.now();
        let commit = self
            .session
            .apply_set_active_branch(item, at, &mut self.ids)
            .unwrap();
        self.commit(commit).await;
    }

    /// Opens the database as the next master does after a crash, and recovers.
    async fn crash(&mut self) {
        let id = self.fresh();
        let db = SqliteSessionStore::new()
            .open(&self.path, OpenMode::Writer)
            .await
            .unwrap();
        let lease = db
            .acquire(ActorInstance::from_bytes([id; 16]), at(self.clock))
            .await
            .unwrap();
        let snapshot = db.load().await.unwrap();
        let attempts = snapshot.attempts.clone();
        let session = Session::restore(snapshot, QueueLimits::default()).unwrap();
        self.lease = lease;
        self.session = session;
        if self.session.state().running().is_some() {
            let input = RecoveryInput {
                reason: InterruptReason::Crash,
                recovery_reason: RecoveryReason::Crash,
                prior_fence: self.lease.fence().get() - 1,
                attempts,
                spools: Vec::new(),
                at: self.now(),
            };
            let commit = self.session.recover(&input, &mut self.ids).unwrap();
            self.commit(commit).await;
        }
    }

    async fn assert_stored(&self) {
        self.assert_reloads().await;
        assert_rebuild_matches(self).await;
    }

    fn standing(&self, plan: PlanId) -> Option<PlanStanding> {
        self.session.plan_standing(plan)
    }
}

#[tokio::test]
async fn plans_and_answers_reload_and_rebuild() {
    let mut fixture = Fixture::new().await;
    let (_, first) = fixture.plan_turn().await;
    let commit = fixture.answer(first, PlanChoice::Reject).unwrap();
    fixture.commit(commit).await;
    let (_, second) = fixture.plan_turn().await;
    let item = fixture.accept(second, PlanStart::Continue).await;
    fixture.assert_stored().await;
    let stored = fixture.db.load().await.unwrap();
    assert_eq!(stored.plans[1].revises, Some(first));
    let decisions: Vec<_> = stored
        .plan_decisions
        .iter()
        .map(|it| (it.plan_id, it.decision))
        .collect();
    let accepted = PlanDecision::Accepted {
        start: PlanStart::Continue,
        item,
    };
    assert_eq!(
        decisions,
        [(first, PlanDecision::Rejected), (second, accepted)]
    );

    let turn = fixture.carry_out(item).await;
    let read = fixture.db.read_turn(turn).await.unwrap();
    assert_eq!(read.plan.expect("its plan").body, PLAN_BODY);
    fixture.run_rounds(turn, 1).await;
    fixture.complete(item, CompletionPath::Completed).await;
    fixture.assert_stored().await;
}

#[tokio::test]
async fn only_the_latest_answer_of_a_plan_is_loaded() {
    let mut fixture = Fixture::new().await;
    let (_, plan) = fixture.plan_turn().await;
    let commit = fixture.answer(plan, PlanChoice::Reject).unwrap();
    fixture.commit(commit).await;
    let item = fixture.accept(plan, PlanStart::Fresh).await;
    let [decision] = fixture.db.load().await.unwrap().plan_decisions[..] else {
        panic!("one decision per plan");
    };
    assert!(matches!(decision.decision, PlanDecision::Accepted { item: it, .. } if it == item));
    fixture.assert_stored().await;
}

#[tokio::test]
async fn a_crash_before_the_scripts_success_leaves_no_plan() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.planning().await;
    let round = fixture.open_round(turn).await;
    fixture.ensure_parent(turn, round).await;
    drop(fixture.propose(turn));
    fixture.crash().await;
    assert!(fixture.db.load().await.unwrap().plans.is_empty());
    fixture.assert_stored().await;
}

#[tokio::test]
async fn a_crash_after_the_scripts_success_keeps_the_plan_open() {
    let mut fixture = Fixture::new().await;
    let (_, turn) = fixture.planning().await;
    let round = fixture.open_round(turn).await;
    fixture.ensure_parent(turn, round).await;
    let (_, commit) = fixture.propose(turn);
    fixture.commit(commit).await;
    fixture.crash().await;
    let plan = fixture.db.load().await.unwrap().plans[0].plan_id;
    assert_eq!(fixture.standing(plan), Some(PlanStanding::Proposed));
    fixture.assert_stored().await;
    fixture.accept(plan, PlanStart::Continue).await;
    fixture.assert_stored().await;
}

#[tokio::test]
async fn a_crash_around_the_answer_has_all_of_it_or_nothing() {
    let mut fixture = Fixture::new().await;
    let (_, plan) = fixture.plan_turn().await;
    let choice = PlanChoice::Accept {
        start: PlanStart::Fresh,
        note: Some(PlanNote::new("be quick").unwrap()),
    };
    drop(fixture.answer(plan, choice.clone()).unwrap());
    fixture.crash().await;
    assert_eq!(fixture.standing(plan), Some(PlanStanding::Proposed));
    assert!(fixture.session.queue().lane_items(&Lane::Turn).is_empty());

    let commit = fixture.answer(plan, choice).unwrap();
    fixture.commit(commit).await;
    fixture.crash().await;
    assert_eq!(fixture.standing(plan), Some(PlanStanding::Accepted));
    assert_eq!(fixture.session.queue().lane_items(&Lane::Turn).len(), 1);
    fixture.assert_stored().await;
}

#[tokio::test]
async fn a_crash_in_a_started_plan_is_retried_from_the_same_start() {
    for start in [PlanStart::Continue, PlanStart::Fresh] {
        let mut fixture = Fixture::new().await;
        let (planning, plan) = fixture.plan_turn().await;
        let item = fixture.accept(plan, start).await;
        fixture.crash().await;
        let turn = fixture.carry_out(item).await;
        let root = fixture.in_effect(turn);
        assert_eq!(root.is_some(), start == PlanStart::Fresh);
        fixture.crash().await;
        fixture.assert_stored().await;
        assert_eq!(fixture.standing(plan), Some(PlanStanding::Accepted));

        let payload = ItemPayload::Turn(TurnPayload::Regenerate { turn });
        let again = fixture.enqueue(payload).await;
        let again = fixture.claim(again).await;
        let read = fixture.db.read_turn(again).await.unwrap().turn;
        assert_eq!(read.parent_turn_id, Some(planning));
        assert_eq!((read.plan_id, read.entry.root), (Some(plan), root));
        fixture.assert_stored().await;
    }
}

#[tokio::test]
async fn a_plan_row_that_vanished_is_corrupt() {
    let mut fixture = Fixture::new().await;
    let (_, plan) = fixture.plan_turn().await;
    let item = fixture.accept(plan, PlanStart::Continue).await;
    let turn = fixture.carry_out(item).await;
    let raw = fixture.raw().await;
    let mut conn = raw.pool().acquire().await.unwrap();
    sqlx::query!("PRAGMA foreign_keys = OFF")
        .execute(&mut *conn)
        .await
        .unwrap();
    sqlx::query!("DELETE FROM plans")
        .execute(&mut *conn)
        .await
        .unwrap();
    assert_corrupt(
        fixture.db.read_context(turn, WHOLE, KEEP).await,
        SessionEntity::Plan,
    );
}
