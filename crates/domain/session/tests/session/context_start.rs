//! What a claimed turn starts from: its parent's exit, or the entry of the turn it replaces.

use event_records::{BoundedText, ReplyCut};
use hn_code_session::{
    Anchor, AutoHold, CompletionPath, ContextStart, ErrorKind, ModelCallStarted, PlannedCommit,
    RootPlace, TurnLineage, TurnStarted, ValidationRule as Rule,
    re_exports::{Actor, ContextRootId, ItemId, Mode, PlanId, TurnId},
};
use work_queue::{
    FailureClass, ItemPayload, MessageContent, RetryCommand, TurnMessage, TurnPayload, WorkItem,
};

use crate::{
    fixtures::{Harness, profile, rule_of, turn_payload},
    roots::{before, round, start},
    validation::terminal_parts,
};

const PLAN: PlanId = PlanId::from_bytes([0xb1; 16]);

/// A turn that began with a plan and ended with an undone summary, and the one before it.
struct Summarised {
    harness: Harness,
    first: TurnId,
    second: TurnId,
    entry: ContextStart,
    exit: ContextStart,
}

fn summarised() -> Summarised {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let (item, second, fresh) = harness.start_fresh(PLAN);
    harness.run_rounds(second, 2);
    harness.complete(item, CompletionPath::Completed);
    let place = RootPlace::AfterTurn(second);
    let kept = harness.summarise(place, round(second, 1));
    harness.summarise(place, round(second, 2));
    let exit = start(Some(kept), AutoHold::UntilFull);
    let undo = harness.select(second, exit).unwrap();
    harness.commit(undo);
    Summarised {
        harness,
        first,
        second,
        entry: start(Some(fresh), AutoHold::None),
        exit,
    }
}

fn row(harness: &Harness, turn: TurnId) -> (ContextStart, ContextStart, Option<PlanId>) {
    let row = &harness.rows.turns[&turn];
    (row.entry, row.exit, row.plan_id)
}

fn claim_payload(harness: &mut Harness, payload: TurnPayload) -> TurnId {
    let item = harness.enqueue(ItemPayload::Turn(payload));
    harness.claim(item)
}

fn start_event(harness: &Harness, item: ItemId, parent: Option<TurnId>) -> TurnStarted {
    let row = harness.session.queue().item(item).unwrap();
    let placement = harness.session.placement(row).unwrap();
    TurnStarted {
        turn_id: TurnId::from_bytes([0xc1; 16]),
        item_id: item,
        parent_turn_id: parent,
        lineage: placement.lineage,
        profile_id: Some(profile()),
        provider_kind: BoundedText::new("openai").unwrap(),
        model: BoundedText::new("gpt").unwrap(),
        mode: Mode::Agent,
        start: placement.start,
        plan_id: placement.plan_id,
    }
}

fn refused(harness: &mut Harness, event: impl Into<hn_code_session::SessionEvent>) -> Rule {
    let result: Result<PlannedCommit, _> = harness.build(|builder, ids| {
        let id = hn_code_session::IdSource::event_id(ids)?;
        builder.event(id, Actor::Master, event).map(|_| ())
    });
    rule_of(result)
}

#[test]
fn the_first_turn_reads_the_whole_branch() {
    let mut harness = Harness::new();
    let (_, turn) = harness.start_turn();
    let whole = ContextStart::default();
    assert_eq!(row(&harness, turn), (whole, whole, None));
}

#[test]
fn a_follow_up_starts_from_its_parents_exit_and_keeps_the_hold() {
    let Summarised {
        mut harness, exit, ..
    } = summarised();
    let (_, turn) = harness.start_turn();
    assert_eq!(
        row(&harness, turn),
        (exit, exit, None),
        "a follow-up carries out no plan"
    );
    harness.complete(harness.rows.turns[&turn].item_id, CompletionPath::Completed);
    let (_, next) = harness.start_turn();
    assert_eq!(row(&harness, next), (exit, exit, None));
}

#[test]
fn a_regenerated_or_edited_turn_starts_like_the_one_it_replaces() {
    let Summarised {
        mut harness,
        first,
        second,
        entry,
        exit,
    } = summarised();
    let again = claim_payload(&mut harness, TurnPayload::Regenerate { turn: second });
    assert_eq!(row(&harness, again), (entry, entry, Some(PLAN)));
    assert_eq!(harness.rows.turns[&again].parent_turn_id, Some(first));
    assert_eq!(row(&harness, second), (entry, exit, Some(PLAN)));
    harness.complete(
        harness.rows.turns[&again].item_id,
        CompletionPath::Completed,
    );

    let content = MessageContent::inline("other").unwrap();
    let edited = claim_payload(
        &mut harness,
        TurnPayload::EditAndResend {
            turn: second,
            message: TurnMessage::new(content, Vec::new()).unwrap(),
        },
    );
    assert_eq!(row(&harness, edited), (entry, entry, Some(PLAN)));
}

#[test]
fn a_sibling_branch_is_not_affected_by_the_other_ones_exit() {
    let Summarised {
        mut harness, first, ..
    } = summarised();
    let whole = ContextStart::default();
    let sibling = claim_payload(&mut harness, TurnPayload::Regenerate { turn: first });
    assert_eq!(row(&harness, sibling), (whole, whole, None));
    harness.complete(
        harness.rows.turns[&sibling].item_id,
        CompletionPath::Completed,
    );
    let (_, child) = harness.start_turn();
    assert_eq!(harness.rows.turns[&child].parent_turn_id, Some(sibling));
    assert_eq!(row(&harness, child), (whole, whole, None));
}

#[test]
fn a_retry_starts_like_the_failed_turn() {
    let mut harness = Harness::new();
    harness.turn_of(1);
    let (item, _, fresh) = harness.start_fresh(PLAN);
    let entry = start(Some(fresh), AutoHold::None);
    harness.complete(
        item,
        CompletionPath::Failed {
            class: FailureClass::Internal,
            message: None,
            detail: None,
        },
    );
    let failed_row = WorkItem::try_from(terminal_parts(&mut harness, item)).unwrap();
    let command = RetryCommand {
        item,
        overrides: None,
    };
    let retry_id = harness.item_id();
    let by = harness.by();
    let mutation = harness
        .session
        .queue()
        .retry(retry_id, &command, &failed_row, by)
        .unwrap();
    let plan = harness
        .build(|builder, _| {
            builder.queue(mutation);
            Ok(())
        })
        .unwrap();
    harness.commit(plan);
    let turn = harness.claim(retry_id);
    assert_eq!(row(&harness, turn), (entry, entry, Some(PLAN)));
}

#[test]
fn a_cut_off_turn_is_followed_and_replaced_like_any_ended_turn() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let (item, cut) = harness.start_turn();
    let opening = harness.summarise(before(cut, 1), Anchor::Turn(first));
    harness.run_rounds(cut, 1);
    let middle = harness.summarise(before(cut, 2), round(cut, 1));
    let entry = start(Some(opening), AutoHold::None);
    let exit = start(Some(middle), AutoHold::None);
    harness.complete(
        item,
        CompletionPath::CutOff {
            cut: ReplyCut::ContentFilter,
        },
    );
    let (item, next) = harness.start_turn();
    assert_eq!(row(&harness, next), (exit, exit, None));
    harness.complete(item, CompletionPath::Completed);
    let again = claim_payload(&mut harness, TurnPayload::Regenerate { turn: cut });
    assert_eq!(row(&harness, again), (entry, entry, None));
}

#[test]
fn a_turn_with_another_start_or_plan_is_refused() {
    let Summarised {
        mut harness,
        second,
        entry,
        exit,
        ..
    } = summarised();
    let item = harness.enqueue(turn_payload());
    let good = start_event(&harness, item, Some(second));
    assert_eq!((good.lineage, good.start), (TurnLineage::New, exit));
    for changed in [
        ContextStart::default(),
        entry,
        ContextStart {
            hold: AutoHold::None,
            ..exit
        },
        ContextStart {
            root: Some(ContextRootId::from_bytes([9; 16])),
            ..exit
        },
    ] {
        let event = TurnStarted {
            start: changed,
            ..good.clone()
        };
        assert_eq!(refused(&mut harness, event), Rule::ContextStartMismatch);
    }
    let event = TurnStarted {
        plan_id: Some(PLAN),
        ..good.clone()
    };
    assert_eq!(refused(&mut harness, event), Rule::PlanMismatch);
    // An unknown root with a plan is a fresh start, which needs a parent and no hold.
    let unknown = Some(ContextRootId::from_bytes([9; 16]));
    let held = TurnStarted {
        plan_id: Some(PLAN),
        start: start(unknown, AutoHold::UntilFull),
        ..good.clone()
    };
    let rootless = TurnStarted {
        plan_id: Some(PLAN),
        start: start(unknown, AutoHold::None),
        parent_turn_id: None,
        ..good
    };
    for event in [held, rootless] {
        assert_eq!(refused(&mut harness, event), Rule::ContextStartMismatch);
    }

    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate { turn: second }));
    let parent = harness.rows.turns[&second].parent_turn_id;
    let event = TurnStarted {
        plan_id: None,
        ..start_event(&harness, item, parent)
    };
    assert_eq!(refused(&mut harness, event), Rule::PlanMismatch);
}

#[test]
fn a_request_from_another_root_than_the_turns_is_refused() {
    let Summarised {
        mut harness,
        entry,
        exit,
        ..
    } = summarised();
    let (_, turn) = harness.start_turn();
    let call = |context_root_id| ModelCallStarted {
        turn_id: turn,
        round: 1,
        profile_id: profile(),
        model: BoundedText::new("gpt").unwrap(),
        context_root_id,
        context_bytes: 1,
        context_turns: 1,
    };
    for root in [None, entry.root] {
        assert_eq!(refused(&mut harness, call(root)), Rule::ContextRootMismatch);
    }
    let plan = harness
        .build(|builder, ids| {
            let id = hn_code_session::IdSource::event_id(ids)?;
            builder
                .event(id, Actor::Master, call(exit.root))
                .map(|_| ())
        })
        .unwrap();
    harness.commit(plan);
    assert_eq!(
        harness.rows.model_calls[&(turn, 1)].context_root_id,
        exit.root
    );
}

#[test]
fn an_unknown_hold_is_refused() {
    let mut harness = Harness::new();
    let item = harness.enqueue(turn_payload());
    let event = start_event(&harness, item, None);
    let mut body = event_records::TurnStarted::try_from(event).unwrap();
    body.auto_hold = event_records::AutoHold::Unknown(99);
    let error = TurnStarted::try_from(body).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent { field: "auto_hold" });
}
