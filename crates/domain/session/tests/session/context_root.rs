//! Which context roots may be made and selected, and what they change on their turn.

use std::num::NonZeroU32;

use event_records::{BoundedVec, ContextSeed, FinishReason};
use hn_code_session::{
    Anchor, AutoHold, CompletionPath, ContextRootCreated, ContextStart, ErrorKind, KeptMessage,
    RootPlace, RootSeed, SessionEntity, SessionState, ValidationRule as Rule,
    re_exports::{ContextRootId, ItemId, MessageId, PlanId, PlanStart, TurnId},
};
use work_queue::{Delivery, EnqueueCommand, ItemPayload, Lane, TurnOverrides, TurnPayload};

use crate::{
    fixtures::{Harness, message, rule_of, turn_payload},
    projection::assert_consistent,
    roots::{before, round, start},
};

const WHOLE: ContextStart = ContextStart {
    root: None,
    hold: AutoHold::None,
};

fn starts(harness: &Harness, turn: TurnId) -> (ContextStart, ContextStart) {
    let row = &harness.rows.turns[&turn];
    (row.entry, row.exit)
}

fn refused(harness: &mut Harness, event: ContextRootCreated) -> Rule {
    rule_of(harness.try_summary(event))
}

fn regenerate(harness: &mut Harness, turn: TurnId) -> TurnId {
    let item = harness.enqueue(ItemPayload::Turn(TurnPayload::Regenerate { turn }));
    let again = harness.claim(item);
    harness.complete(item, CompletionPath::Completed);
    again
}

/// Delivers one steer message before the running turn's next round.
fn steer(harness: &mut Harness) -> MessageId {
    let item = harness.item_id();
    let by = harness.by();
    let command = EnqueueCommand::new(
        Lane::Turn,
        turn_payload(),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .unwrap();
    let queued = harness.session.queue().enqueue(item, &command, by).unwrap();
    let plan = harness.build(|builder, _| {
        builder.queue(queued);
        Ok(())
    });
    harness.commit(plan.unwrap());
    let at = harness.now();
    let plan = harness
        .session
        .deliver_steer(at, &|_| Ok(message()), &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    let rows = harness.rows.messages.values();
    rows.max_by_key(|row| row.seq).unwrap().message_id
}

fn user_message(harness: &Harness, turn: TurnId) -> MessageId {
    let mut rows = harness.rows.messages.values();
    rows.find(|row| row.turn_id == turn && row.before_round == 0)
        .unwrap()
        .message_id
}

fn kept(messages: &[MessageId]) -> BoundedVec<KeptMessage, 128> {
    let kept = messages.iter().map(|message| KeptMessage {
        message: *message,
        kept_bytes: None,
    });
    BoundedVec::new(kept.collect()).unwrap()
}

#[test]
fn a_summary_after_a_turn_changes_only_its_exit() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let second = harness.turn_of(4);
    let root = harness.summarise(RootPlace::AfterTurn(second), round(second, 3));
    let after = start(Some(root), AutoHold::None);
    assert_eq!(starts(&harness, second), (WHOLE, after));
    assert_eq!(starts(&harness, first), (WHOLE, WHOLE));
    assert_consistent(&harness);

    let third = harness.turn_of(1);
    assert_eq!(starts(&harness, third), (after, after));
    assert_consistent(&harness);
}

#[test]
fn a_summary_before_the_first_round_is_kept_by_a_regenerate() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let (item, second) = harness.start_turn();
    let root = harness.summarise(before(second, 1), Anchor::Turn(first));
    let after = start(Some(root), AutoHold::None);
    assert_eq!(starts(&harness, second), (after, after));
    harness.run_rounds(second, 1);
    harness.complete(item, CompletionPath::Completed);
    let again = regenerate(&mut harness, second);
    assert_eq!(starts(&harness, again), (after, after));
    assert_consistent(&harness);
}

#[test]
fn a_summary_in_the_middle_does_not_leak_into_a_regenerate() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let old = harness.summarise(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let (item, second) = harness.start_turn();
    harness.run_rounds(second, 2);
    let new = harness.summarise(before(second, 3), round(second, 1));
    let old = start(Some(old), AutoHold::None);
    let new = start(Some(new), AutoHold::None);
    assert_eq!(starts(&harness, second), (old, new));
    assert_consistent(&harness);
    harness.run_rounds(second, 1);
    assert_eq!(
        harness.rows.model_calls[&(second, 3)].context_root_id,
        new.root
    );
    harness.complete(item, CompletionPath::Completed);
    let again = regenerate(&mut harness, second);
    assert_eq!(starts(&harness, again), (old, old));
    assert_consistent(&harness);
}

#[test]
fn a_root_is_made_only_between_rounds_or_after_the_leaf() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let second = harness.turn_of(1);
    let event = harness.summary(RootPlace::AfterTurn(first), Anchor::Turn(first));
    assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);
    let event = harness.summary(before(second, 2), Anchor::Turn(first));
    assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);

    let (_, third) = harness.start_turn();
    let event = harness.summary(RootPlace::AfterTurn(third), Anchor::Turn(second));
    assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);
    let event = harness.summary(before(third, 2), Anchor::Turn(second));
    assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);
    let round = harness.open_round(third);
    for place in [before(third, 1), before(third, 2)] {
        let event = harness.summary(place, Anchor::Turn(second));
        assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);
    }
    harness.close_round(third, round, FinishReason::ToolUse);
    let event = harness.summary(before(third, 2), Anchor::Turn(second));
    assert_eq!(
        refused(&mut harness, event),
        Rule::InvalidRootPlace,
        "the round's scripts have not run"
    );
    let mut event = harness.summary(before(third, 2), Anchor::Turn(second));
    event.root.head.place = RootPlace::AfterTurn(TurnId::from_bytes([9; 16]));
    assert_eq!(refused(&mut harness, event), Rule::InvalidRootPlace);
}

#[test]
fn an_anchor_lies_on_the_branch_and_before_the_place() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let other = harness.turn_of(2);
    let second = regenerate(&mut harness, other);
    let after = RootPlace::AfterTurn(second);
    for anchor in [
        Anchor::Turn(other),
        round(other, 1),
        round(first, 3),
        Anchor::Turn(TurnId::from_bytes([9; 16])),
    ] {
        let event = harness.summary(after, anchor);
        assert_eq!(refused(&mut harness, event), Rule::InvalidRootAnchor);
    }
    let (_, third) = harness.start_turn();
    harness.run_rounds(third, 1);
    for anchor in [Anchor::Turn(third), round(third, 2)] {
        let event = harness.summary(before(third, 2), anchor);
        assert_eq!(refused(&mut harness, event), Rule::InvalidRootAnchor);
    }
    harness.summarise(before(third, 2), round(third, 1));
    assert_consistent(&harness);
}

#[test]
fn a_summary_names_the_root_in_effect_and_covers_more_than_it() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let nothing = harness.finished_turn().1;
    let place = RootPlace::AfterTurn(nothing);
    let old = harness.summarise(place, round(first, 1));
    for previous in [None, Some(ContextRootId::from_bytes([9; 16]))] {
        let mut event = harness.summary(place, Anchor::Turn(first));
        event.root.head.previous = previous;
        assert_eq!(refused(&mut harness, event), Rule::PreviousRootMismatch);
    }
    let event = harness.summary(place, round(first, 1));
    assert_eq!(refused(&mut harness, event), Rule::RootCoversNothingNew);
    let mut event = harness.summary(place, Anchor::Turn(first));
    event.root.head.id = old;
    assert_eq!(refused(&mut harness, event), Rule::DuplicateRoot);

    harness.summarise(place, Anchor::Turn(first));
    let event = harness.summary(place, Anchor::Turn(nothing));
    assert_eq!(
        refused(&mut harness, event),
        Rule::RootCoversNothingNew,
        "a turn without rounds adds nothing"
    );
    assert_consistent(&harness);
}

#[test]
fn a_session_without_a_round_has_nothing_to_summarise() {
    let mut harness = Harness::new();
    let (_, turn) = harness.finished_turn();
    let event = harness.summary(RootPlace::AfterTurn(turn), Anchor::Turn(turn));
    assert_eq!(refused(&mut harness, event), Rule::RootCoversNothingNew);
}

#[test]
fn kept_messages_are_covered_in_order_and_named_once() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let other = harness.turn_of(1);
    let second = regenerate(&mut harness, other);
    let (_, third) = harness.start_turn();
    harness.run_rounds(third, 1);
    let early = steer(&mut harness);
    harness.run_rounds(third, 1);
    let late = steer(&mut harness);
    let place = before(third, 3);
    let anchor = round(third, 2);
    let (one, two) = (
        user_message(&harness, first),
        user_message(&harness, second),
    );
    for wrong in [
        vec![two, one],
        vec![one, one],
        vec![late],
        vec![user_message(&harness, other)],
        vec![MessageId::from_bytes([9; 16])],
    ] {
        let mut event = harness.summary(place, anchor);
        event.root.kept = kept(&wrong);
        assert_eq!(refused(&mut harness, event), Rule::InvalidKeptMessage);
    }
    let mut event = harness.summary(place, anchor);
    let all = kept(&[one, two, user_message(&harness, third), early]);
    event.root.kept = all.clone();
    let id = event.root.head.id;
    let plan = harness.try_summary(event).unwrap();
    harness.commit(plan);
    assert_eq!(harness.rows.roots[&id].root.kept, all);
    assert_consistent(&harness);
}

#[test]
fn a_carried_plan_was_carried_out_in_the_covered_range() {
    let mut harness = Harness::new();
    let (first, plan) = harness.plan_turn();
    let carrying = |harness: &mut Harness, place, anchor| {
        let mut event = harness.summary(place, anchor);
        if let RootSeed::Summary { carried_plan, .. } = &mut event.root.seed {
            *carried_plan = Some(plan);
        }
        event
    };
    let event = carrying(
        &mut harness,
        RootPlace::AfterTurn(first),
        Anchor::Turn(first),
    );
    assert_eq!(refused(&mut harness, event), Rule::PlanMismatch);
    let (item, second, _) = harness.start_fresh(plan);
    harness.run_rounds(second, 2);
    harness.complete(item, CompletionPath::Completed);
    let event = carrying(&mut harness, RootPlace::AfterTurn(second), round(second, 1));
    let plan = harness.try_summary(event).unwrap();
    harness.commit(plan);
    assert_consistent(&harness);
}

#[test]
fn an_undo_holds_summaries_off_until_the_next_root() {
    let mut harness = Harness::new();
    let first = harness.turn_of(3);
    let place = RootPlace::AfterTurn(first);
    let one = harness.summarise(place, round(first, 1));
    let two = harness.summarise(place, round(first, 2));
    let back = start(Some(one), AutoHold::UntilFull);
    let plan = harness.select(first, back).unwrap();
    harness.commit(plan);
    assert_eq!(starts(&harness, first), (WHOLE, back));
    let none = start(None, AutoHold::UntilFull);
    let plan = harness.select(first, none).unwrap();
    harness.commit(plan);
    assert_consistent(&harness);

    // Forward again clears the hold, and so does a new root.
    let again = start(Some(two), AutoHold::None);
    let plan = harness.select(first, again).unwrap();
    harness.commit(plan);
    assert_eq!(starts(&harness, first), (WHOLE, again));
    let plan = harness.select(first, none).unwrap();
    harness.commit(plan);
    let child = harness.turn_of(1);
    assert_eq!(
        starts(&harness, child),
        (none, none),
        "the child inherits it"
    );
    let new = harness.summarise(RootPlace::AfterTurn(child), Anchor::Turn(child));
    let new = start(Some(new), AutoHold::None);
    assert_eq!(starts(&harness, child), (none, new));
    assert_consistent(&harness);
}

#[test]
fn a_hold_stays_on_its_branch() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let root = harness.summarise(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let summarised = start(Some(root), AutoHold::None);
    let second = harness.turn_of(1);
    let none = start(None, AutoHold::UntilFull);
    let plan = harness.select(second, none).unwrap();
    harness.commit(plan);
    let other = regenerate(&mut harness, second);
    assert_eq!(starts(&harness, other), (summarised, summarised));
    assert_eq!(starts(&harness, second), (summarised, none));
    assert_eq!(starts(&harness, first), (WHOLE, summarised));
}

#[test]
fn an_undone_opening_summary_does_not_come_back_with_a_regenerate() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let (item, second) = harness.start_turn();
    let opening = harness.summarise(before(second, 1), Anchor::Turn(first));
    harness.run_rounds(second, 2);
    harness.complete(item, CompletionPath::Completed);
    let none = start(None, AutoHold::UntilFull);
    let plan = harness.select(second, none).unwrap();
    harness.commit(plan);
    assert_eq!(starts(&harness, second), (none, none));

    // A root made after the undo covers the turn itself, so it is no entry for it.
    let later = harness.summarise(RootPlace::AfterTurn(second), round(second, 1));
    let later = start(Some(later), AutoHold::None);
    assert_eq!(starts(&harness, second), (none, later));

    let back = start(Some(opening), AutoHold::None);
    let plan = harness.select(second, back).unwrap();
    harness.commit(plan);
    assert_eq!(starts(&harness, second), (back, back));
    let plan = harness.select(second, later).unwrap();
    harness.commit(plan);
    assert_eq!(starts(&harness, second), (none, later));
    let again = regenerate(&mut harness, second);
    assert_eq!(starts(&harness, again), (none, none));
    assert_consistent(&harness);
}

#[test]
fn a_turn_can_go_back_to_the_root_and_hold_it_began_with() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let older = harness.summarise(RootPlace::AfterTurn(first), round(first, 1));
    harness.summarise(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let held = start(Some(older), AutoHold::UntilFull);
    let plan = harness.select(first, held).unwrap();
    harness.commit(plan);
    let second = harness.turn_of(1);
    let none = start(None, AutoHold::UntilFull);
    for chosen in [none, held, none] {
        let plan = harness.select(second, chosen).unwrap();
        harness.commit(plan);
        assert_eq!(starts(&harness, second), (held, chosen));
    }
    let unheld = start(Some(older), AutoHold::None);
    let refused = rule_of(harness.select(second, unheld));
    assert_eq!(refused, Rule::ContextStartMismatch);
    assert_consistent(&harness);
}

#[test]
fn a_selection_outside_the_leaf_and_its_roots_is_refused() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let root = harness.summarise(RootPlace::AfterTurn(first), round(first, 1));
    let second = harness.turn_of(1);
    let foreign = harness.summarise(RootPlace::AfterTurn(second), Anchor::Turn(first));
    let other = regenerate(&mut harness, second);
    let hold = AutoHold::UntilFull;
    let cases = [
        (first, None, hold, Rule::NotIdleLeaf),
        (second, None, hold, Rule::NotIdleLeaf),
        (other, Some(foreign), AutoHold::None, Rule::RootOffBranch),
        (
            other,
            Some(ContextRootId::from_bytes([9; 16])),
            AutoHold::None,
            Rule::UnknownRoot,
        ),
        (other, Some(root), AutoHold::None, Rule::RootAlreadySelected),
        (other, None, AutoHold::None, Rule::ContextStartMismatch),
    ];
    for (turn, root, hold, rule) in cases {
        assert_eq!(rule_of(harness.select(turn, start(root, hold))), rule);
    }
    let (_, running) = harness.start_turn();
    let chosen = start(None, hold);
    assert_eq!(rule_of(harness.select(running, chosen)), Rule::NotIdleLeaf);
}

#[test]
fn a_selection_names_an_item_of_its_commit() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    harness.summarise(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let event = hn_code_session::ContextRootSelected {
        turn_id: first,
        start: start(None, AutoHold::UntilFull),
        item_id: ItemId::from_bytes([9; 16]),
    };
    assert_eq!(rule_of(harness.try_event(event)), Rule::UnknownItem);
}

#[test]
fn a_fresh_start_reads_only_its_plan() {
    let mut harness = Harness::new();
    let (first, plan) = harness.plan_turn();
    let old = harness.summarise(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let (item, second, root) = harness.start_fresh(plan);
    let fresh = start(Some(root), AutoHold::None);
    assert_eq!(starts(&harness, second), (fresh, fresh));
    assert_eq!(harness.rows.turns[&second].plan_id, Some(plan));
    let stored = &harness.rows.roots[&root].root;
    assert_eq!(stored.head.previous, Some(old));
    assert_eq!(
        stored.head.anchor, harness.rows.roots[&old].root.head.anchor,
        "both may share an anchor"
    );
    assert_consistent(&harness);
    harness.run_rounds(second, 1);
    harness.complete(item, CompletionPath::Completed);

    let again = regenerate(&mut harness, second);
    assert_eq!(starts(&harness, again), (fresh, fresh));
    assert_eq!(harness.rows.turns[&again].plan_id, Some(plan));
    assert_consistent(&harness);

    // Another branch from the planning turn still reads the discussion.
    let leaf = harness.enqueue(ItemPayload::Turn(TurnPayload::SetActiveBranch {
        leaf: first,
    }));
    let at = harness.now();
    let plan = harness
        .session
        .apply_set_active_branch(leaf, at, &mut harness.ids)
        .unwrap();
    harness.commit(plan);
    let talk = harness.turn_of(1);
    let summarised = start(Some(old), AutoHold::None);
    assert_eq!(starts(&harness, talk), (summarised, summarised));
    assert_consistent(&harness);
}

#[test]
fn a_fresh_start_and_its_root_are_one_commit() {
    let mut harness = Harness::new();
    let grandparent = harness.turn_of(1);
    let (parent, plan) = harness.plan_turn();
    let item = harness.accept(plan, PlanStart::Fresh);
    let turn = TurnId::from_bytes([0xc1; 16]);
    let good = harness.plan_root(turn, parent, plan);
    let named = (turn, good.root.head.id, plan);

    let missing = harness.fresh_start(item, parent, named, None);
    assert_eq!(rule_of(missing), Rule::MissingPlanRoot);
    let change = |change: fn(&mut ContextRootCreated)| {
        let mut event = good.clone();
        change(&mut event);
        Some(event)
    };
    let other_id = change(|event| event.root.head.id = ContextRootId::from_bytes([9; 16]));
    let other_plan = change(|event| event.root.seed = RootSeed::Plan(PlanId::from_bytes([9; 16])));
    for event in [other_id, other_plan] {
        let result = harness.fresh_start(item, parent, named, event);
        assert_eq!(rule_of(result), Rule::MissingPlanRoot);
    }
    let summary = harness.summary(RootPlace::AfterTurn(parent), Anchor::Turn(parent));
    let result = harness.fresh_start(item, parent, named, Some(summary));
    assert_eq!(rule_of(result), Rule::MissingPlanRoot);

    let mut late = good.clone();
    late.root.head.place = before(turn, 2);
    let result = harness.fresh_start(item, parent, named, Some(late));
    assert_eq!(rule_of(result), Rule::InvalidRootPlace);
    for anchor in [Anchor::Turn(grandparent), round(parent, 1)] {
        let mut event = good.clone();
        event.root.head.anchor = anchor;
        let result = harness.fresh_start(item, parent, named, Some(event));
        assert_eq!(rule_of(result), Rule::InvalidRootAnchor);
    }
    let mut event = good.clone();
    event.root.head.previous = Some(ContextRootId::from_bytes([9; 16]));
    let result = harness.fresh_start(item, parent, named, Some(event));
    assert_eq!(rule_of(result), Rule::PreviousRootMismatch);

    let started = harness.fresh_start(item, parent, named, Some(good.clone()));
    harness.commit(started.unwrap());
    let stray = harness.plan_root(turn, parent, plan);
    assert_eq!(refused(&mut harness, stray), Rule::MisplacedPlanRoot);
    assert_consistent(&harness);
}

#[test]
fn restore_refuses_roots_that_contradict_the_tree() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let other = harness.turn_of(1);
    let place = RootPlace::AfterTurn(other);
    let one = harness.summarise(place, Anchor::Turn(first));
    harness.summarise(place, Anchor::Turn(other));
    let good = harness.rows.snapshot(&harness.session);
    SessionState::restore(&good).unwrap();
    let unknown = ContextRootId::from_bytes([9; 16]);
    let detail = |change: &dyn Fn(&mut hn_code_session::SessionSnapshot)| {
        let mut snapshot = good.clone();
        change(&mut snapshot);
        match SessionState::restore(&snapshot).unwrap_err().kind() {
            ErrorKind::Corrupt {
                entity: SessionEntity::ContextRoot,
                detail,
            } => detail,
            other => panic!("expected a corrupt root, got {other:?}"),
        }
    };
    let at = good.roots.iter().position(|it| it.id == one).unwrap();
    let newest = 1 - at;
    assert_eq!(detail(&|it| it.roots.clear()), "start");
    assert_eq!(
        detail(&|it| it.roots[at].previous = Some(unknown)),
        "previous"
    );
    let cycle = good.roots[newest].id;
    assert_eq!(detail(&|it| it.roots[at].previous = Some(cycle)), "cycle");
    let nowhere = TurnId::from_bytes([9; 16]);
    assert_eq!(
        detail(&|it| it.roots[at].place = RootPlace::AfterTurn(nowhere)),
        "place"
    );
    assert_eq!(
        detail(&|it| it.roots[at].anchor = round(first, 2)),
        "anchor"
    );
    assert_eq!(
        detail(&|it| {
            it.roots[at].place = RootPlace::AfterTurn(first);
            it.roots[at].anchor = Anchor::Turn(other);
        }),
        "anchor"
    );
    let on_first = |it: &mut hn_code_session::SessionSnapshot| {
        let turn = it.turns.iter_mut().find(|turn| turn.turn_id == first);
        turn.unwrap().exit.root = Some(cycle);
    };
    assert_eq!(detail(&on_first), "start");
}

#[test]
fn a_malformed_root_body_is_refused() {
    let mut harness = Harness::new();
    let first = harness.turn_of(2);
    let mut event = harness.summary(RootPlace::AfterTurn(first), round(first, 1));
    event.root.kept = BoundedVec::new(vec![KeptMessage {
        message: user_message(&harness, first),
        kept_bytes: NonZeroU32::new(3),
    }])
    .unwrap();
    let good = event_records::ContextRootCreated::try_from(event.clone()).unwrap();
    assert_eq!(ContextRootCreated::try_from(good.clone()).unwrap(), event);
    let field = |change: &dyn Fn(&mut event_records::ContextRootCreated)| {
        let mut body = good.clone();
        change(&mut body);
        match ContextRootCreated::try_from(body).unwrap_err().kind() {
            ErrorKind::InvalidEvent { field } => field,
            other => panic!("expected an invalid event, got {other:?}"),
        }
    };
    let summary = |change: fn(&mut event_records::SummarySeed)| {
        move |body: &mut event_records::ContextRootCreated| {
            if let ContextSeed::Summary(seed) = &mut body.seed {
                change(seed);
            }
        }
    };
    assert_eq!(field(&|body| body.before_round = Some(0)), "before_round");
    assert_eq!(field(&|body| body.anchor_round = Some(0)), "anchor_round");
    assert_eq!(field(&|body| body.seed = ContextSeed::Plan), "plan_id");
    assert_eq!(field(&summary(|seed| seed.requests = 0)), "requests");
    assert_eq!(
        field(&summary(
            |seed| seed.method = event_records::SummaryMethod::Unknown(9)
        )),
        "summary_method"
    );
    assert_eq!(
        field(&summary(|seed| {
            seed.content = event_records::Content::Inline(event_records::BoundedText::default());
        })),
        "content"
    );
    let zero = event_records::KeptMessage {
        message_id: MessageId::from_bytes([1; 16]),
        kept_bytes: Some(0),
    };
    assert_eq!(
        field(&|body| body.kept_messages = BoundedVec::new(vec![zero]).unwrap()),
        "kept_bytes"
    );
    event.run = None;
    let error = event_records::ContextRootCreated::try_from(event).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::InvalidEvent { field: "seed" });
}

#[test]
fn debug_output_of_a_root_holds_no_text() {
    let mut harness = Harness::new();
    let first = harness.turn_of(1);
    let event = harness.summary(RootPlace::AfterTurn(first), Anchor::Turn(first));
    let shown = format!("{event:?}");
    assert!(shown.contains("Summary"), "{shown}");
    assert!(!shown.contains("a summary"), "{shown}");
}
