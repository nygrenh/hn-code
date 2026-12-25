//! The question which model writes a summary: asked, answered, used, and withdrawn.

use std::num::NonZeroU16;

use hn_code_session::{
    ChoiceEnd, ChoiceEvidence, ChoiceNeed, ChoiceQuestion, ChoiceSize, ConflictCurrent, Error,
    ErrorKind, ModelChoice, PlannedCommit, RootPlace, SessionCommit, SessionStatus, SummaryClaim,
    SummaryFailure, SummaryWriter, ValidationRule as Rule, WithdrawnReason,
    re_exports::{
        Actor, Attribution, EventKind, FailureClass, ItemId, Mode, StopScope, SummaryChoiceId,
        TurnId,
    },
};
use work_queue::{Delivery, EnqueueCommand, ItemPayload, Lane, TurnOverrides, TurnPayload};

use crate::{
    fixtures::{Harness, device, model, rule_of, small_model, turn_payload},
    projection::assert_consistent,
    roots::round,
    rows::kinds,
    summary::{failed, written},
};

const SIZE: ChoiceSize = ChoiceSize {
    conversation_tokens: 210_000,
    limit_tokens: 28_000,
    evidence: ChoiceEvidence::Estimated,
};

fn withdrawn(reason: WithdrawnReason) -> Option<ChoiceEnd> {
    Some(ChoiceEnd::Withdrawn(reason))
}

impl Harness {
    fn question(&self) -> ChoiceQuestion {
        let tree = self.session.state().tree();
        let leaf = tree.active_leaf().unwrap();
        ChoiceQuestion {
            leaf,
            base_root: tree.turn(leaf).unwrap().exit.root,
            old: tree.last_reader(leaf).unwrap(),
            new: small_model(),
        }
    }

    fn try_ask(&mut self, need: ChoiceNeed) -> Result<PlannedCommit, Error> {
        let now = self.now();
        self.session.ask_choice(need, now, &mut self.ids)
    }

    fn ask(&mut self, item: ItemId) -> SummaryChoiceId {
        let need = ChoiceNeed {
            item,
            question: self.question(),
            size: SIZE,
        };
        let plan = self.try_ask(need).unwrap();
        self.commit(plan);
        assert_consistent(self);
        self.open_choice().unwrap()
    }

    fn open_choice(&self) -> Option<SummaryChoiceId> {
        let summary = self.session.summary().unwrap();
        let open = self.session.state().choices().pending();
        assert_eq!(summary.pending_choice, open.map(|open| open.choice_id));
        assert_eq!(
            summary.status == SessionStatus::AwaitingChoice,
            open.is_some()
        );
        summary.pending_choice
    }

    fn end(&self, choice: SummaryChoiceId) -> Option<ChoiceEnd> {
        let record = self.session.state().choices().get(choice).unwrap();
        record.resolution.map(|resolution| resolution.end)
    }

    fn choose(
        &mut self,
        choice: SummaryChoiceId,
        writer: SummaryWriter,
    ) -> Result<PlannedCommit, Error> {
        let by = self.by();
        self.session
            .answer_choice(choice, writer, by, None, &mut self.ids)
    }

    /// A conversation, and a command that waits for an answer.
    fn asked() -> (Self, TurnId, ItemId, SummaryChoiceId) {
        let mut harness = Self::new();
        let turn = harness.turn_of(4);
        let item = harness.summarise_item(None);
        let choice = harness.ask(item);
        (harness, turn, item, choice)
    }

    fn answered(writer: SummaryWriter) -> (Self, TurnId, ItemId, SummaryChoiceId) {
        let (mut harness, turn, item, choice) = Self::asked();
        let plan = harness.choose(choice, writer).unwrap();
        harness.commit(plan);
        assert_consistent(&harness);
        (harness, turn, item, choice)
    }

    fn holds(&self) -> Option<SummaryWriter> {
        let state = self.session.state();
        let answer = state.choices().answer(&self.question(), state.tree());
        answer.map(|(_, writer)| writer)
    }

    fn try_claim_by(
        &mut self,
        item: ItemId,
        writer: ModelChoice,
        choice: Option<SummaryChoiceId>,
    ) -> Result<PlannedCommit, Error> {
        let claim = SummaryClaim {
            item,
            writer,
            choice,
            prompt_version: NonZeroU16::MIN,
            tokens_before: 90,
            at: self.now(),
        };
        self.session.claim_summary(claim, &mut self.ids)
    }

    fn claim_by(&mut self, item: ItemId, writer: ModelChoice, choice: Option<SummaryChoiceId>) {
        let plan = self.try_claim_by(item, writer, choice).unwrap();
        self.commit(plan);
        assert_consistent(self);
    }
}

#[test]
fn a_question_waits_with_its_item_and_the_first_answer_wins() {
    let (mut harness, turn, item, choice) = Harness::asked();
    assert!(harness.session.queue().item(item).is_some());
    let record = harness.session.state().choices().get(choice).unwrap();
    assert_eq!((record.item_id, record.question.leaf), (item, turn));

    let plan = harness.choose(choice, SummaryWriter::Old).unwrap();
    let commit = harness.commit(plan);
    assert_eq!(kinds(&commit), [EventKind::SUMMARY_CHOICE_RESOLVED]);
    assert_eq!(commit.summary().status, SessionStatus::Queued);
    assert_eq!(harness.holds(), Some(SummaryWriter::Old));
    assert_consistent(&harness);

    let late = harness.choose(choice, SummaryWriter::New).unwrap_err();
    assert!(matches!(
        late.kind(),
        ErrorKind::Conflict {
            current: ConflictCurrent::ChoiceClosed,
            ..
        }
    ));
    let record = harness.session.state().choices().get(choice).unwrap();
    let first = record.resolution.unwrap();
    assert_eq!(
        (first.end, first.by),
        (ChoiceEnd::Answered(SummaryWriter::Old), device())
    );
    let unknown = harness.choose(SummaryChoiceId::from_bytes([9; 16]), SummaryWriter::New);
    assert!(matches!(
        unknown.unwrap_err().kind(),
        ErrorKind::NotFound { .. }
    ));
}

#[test]
fn only_a_question_that_fits_the_conversation_is_asked() {
    let mut harness = Harness::new();
    let turn = harness.turn_of(2);
    let item = harness.summarise_item(None);
    let good = ChoiceNeed {
        item,
        question: harness.question(),
        size: SIZE,
    };
    let with = |change: &dyn Fn(&mut ChoiceNeed)| {
        let mut need = good.clone();
        change(&mut need);
        need
    };
    let bad = [
        with(&|need| need.question.leaf = TurnId::from_bytes([9; 16])),
        with(&|need| need.question.new = model()),
        with(&|need| need.question.old = small_model()),
        with(&|need| {
            let mut other = model();
            other.profile_id = small_model().profile_id;
            need.question.old = other;
        }),
        with(&|need| need.size.conversation_tokens = need.size.limit_tokens),
        with(&|need| need.size.limit_tokens = 0),
    ];
    for need in bad {
        assert_eq!(rule_of(harness.try_ask(need)), Rule::ChoiceMismatch);
    }
    let gone = with(&|need| need.item = ItemId::from_bytes([9; 16]));
    assert_eq!(rule_of(harness.try_ask(gone)), Rule::ChoiceWithoutItem);

    // A refusal is evidence enough, whatever the estimate says.
    let refused = with(&|need| {
        need.size.conversation_tokens = 1;
        need.size.evidence = ChoiceEvidence::Refused;
    });
    let plan = harness.try_ask(refused).unwrap();
    harness.commit(plan);
    assert_eq!(rule_of(harness.try_ask(good)), Rule::ChoiceAlreadyOpen);
    assert_eq!(harness.question().leaf, turn);
}

#[test]
fn nobody_is_asked_about_work_no_person_started() {
    let mut harness = Harness::new();
    harness.turn_of(2);
    let item = harness.item_id();
    let by = Attribution {
        by: Actor::Master,
        at: harness.now(),
    };
    let command = EnqueueCommand::new(
        Lane::Turn,
        ItemPayload::Turn(TurnPayload::Summarise { focus: None }),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap();
    let mutation = harness.session.queue().enqueue(item, &command, by).unwrap();
    let plan = harness.build(|builder, _| {
        builder.queue(mutation);
        Ok(())
    });
    harness.commit(plan.unwrap());
    let need = ChoiceNeed {
        item,
        question: harness.question(),
        size: SIZE,
    };
    assert_eq!(rule_of(harness.try_ask(need)), Rule::ChoiceWithoutItem);
}

#[test]
fn the_run_must_use_the_model_that_was_chosen() {
    for (writer, chosen, other) in [
        (SummaryWriter::Old, model(), small_model()),
        (SummaryWriter::New, small_model(), model()),
    ] {
        let (mut harness, turn, item, choice) = Harness::answered(writer);
        let wrong = harness.try_claim_by(item, other, Some(choice));
        assert_eq!(rule_of(wrong), Rule::ChoiceMismatch);
        harness.claim_by(item, chosen, Some(choice));
        let open = harness.session.state().open_summary().unwrap();
        assert_eq!(
            (open.choice, open.place),
            (Some(choice), RootPlace::AfterTurn(turn))
        );
    }
}

#[test]
fn an_answer_holds_until_a_run_used_it_up() {
    let old = SummaryWriter::Old;
    // Stopped or cut short: the same answer counts for the next try.
    let (mut harness, _, item, choice) = Harness::answered(old);
    harness.claim_by(item, model(), Some(choice));
    let stop = harness.stop_item(item);
    let plan = harness.finish_summary(item, Err(failed(SummaryFailure::Stopped)), Some(stop));
    harness.commit(plan.unwrap());
    assert_consistent(&harness);
    assert_eq!(harness.holds(), Some(old));
    let item = harness.summarise_item(None);
    harness.claim_by(item, model(), Some(choice));
    harness.recover();
    assert_consistent(&harness);
    assert_eq!(harness.holds(), Some(old));

    // A failure of its own ends it.
    let item = harness.summarise_item(None);
    harness.claim_by(item, model(), Some(choice));
    let failure = SummaryFailure::Model(FailureClass::ProviderUnavailable);
    let plan = harness.finish_summary(item, Err(failed(failure)), None);
    harness.commit(plan.unwrap());
    assert_consistent(&harness);
    assert_eq!(harness.holds(), None);
    let item = harness.summarise_item(None);
    let again = harness.try_claim_by(item, model(), Some(choice));
    assert_eq!(rule_of(again), Rule::ChoiceMismatch);
    let next = harness.ask(item);
    assert_ne!(next, choice);
}

#[test]
fn a_summary_that_was_undone_does_not_bring_its_answer_back() {
    let (mut harness, turn, item, choice) = Harness::answered(SummaryWriter::Old);
    harness.claim_by(item, model(), Some(choice));
    let plan = harness.finish_summary(item, Ok(written(round(turn, 3))), None);
    harness.commit(plan.unwrap());
    assert_eq!(harness.holds(), None);
    let undo = harness.select_item(turn, None);
    let plan = harness.apply_select(undo).unwrap();
    harness.commit(plan);
    assert_consistent(&harness);
    assert_eq!(harness.holds(), None);
}

#[test]
fn a_new_question_replaces_the_answer_to_the_old_one() {
    let (mut harness, _, item, first) = Harness::answered(SummaryWriter::Old);
    let second = harness.ask(item);
    assert_ne!(first, second);
    assert_eq!(harness.holds(), None);
    let plan = harness.choose(second, SummaryWriter::New).unwrap();
    harness.commit(plan);
    assert_eq!(harness.holds(), Some(SummaryWriter::New));
}

#[test]
fn a_question_ends_with_the_item_that_waits() {
    let (mut harness, _, item, choice) = Harness::asked();
    let stopped = harness.stop_item(item);
    assert_eq!(harness.end(choice), withdrawn(WithdrawnReason::MessageGone));
    let record = harness.session.state().choices().get(choice).unwrap();
    assert_eq!(record.resolution.unwrap().by, stopped.by);
    assert_eq!(harness.open_choice(), None);
    assert_consistent(&harness);

    let (mut harness, _, _, choice) = Harness::asked();
    let (stop_item, by) = (harness.item_id(), harness.by());
    let plan = (harness.session).stop(stop_item, StopScope::Everything, by, None, &mut harness.ids);
    harness.commit(plan.unwrap());
    assert_eq!(harness.end(choice), withdrawn(WithdrawnReason::MessageGone));
}

#[test]
fn removing_the_item_without_ending_its_question_is_refused() {
    let (mut harness, _, item, _) = Harness::asked();
    let by = harness.by();
    let failure = work_queue::FinishOutcome::Failed {
        class: FailureClass::Rejected,
        message: None,
    };
    let mutations = harness
        .session
        .queue()
        .claim_and_finish(item, failure, by)
        .unwrap();
    let half = harness.build(|builder, _| {
        builder.queue_all(mutations.clone());
        Ok(())
    });
    assert_eq!(rule_of(half), Rule::ChoiceWithoutItem);
    let whole = harness.build(|builder, ids| {
        builder.queue_all(mutations);
        builder.withdraw_gone_choice(Actor::Master, ids)
    });
    harness.commit(whole.unwrap());
    assert_consistent(&harness);
}

#[test]
fn whatever_goes_on_without_an_answer_ends_the_question_and_says_why() {
    // The same model reads it now, or another one does.
    for (writer, reason) in [
        (small_model(), WithdrawnReason::FitsNow),
        (model(), WithdrawnReason::ModelChanged),
    ] {
        let (mut harness, _, item, choice) = Harness::asked();
        harness.claim_by(item, writer, None);
        assert_eq!(harness.end(choice), withdrawn(reason));
    }
    // Another item went first and moved the conversation.
    let (mut harness, _, item, choice) = Harness::asked();
    let next = harness.enqueue(turn_payload());
    move_first(&mut harness, next);
    harness.claim(next);
    assert_eq!(
        harness.end(choice),
        withdrawn(WithdrawnReason::ConversationChanged)
    );
    assert_consistent(&harness);
    assert!(harness.session.queue().item(item).is_some());
}

#[test]
fn another_branch_ends_the_question() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    harness.turn_of(2);
    let item = harness.summarise_item(None);
    let choice = harness.ask(item);
    let branch = ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf: first });
    let branch = harness.enqueue(branch);
    move_first(&mut harness, branch);
    let now = harness.now();
    let plan = harness
        .session
        .apply_set_active_branch(branch, now, &mut harness.ids);
    let commit = harness.commit(plan.unwrap());
    let expected = [
        EventKind::SUMMARY_CHOICE_RESOLVED,
        EventKind::ACTIVE_BRANCH_SET,
    ];
    assert_eq!(kinds(&commit), expected);
    assert_eq!(
        harness.end(choice),
        withdrawn(WithdrawnReason::ConversationChanged)
    );
    assert_consistent(&harness);
}

fn move_first(harness: &mut Harness, item: ItemId) -> SessionCommit {
    let by = harness.by();
    let queue = harness.session.queue();
    let command = work_queue::EditCommand::Move {
        item,
        to: work_queue::MoveTo::Head,
        expected: queue.item(item).unwrap().revision(),
    };
    let mutations = queue.edit(&command, by).unwrap();
    let plan = harness.build(|builder, _| {
        builder.queue_all(mutations);
        Ok(())
    });
    harness.commit(plan.unwrap())
}

#[test]
fn a_failed_first_request_does_not_make_a_model_the_last_reader() {
    let mut harness = Harness::new();
    harness.turn_of(2);
    let item = harness.enqueue(turn_payload());
    let mut claim = harness.turn_claim(item);
    claim.model = Some(small_model());
    let plan = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
    harness.commit(plan);
    harness.complete(
        item,
        hn_code_session::CompletionPath::Failed {
            class: FailureClass::ContextTooLarge,
            message: None,
            detail: None,
        },
    );
    assert_eq!(harness.question().old, model());
    assert_eq!(harness.session.state().policy().mode(), Mode::Agent);
}

#[test]
fn a_question_may_be_about_an_earlier_point_and_a_root_on_its_path() {
    let mut harness = Harness::new();
    let first = harness.turn_of(3);
    let root = harness.summarise(RootPlace::AfterTurn(first), round(first, 1));
    harness.turn_of(1);
    let item = harness.enqueue(turn_payload());
    let ask = |harness: &mut Harness, base_root| {
        let question = ChoiceQuestion {
            leaf: first,
            base_root,
            old: model(),
            new: small_model(),
        };
        let size = SIZE;
        harness.try_ask(ChoiceNeed {
            item,
            question,
            size,
        })
    };
    let nowhere = Some(hn_code_session::re_exports::ContextRootId::from_bytes(
        [9; 16],
    ));
    assert!(ask(&mut harness, nowhere).is_err());
    for base_root in [None, Some(root)] {
        ask(&mut harness, base_root).unwrap();
    }
}

#[test]
fn a_turn_refused_for_its_size_is_found_from_its_parent() {
    let mut harness = Harness::new();
    let parent = harness.turn_of(2);
    let item = harness.enqueue(turn_payload());
    let mut claim = harness.turn_claim(item);
    claim.model = Some(small_model());
    let plan = harness.session.claim_turn(claim, &mut harness.ids).unwrap();
    harness.commit(plan);
    let turn = harness.session.state().running().unwrap().turn_id();
    let refused = |harness: &Harness, model: &ModelChoice| {
        let tree = harness.session.state().tree();
        tree.was_refused(parent, None, model)
    };
    harness.fail_round(turn, FailureClass::ContextTooLarge);
    assert!(!refused(&harness, &small_model()), "the turn still runs");
    harness.complete(
        item,
        hn_code_session::CompletionPath::Failed {
            class: FailureClass::ContextTooLarge,
            message: None,
            detail: None,
        },
    );
    assert!(refused(&harness, &small_model()));
    assert!(!refused(&harness, &model()));
}

#[test]
fn a_stored_question_without_its_item_is_corrupt() {
    let (harness, _, _, _) = Harness::asked();
    let good = harness.rows.snapshot(&harness.session);
    assert!(hn_code_session::SessionState::restore(&good).is_ok());
    let mut no_item = good.clone();
    no_item.items.clear();
    let mut unnamed = good.clone();
    unnamed.summary.pending_choice = None;
    let mut elsewhere = good;
    elsewhere.summary.active_leaf = None;
    for snapshot in [no_item, unnamed, elsewhere] {
        let error = hn_code_session::SessionState::restore(&snapshot).unwrap_err();
        assert!(matches!(error.kind(), ErrorKind::Corrupt { .. }));
    }
}
