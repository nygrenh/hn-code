//! What a claimed turn starts from: its parent's exit, or the entry of the turn it replaces.

use event_records::{BoundedText, ReplyCut};
use hn_code_session::{
    AutoHold, CompletionPath, ContextStart, ErrorKind, ModelCallStarted, PlannedCommit, Session,
    TurnLineage, TurnRecord, TurnStarted, ValidationRule as Rule,
    re_exports::{Actor, ContextRootId, ItemId, Mode, PlanId, TurnId},
};
use work_queue::{
    FailureClass, ItemPayload, MessageContent, QueueLimits, RetryCommand, TurnMessage, TurnPayload,
    WorkItem,
};

use crate::{
    fixtures::{Harness, profile, rule_of, turn_payload},
    validation::terminal_parts,
};

const ENTRY: ContextStart = ContextStart {
    root: Some(ContextRootId::from_bytes([0xa1; 16])),
    hold: AutoHold::None,
};
const EXIT: ContextStart = ContextStart {
    root: Some(ContextRootId::from_bytes([0xa2; 16])),
    hold: AutoHold::UntilFull,
};
const PLAN: PlanId = PlanId::from_bytes([0xb1; 16]);

/// Reopens the session with one stored turn changed.
fn change_turn(harness: &mut Harness, turn: TurnId, change: impl FnOnce(&mut TurnRecord)) {
    change(harness.rows.turns.get_mut(&turn).unwrap());
    let snapshot = harness.rows.snapshot(&harness.session);
    let queue = harness.session.queue();
    assert!(queue.items().next().is_none(), "nothing is queued");
    harness.session = Session::restore(snapshot, QueueLimits::default()).unwrap();
}

/// Two turns; the second began at `ENTRY` with a plan and ended at `EXIT`.
fn summarised() -> (Harness, ItemId, TurnId, TurnId) {
    let mut harness = Harness::new();
    let (_, first) = harness.finished_turn();
    let (item, second) = harness.finished_turn();
    change_turn(&mut harness, second, |turn| {
        turn.entry = ENTRY;
        turn.exit = EXIT;
        turn.plan_id = Some(PLAN);
    });
    (harness, item, first, second)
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
    let (mut harness, _, _, _) = summarised();
    let (_, turn) = harness.start_turn();
    assert_eq!(
        row(&harness, turn),
        (EXIT, EXIT, None),
        "a follow-up carries out no plan"
    );
    harness.complete(harness.rows.turns[&turn].item_id, CompletionPath::Completed);
    let (_, next) = harness.start_turn();
    assert_eq!(row(&harness, next), (EXIT, EXIT, None));
}

#[test]
fn a_regenerated_or_edited_turn_starts_like_the_one_it_replaces() {
    let (mut harness, _, first, second) = summarised();
    let again = claim_payload(&mut harness, TurnPayload::Regenerate { turn: second });
    assert_eq!(row(&harness, again), (ENTRY, ENTRY, Some(PLAN)));
    assert_eq!(harness.rows.turns[&again].parent_turn_id, Some(first));
    assert_eq!(row(&harness, second), (ENTRY, EXIT, Some(PLAN)));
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
    assert_eq!(row(&harness, edited), (ENTRY, ENTRY, Some(PLAN)));
}

#[test]
fn a_sibling_branch_is_not_affected_by_the_other_ones_exit() {
    let (mut harness, _, first, _) = summarised();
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
    harness.finished_turn();
    let (item, failed) = harness.start_turn();
    harness.complete(
        item,
        CompletionPath::Failed {
            class: FailureClass::Internal,
            message: None,
            detail: None,
        },
    );
    change_turn(&mut harness, failed, |turn| {
        turn.entry = ENTRY;
        turn.exit = EXIT;
        turn.plan_id = Some(PLAN);
    });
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
    assert_eq!(row(&harness, turn), (ENTRY, ENTRY, Some(PLAN)));
}

#[test]
fn a_cut_off_turn_is_followed_and_replaced_like_any_ended_turn() {
    let mut harness = Harness::new();
    let (item, cut) = harness.start_turn();
    harness.complete(
        item,
        CompletionPath::CutOff {
            cut: ReplyCut::ContentFilter,
        },
    );
    change_turn(&mut harness, cut, |turn| {
        turn.entry = ENTRY;
        turn.exit = EXIT;
    });
    let (item, next) = harness.start_turn();
    assert_eq!(row(&harness, next), (EXIT, EXIT, None));
    harness.complete(item, CompletionPath::Completed);
    let again = claim_payload(&mut harness, TurnPayload::Regenerate { turn: cut });
    assert_eq!(row(&harness, again), (ENTRY, ENTRY, None));
}

#[test]
fn a_turn_with_another_start_or_plan_is_refused() {
    let (mut harness, _, _, second) = summarised();
    let item = harness.enqueue(turn_payload());
    let good = start_event(&harness, item, Some(second));
    assert_eq!((good.lineage, good.start), (TurnLineage::New, EXIT));
    for start in [
        ContextStart::default(),
        ENTRY,
        ContextStart {
            hold: AutoHold::None,
            ..EXIT
        },
        ContextStart {
            root: Some(ContextRootId::from_bytes([9; 16])),
            ..EXIT
        },
    ] {
        let event = TurnStarted {
            start,
            ..good.clone()
        };
        assert_eq!(refused(&mut harness, event), Rule::ContextStartMismatch);
    }
    let event = TurnStarted {
        plan_id: Some(PLAN),
        ..good
    };
    assert_eq!(refused(&mut harness, event), Rule::PlanMismatch);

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
    let (mut harness, _, _, _) = summarised();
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
    for root in [None, ENTRY.root] {
        assert_eq!(refused(&mut harness, call(root)), Rule::ContextRootMismatch);
    }
    let plan = harness
        .build(|builder, ids| {
            let id = hn_code_session::IdSource::event_id(ids)?;
            builder
                .event(id, Actor::Master, call(EXIT.root))
                .map(|_| ())
        })
        .unwrap();
    harness.commit(plan);
    assert_eq!(
        harness.rows.model_calls[&(turn, 1)].context_root_id,
        EXIT.root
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
