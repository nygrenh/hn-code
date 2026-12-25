//! Runs of the summary writer: claim, every end, recovery, undo, and the carried plan.

use std::num::NonZeroU16;

use event_records::{self as records, BoundedText, Content, RecoveryReason, Usage};
use hn_code_session::{
    Anchor, AutoHold, CompletionPath, ContextRootSelected, ContextStart, ContextSummaryFailed,
    ContextSummaryStarted, Error, ErrorKind, ErrorReason, FailedSummary, IdSource, KeptMessage,
    OpenSummary, PlannedCommit, RecoveryInput, RootPlace, RootSeed, SessionStatus, StopOrigin,
    SummaryCause, SummaryClaim, SummaryEnd, SummaryFailure, SummaryMethod, SummaryRun, TurnSummary,
    ValidationRule as Rule, WrittenSummary,
    re_exports::{
        ContextRootId, EventKind, FailureClass, FailureMessage, InterruptReason, ItemId, Mode,
        PlanStart, StopScope, SummaryFocus, SummaryId, TurnId,
    },
};
use work_queue::{ItemPayload, SelectContextRoot, StateKind, TurnOverrides, TurnPayload};

use crate::{
    fixtures::{Harness, model, rule_of, turn_payload},
    projection::assert_consistent,
    roots::{before, round, start},
    rows::kinds,
};

fn focus(text: &str) -> SummaryFocus {
    SummaryFocus::new(text).unwrap()
}

pub fn run() -> SummaryRun {
    SummaryRun {
        method: SummaryMethod::Whole,
        requests: 2,
        usage: Usage {
            input: 90,
            output: 7,
            ..Usage::default()
        },
        served_model: Some(BoundedText::new("gpt").unwrap()),
        served_provider: None,
        latency_ms: 12,
    }
}

pub fn written(anchor: Anchor) -> WrittenSummary {
    WrittenSummary {
        anchor,
        text: Content::Inline(BoundedText::new("what happened").unwrap()),
        kept: Vec::new(),
        run: run(),
    }
}

pub fn failed(failure: SummaryFailure) -> FailedSummary {
    FailedSummary {
        message: Some(FailureMessage::truncated("no luck")),
        method: Some(SummaryMethod::Whole),
        requests: 1,
        ..FailedSummary::unmeasured(failure)
    }
}

fn terminal(commit: &hn_code_session::SessionCommit, item: ItemId) -> StateKind {
    let write = commit
        .queue()
        .iter()
        .rfind(|it| it.mutation.item().id() == item);
    let write = write.unwrap();
    assert!(write.terminal_seq.is_some(), "an event ends the item");
    write.mutation.item().state().kind()
}

impl Harness {
    pub fn summarise_item(&mut self, words: Option<&str>) -> ItemId {
        self.enqueue(ItemPayload::Turn(TurnPayload::Summarise {
            focus: words.map(focus),
        }))
    }

    fn try_claim_summary(&mut self, item: ItemId) -> Result<PlannedCommit, Error> {
        let claim = SummaryClaim {
            item,
            writer: model(),
            choice: None,
            prompt_version: NonZeroU16::MIN,
            tokens_before: 90,
            at: self.now(),
        };
        self.session.claim_summary(claim, &mut self.ids)
    }

    fn claim_summary(&mut self, item: ItemId) -> OpenSummary {
        let plan = self.try_claim_summary(item).unwrap();
        self.commit(plan);
        self.session.state().open_summary().unwrap()
    }

    pub fn finish_summary(
        &mut self,
        item: ItemId,
        result: Result<WrittenSummary, FailedSummary>,
        stop: Option<StopOrigin>,
    ) -> Result<PlannedCommit, Error> {
        let now = self.now();
        self.session
            .finish_summary(item, result, stop, now, &mut self.ids)
    }

    fn try_start_turn_summary(&mut self, refused: bool) -> Result<PlannedCommit, Error> {
        let summary = TurnSummary {
            summary: self.ids.summary_id().unwrap(),
            refused,
            writer: model(),
            choice: None,
            prompt_version: NonZeroU16::MIN,
            tokens_before: 90,
            at: self.now(),
        };
        self.session.start_turn_summary(summary, &mut self.ids)
    }

    fn start_turn_summary(&mut self, refused: bool) -> OpenSummary {
        let plan = self.try_start_turn_summary(refused).unwrap();
        self.commit(plan);
        self.session.state().open_summary().unwrap()
    }

    fn finish_turn_summary(
        &mut self,
        result: Result<WrittenSummary, FailedSummary>,
    ) -> Result<PlannedCommit, Error> {
        let now = self.now();
        self.session.finish_turn_summary(result, now, &mut self.ids)
    }

    pub fn stop_item(&mut self, item: ItemId) -> StopOrigin {
        let (stop_item, by) = (self.item_id(), self.by());
        let plan = self
            .session
            .stop(stop_item, StopScope::Item(item), by, None, &mut self.ids);
        self.commit(plan.unwrap());
        StopOrigin {
            stop_item,
            by: by.by,
        }
    }

    pub fn recover(&mut self) -> hn_code_session::SessionCommit {
        let input = RecoveryInput {
            reason: InterruptReason::Crash,
            recovery_reason: RecoveryReason::Crash,
            prior_fence: 1,
            attempts: Vec::new(),
            spools: Vec::new(),
            at: self.now(),
        };
        let plan = self.session.recover(&input, &mut self.ids).unwrap();
        self.commit(plan)
    }

    /// A command whose run ends without a root, by a failure or by a crash.
    pub fn lost_summary(&mut self, crash: bool) {
        let item = self.summarise_item(None);
        self.claim_summary(item);
        assert_consistent(self);
        if crash {
            self.recover();
        } else {
            let plan = self.finish_summary(item, Err(failed(SummaryFailure::TooLong)), None);
            self.commit(plan.unwrap());
        }
    }

    pub fn select_item(&mut self, turn: TurnId, root: Option<ContextRootId>) -> ItemId {
        self.enqueue(ItemPayload::Turn(TurnPayload::SelectContextRoot(
            SelectContextRoot { turn, root },
        )))
    }

    pub fn apply_select(&mut self, item: ItemId) -> Result<PlannedCommit, Error> {
        let now = self.now();
        self.session
            .apply_select_context_root(item, now, &mut self.ids)
    }

    fn exit(&self, turn: TurnId) -> ContextStart {
        self.session.state().tree().turn(turn).unwrap().exit
    }

    /// Summarises after the active leaf and returns the plan the root carries.
    fn carried(&mut self, anchor: Anchor) -> Option<records::re_exports::PlanId> {
        let item = self.summarise_item(None);
        self.claim_summary(item);
        let plan = self.finish_summary(item, Ok(written(anchor)), None);
        self.commit(plan.unwrap());
        assert_consistent(self);
        let leaf = self.session.state().tree().active_leaf().unwrap();
        let root = self.in_effect(leaf).unwrap();
        self.rows.roots[&root].root.seed.plan()
    }
}

#[test]
fn a_command_runs_and_its_root_ends_the_run_and_the_item_together() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(4);
    let item = harness.summarise_item(Some("the tests"));
    let open = harness.claim_summary(item);
    assert_eq!(open.place, RootPlace::AfterTurn(turn));
    assert_eq!(open.item_id, item);
    assert_consistent(&harness);
    let summary = harness.session.summary().unwrap();
    assert_eq!(summary.status, SessionStatus::Running);

    let (_, message) = harness.rows.messages.first_key_value().unwrap();
    let kept = KeptMessage {
        message: message.message_id,
        kept_bytes: None,
    };
    let result = WrittenSummary {
        kept: vec![kept],
        ..written(round(turn, 3))
    };
    let plan = harness.finish_summary(item, Ok(result), None).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::CONTEXT_ROOT_CREATED]);
    assert_eq!(terminal(&commit, item), StateKind::Succeeded);
    assert_eq!(harness.session.state().open_summary(), None);
    assert_consistent(&harness);

    let root = harness.in_effect(turn).unwrap();
    let head = harness.rows.roots[&root].root.head;
    assert_eq!((head.previous, head.anchor), (None, round(turn, 3)));
    let (record, end) = &harness.rows.summaries[&open.summary_id];
    assert_eq!(record.event.writer, model());
    let asked = SummaryCause::Command {
        focus: Some(focus("the tests")),
    };
    assert_eq!(record.event.cause, asked);
    assert_eq!(end, &Some(SummaryEnd::Completed(run())));
}

#[test]
fn a_failed_run_makes_no_root_and_fails_its_item_with_the_reason() {
    let provider = FailureClass::ProviderRateLimited;
    let cases = [
        (SummaryFailure::Model(provider), provider),
        (SummaryFailure::UnusableAnswer, FailureClass::SummaryFailed),
        (SummaryFailure::NotSmaller, FailureClass::SummaryFailed),
        (SummaryFailure::TooLong, FailureClass::SummaryFailed),
    ];
    for (failure, class) in cases {
        let mut harness = Harness::new();
        let turn = harness.turn_of(2);
        let item = harness.summarise_item(None);
        let open = harness.claim_summary(item);
        let plan = harness.finish_summary(item, Err(failed(failure)), None);
        let commit = harness.commit(plan.unwrap());
        assert_eq!(kinds(&commit), [EventKind::CONTEXT_SUMMARY_FAILED]);
        assert_eq!(terminal(&commit, item), StateKind::Failed);
        let write = commit.queue().last().unwrap();
        let state = write.mutation.item().state();
        assert!(
            matches!(state, work_queue::ItemState::Failed { class: it, message }
                if *it == class && message.as_ref().unwrap().as_str() == "no luck")
        );
        assert_eq!(harness.exit(turn), ContextStart::default());
        assert!(harness.rows.roots.is_empty());
        let end = harness.rows.summaries[&open.summary_id].1.clone();
        assert!(matches!(end, Some(SummaryEnd::Failed(event)) if event.failure == failure));
        assert_consistent(&harness);
        // The next one may run.
        let again = harness.summarise_item(None);
        harness.claim_summary(again);
    }
}

#[test]
fn a_stop_ends_the_run_without_a_root_unless_it_came_too_late() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(2);
    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let stop = harness.stop_item(item);
    let stopped = failed(SummaryFailure::Stopped);
    let missing = harness.finish_summary(item, Err(stopped.clone()), None);
    assert_eq!(
        missing.unwrap_err().kind(),
        ErrorKind::InvalidValue { field: "stop" }
    );
    let plan = harness.finish_summary(item, Err(stopped.clone()), Some(stop));
    let commit = harness.commit(plan.unwrap());
    let expected = [EventKind::CONTEXT_SUMMARY_FAILED, EventKind::STOP_APPLIED];
    assert_eq!(kinds(&commit), expected);
    assert_eq!(terminal(&commit, item), StateKind::Stopped);
    assert_eq!(harness.exit(turn), ContextStart::default());
    assert_consistent(&harness);

    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let unasked = harness.finish_summary(item, Err(stopped), None);
    assert!(unasked.is_err(), "nobody stopped it");
    let stop = harness.stop_item(item);
    let done = Ok(written(round(turn, 1)));
    let plan = harness.finish_summary(item, done, Some(stop)).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(terminal(&commit, item), StateKind::Succeeded);
    assert!(harness.in_effect(turn).is_some());
    assert_consistent(&harness);
}

#[test]
fn recovery_closes_an_open_command_and_the_next_one_may_run() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(2);
    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let waiting = harness.summarise_item(None);
    let commit = harness.recover();
    let expected = [EventKind::RECOVERED, EventKind::CONTEXT_SUMMARY_FAILED];
    assert_eq!(kinds(&commit), expected);
    assert_eq!(terminal(&commit, item), StateKind::Interrupted);
    assert_eq!(harness.exit(turn), ContextStart::default());
    assert_consistent(&harness);
    let open = harness.claim_summary(waiting);
    assert_eq!(open.item_id, waiting);
    assert_consistent(&harness);
}

#[test]
fn a_turn_that_ends_or_is_lost_closes_the_run_inside_it() {
    for lost in [false, true] {
        let mut harness = Harness::new();
        harness.turn_of(1);
        let (item, turn) = harness.start_turn();
        harness.run_rounds(turn, 2);
        let summary = SummaryId::from_bytes([8; 16]);
        let started = harness.run_started(summary, before(turn, 3), item);
        harness.event(started);
        assert_consistent(&harness);
        let commit = if lost {
            harness.recover()
        } else {
            let class = FailureClass::Internal;
            let path = CompletionPath::Failed {
                class,
                message: None,
                detail: None,
            };
            harness.complete(item, path)
        };
        let kinds = kinds(&commit);
        let end = kinds
            .iter()
            .position(|kind| *kind == EventKind::CONTEXT_SUMMARY_FAILED);
        let finish = kinds
            .iter()
            .position(|kind| *kind == EventKind::TURN_FINISHED);
        assert!(end.unwrap() < finish.unwrap(), "the run ends first");
        assert_consistent(&harness);
    }
}

#[test]
fn nothing_moves_the_branch_while_its_summary_is_written() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let turn = harness.turn_of(1);
    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let second = SummaryId::from_bytes([8; 16]);
    let started = harness.run_started(second, RootPlace::AfterTurn(turn), item);
    assert_eq!(
        rule_of(harness.try_event(started)),
        Rule::SummaryAlreadyRunning
    );
    let set = hn_code_session::ActiveBranchSet {
        leaf_turn_id: first,
        item_id: None,
        cause: records::BranchCause::Explicit,
    };
    assert_eq!(rule_of(harness.try_event(set)), Rule::SummaryLeft);
    let selected = ContextRootSelected {
        turn_id: turn,
        start: start(None, AutoHold::UntilFull),
        item_id: item,
    };
    assert_eq!(rule_of(harness.try_event(selected)), Rule::SummaryLeft);
    // A root or a failure of another run ends nothing.
    let mut foreign = harness.summary(RootPlace::AfterTurn(turn), round(turn, 1));
    if let RootSeed::Summary { summary, .. } = &mut foreign.root.seed {
        *summary = second;
    }
    assert_eq!(rule_of(harness.try_event(foreign)), Rule::SummaryNotRunning);
    let failed = ContextSummaryFailed {
        summary_id: second,
        failure: SummaryFailure::TooLong,
        message: None,
        method: None,
        requests: 0,
        usage: Usage::default(),
        latency_ms: 0,
    };
    assert_eq!(rule_of(harness.try_event(failed)), Rule::SummaryNotRunning);
}

#[test]
fn a_run_needs_its_claimed_item_and_leaves_no_ended_item_behind() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(1);
    let item = harness.summarise_item(None);
    let id = SummaryId::from_bytes([8; 16]);
    let started = harness.run_started(id, RootPlace::AfterTurn(turn), item);
    assert_eq!(rule_of(harness.try_event(started)), Rule::ItemNotClaimed);
    harness.claim_summary(item);
    let by = harness.by();
    let outcome = work_queue::FinishOutcome::Succeeded;
    let ended = harness.build(|builder, _| {
        let finished = builder.session().queue().finish(item, outcome, by);
        builder.queue_all(finished.unwrap());
        Ok(())
    });
    assert_eq!(rule_of(ended), Rule::CompletionMismatch);
    let mut root = harness.summary(RootPlace::AfterTurn(turn), round(turn, 1));
    let open = harness.session.state().open_summary().unwrap();
    if let RootSeed::Summary { summary, .. } = &mut root.root.seed {
        *summary = open.summary_id;
    }
    assert_eq!(rule_of(harness.try_event(root)), Rule::CompletionMismatch);
}

#[test]
fn a_command_needs_a_turn_and_its_own_item_kind() {
    let mut harness = Harness::new();
    let item = harness.summarise_item(None);
    assert_eq!(
        rule_of(harness.try_claim_summary(item)),
        Rule::InvalidRootPlace
    );
    let mut harness = Harness::new();
    let other = harness.enqueue(turn_payload());
    let refused = harness.try_claim_summary(other).unwrap_err().kind();
    assert_eq!(refused, ErrorKind::InvalidValue { field: "item_kind" });
    let running = harness.claim(other);
    let result = harness.finish_summary(other, Ok(written(round(running, 1))), None);
    assert_eq!(rule_of(result), Rule::SummaryNotRunning);
}

#[test]
fn a_summary_that_covers_nothing_new_is_refused_as_a_root() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(3);
    harness.summarise(RootPlace::AfterTurn(turn), round(turn, 2));
    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let again = harness.finish_summary(item, Ok(written(round(turn, 2))), None);
    assert_eq!(rule_of(again), Rule::RootCoversNothingNew);
}

#[test]
fn undo_and_redo_are_items_of_the_turn_lane() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(3);
    let root = harness.summarise(RootPlace::AfterTurn(turn), round(turn, 2));
    let undo = harness.select_item(turn, None);
    let plan = harness.apply_select(undo).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::CONTEXT_ROOT_SELECTED]);
    assert_eq!(terminal(&commit, undo), StateKind::Succeeded);
    assert_eq!(harness.exit(turn), start(None, AutoHold::UntilFull));
    assert_consistent(&harness);

    let redo = harness.select_item(turn, Some(root));
    let plan = harness.apply_select(redo).unwrap();
    harness.commit(plan);
    assert_eq!(harness.exit(turn), start(Some(root), AutoHold::None));
    assert_consistent(&harness);
}

#[test]
fn a_refused_selection_says_why() {
    let setup = || {
        let mut harness = Harness::new();
        let first = harness.turn_of(1);
        let turn = harness.turn_of(3);
        let root = harness.summarise(RootPlace::AfterTurn(turn), round(turn, 2));
        (harness, first, turn, root)
    };
    let (mut harness, _, turn, root) = setup();
    let item = harness.select_item(turn, Some(root));
    let rule = rule_of(harness.apply_select(item));
    assert_eq!(rule, Rule::RootAlreadySelected);

    let (mut harness, _, turn, _) = setup();
    let item = harness.select_item(turn, Some(ContextRootId::from_bytes([9; 16])));
    assert_eq!(rule_of(harness.apply_select(item)), Rule::UnknownRoot);

    let (mut harness, _, turn, root) = setup();
    harness.turn_of(1);
    let item = harness.select_item(turn, Some(root));
    assert!(harness.apply_select(item).is_err(), "the branch went on");

    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let kind = harness.apply_select(item).unwrap_err().kind();
    assert_eq!(kind, ErrorKind::InvalidValue { field: "item_kind" });
}

#[test]
fn a_root_carries_the_plan_the_branch_still_works_on() {
    // Covered work: the plan goes with the summary, also into the one after it.
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let item = harness.accept(plan, PlanStart::Continue);
    let work = harness.claim(item);
    harness.run_rounds(work, 3);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(harness.carried(round(work, 1)), Some(plan));
    let later = harness.turn_of(1);
    assert_eq!(harness.carried(Anchor::Turn(later)), Some(plan));

    // Another mode ends it.
    let ask = TurnOverrides {
        profile: None,
        mode: Some(Mode::Ask),
    };
    let item = harness.enqueue_with(turn_payload(), ask);
    let asked = harness.claim(item);
    harness.run_rounds(asked, 1);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(harness.carried(Anchor::Turn(asked)), None);
}

#[test]
fn work_that_is_not_covered_shows_its_plan_itself() {
    let mut harness = Harness::new();
    let (planned, plan) = harness.plan_turn();
    let item = harness.accept(plan, PlanStart::Continue);
    let work = harness.claim(item);
    harness.run_rounds(work, 1);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(harness.carried(Anchor::Turn(planned)), None);
}

#[test]
fn a_running_turn_summarises_before_its_next_round_and_goes_on() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let (item, turn) = harness.start_turn();
    let open = harness.start_turn_summary(false);
    assert_eq!((open.place, open.item_id), (before(turn, 1), item));
    assert_consistent(&harness);
    let plan = harness.finish_turn_summary(Ok(written(round(first, 1))));
    harness.commit(plan.unwrap());
    assert_consistent(&harness);
    let opening = harness.in_effect(turn);
    let started = harness.session.state().tree().turn(turn).unwrap().entry;
    assert_eq!(
        started,
        start(opening, AutoHold::None),
        "regenerating keeps it"
    );
    harness.run_rounds(turn, 2);
    let open = harness.start_turn_summary(true);
    assert_eq!(open.place, before(turn, 3));
    let plan = harness.finish_turn_summary(Err(failed(SummaryFailure::NotSmaller)));
    harness.commit(plan.unwrap());
    assert_consistent(&harness);
    assert_eq!(
        harness.in_effect(turn),
        opening,
        "a failure changes nothing"
    );
    assert!(harness.session.state().running().is_some());
    assert!(harness.session.state().open_summary().is_none());
    let plan = harness.finish_turn_summary(Err(failed(SummaryFailure::Stopped)));
    assert_eq!(rule_of(plan), Rule::SummaryNotRunning);
}

#[test]
fn only_a_running_turn_between_rounds_starts_a_summary() {
    let mut harness = Harness::new();
    harness.turn_of(2);
    let plan = harness.try_start_turn_summary(false);
    assert_eq!(rule_of(plan), Rule::TurnNotRunning);
    let (_, turn) = harness.start_turn();
    harness.open_round(turn);
    assert!(harness.try_start_turn_summary(false).is_err());
}

#[test]
fn a_fresh_start_and_then_a_summary_keep_the_plan_whole() {
    let mut harness = Harness::new();
    let (_, plan) = harness.plan_turn();
    let (item, work, fresh) = harness.start_fresh(plan);
    harness.run_rounds(work, 3);
    harness.complete(item, CompletionPath::Completed);
    assert_eq!(harness.carried(round(work, 2)), Some(plan));
    let root = harness.in_effect(work).unwrap();
    assert_eq!(harness.rows.roots[&root].root.head.previous, Some(fresh));
    // Undo leads back to the fresh start.
    let undo = harness.select_item(work, Some(fresh));
    let applied = harness.apply_select(undo).unwrap();
    harness.commit(applied);
    assert_eq!(harness.exit(work), start(Some(fresh), AutoHold::UntilFull));
    assert_consistent(&harness);
}

#[test]
fn an_interrupted_command_leaves_the_session_with_an_error() {
    let mut harness = Harness::new();
    harness.turn_of(1);
    let item = harness.summarise_item(None);
    harness.claim_summary(item);
    let commit = harness.recover();
    let status = SessionStatus::Error(ErrorReason::Interrupted);
    assert_eq!(commit.summary().status, status);
    let interrupted = failed(SummaryFailure::Interrupted);
    let result = harness.finish_summary(item, Err(interrupted), None);
    assert_eq!(rule_of(result), Rule::SummaryNotRunning);
}

#[test]
fn a_stored_run_without_its_item_is_corrupt() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(1);
    let snapshot = harness.rows.snapshot(&harness.session);
    for place in [RootPlace::AfterTurn(turn), before(turn, 2)] {
        let mut snapshot = snapshot.clone();
        snapshot.open_summary = Some(OpenSummary {
            summary_id: SummaryId::from_bytes([1; 16]),
            item_id: harness.item_id(),
            place,
            choice: None,
        });
        let error = hn_code_session::SessionState::restore(&snapshot).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Corrupt { .. }));
    }
}

fn body(place: RootPlace, cause: SummaryCause) -> Result<records::ContextSummaryStarted, Error> {
    ContextSummaryStarted {
        summary_id: SummaryId::from_bytes([1; 16]),
        item_id: ItemId::from_bytes([2; 16]),
        place,
        cause,
        choice_id: None,
        prompt_version: NonZeroU16::MIN,
        writer: model(),
        tokens_before: 1,
    }
    .try_into()
}

#[test]
fn a_cause_that_does_not_fit_its_place_is_refused_both_ways() {
    let turn = TurnId::from_bytes([3; 16]);
    let after = RootPlace::AfterTurn(turn);
    let command = SummaryCause::Command { focus: None };
    for (place, cause) in [
        (after, SummaryCause::Automatic),
        (after, SummaryCause::Overflow),
        (before(turn, 1), SummaryCause::Overflow),
        (before(turn, 2), command.clone()),
    ] {
        let kind = body(place, cause).unwrap_err().kind();
        assert_eq!(kind, ErrorKind::InvalidEvent { field: "cause" });
    }
    let good = body(after, command).unwrap();
    let refused = |body: records::ContextSummaryStarted| {
        let event: Result<ContextSummaryStarted, Error> = body.try_into();
        event.unwrap_err().kind()
    };
    let mut inside = good.clone();
    inside.before_round = Some(2);
    assert_eq!(refused(inside), ErrorKind::InvalidEvent { field: "cause" });
    let mut unasked = body(before(turn, 1), SummaryCause::Automatic).unwrap();
    unasked.focus = Some(BoundedText::new("x").unwrap());
    assert_eq!(refused(unasked), ErrorKind::InvalidEvent { field: "cause" });
    let mut empty = good.clone();
    empty.focus = Some(BoundedText::default());
    assert_eq!(refused(empty), ErrorKind::InvalidEvent { field: "focus" });
    let mut version = good;
    version.prompt_version = 0;
    let field = "prompt_version";
    assert_eq!(refused(version), ErrorKind::InvalidEvent { field });
}
