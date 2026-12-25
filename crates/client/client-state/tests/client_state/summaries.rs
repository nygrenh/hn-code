//! Summaries from the event chain: runs, roots, undo and redo, and what everything cost.

use event_records::{
    AutoHold, BoundedVec, Content, ContextRootCreated, ContextRootSelected, ContextSeed,
    ContextSummaryFailed, ContextSummaryStarted, EventBody, ExtList, FailureClass as RecordClass,
    KeptMessage, SummaryCause as RecordCause, SummaryFailure, SummaryMethod, SummarySeed,
    TurnFinished, TurnOutcome, Usage, re_exports::PicoUsd,
};
use hn_code_client_state::view::{
    ContentView, ContextAnchor, ContextChoice, ContextPlace, ContextSeed as Seed, CostView,
    FailureClass, IntegrityFault, Mutation, ProjectionState, RootStanding, SessionChange,
    SessionView, SummaryCause, SummaryMark, SummaryProblem, SummaryState, TurnPhase, WorkStatus,
};
use id_base::{ContextRootId, ItemId, MessageId, ProfileId, SummaryId, TurnId};
use protocol::{ClientBody, ServerBody, SessionEvents, SubId, SummaryProgress};

use crate::common::{Chain, Harness, SESSION, master, qsession, session_changes, turn_started};

const FIRST: TurnId = TurnId::from_bytes([50; 16]);
const SECOND: TurnId = TurnId::from_bytes([51; 16]);

const THIRD: TurnId = TurnId::from_bytes([52; 16]);

const fn run(byte: u8) -> SummaryId {
    SummaryId::from_bytes([byte; 16])
}

const fn root(byte: u8) -> ContextRootId {
    ContextRootId::from_bytes([byte; 16])
}

fn usage(input: u64, cost: u64) -> Usage {
    Usage {
        input,
        cost: Some(PicoUsd::from_pico(cost)),
        ..Usage::default()
    }
}

fn finished(turn: TurnId, usage: Usage) -> EventBody {
    TurnFinished {
        turn_id: turn,
        outcome: TurnOutcome::Completed,
        cut: None,
        failure_class: None,
        message: None,
        provider_detail: None,
        stop_item_id: None,
        effects: None,
        interrupt_reason: None,
        cleanup_incomplete: false,
        usage,
        rounds: 1,
        active_ms: 1,
        wall_ms: 1,
        changes: None,
        ext: ExtList::empty(),
    }
    .into()
}

fn started(id: u8, focus: Option<&str>) -> EventBody {
    ContextSummaryStarted {
        summary_id: run(id),
        item_id: ItemId::from_bytes([id; 16]),
        at_turn_id: SECOND,
        before_round: None,
        cause: RecordCause::Command,
        focus: focus.map(|focus| focus.try_into().unwrap()),
        choice_id: None,
        prompt_version: 1,
        profile_id: ProfileId::from_bytes([7; 16]),
        provider_kind: "openai".try_into().unwrap(),
        model: "gpt".try_into().unwrap(),
        tokens_before: 9_000,
        ext: ExtList::empty(),
    }
    .into()
}

fn failed(id: u8, cost: u64) -> EventBody {
    ContextSummaryFailed {
        summary_id: run(id),
        failure: SummaryFailure::Model(RecordClass::ProviderTimeout),
        message: Some("took too long".try_into().unwrap()),
        method: Some(SummaryMethod::Whole),
        requests: 1,
        usage: usage(100, cost),
        latency_ms: 5,
        ext: ExtList::empty(),
    }
    .into()
}

fn created(id: u8, previous: Option<u8>, cost: u64) -> EventBody {
    ContextRootCreated {
        root_id: root(id),
        previous_root_id: previous.map(root),
        at_turn_id: SECOND,
        before_round: None,
        anchor_turn_id: FIRST,
        anchor_round: None,
        seed: ContextSeed::Summary(Box::new(SummarySeed {
            summary_id: run(id),
            content: Content::Inline("## Goal".try_into().unwrap()),
            method: SummaryMethod::Whole,
            requests: 2,
            usage: usage(1_000, cost),
            served_model: None,
            served_provider: None,
            latency_ms: 40,
        })),
        plan_id: None,
        kept_messages: BoundedVec::new(vec![KeptMessage {
            message_id: MessageId::from_bytes([1; 16]),
            kept_bytes: Some(12),
        }])
        .unwrap(),
        ext: ExtList::empty(),
    }
    .into()
}

fn selected(turn: TurnId, root: Option<ContextRootId>) -> EventBody {
    ContextRootSelected {
        turn_id: turn,
        root_id: root,
        hold: AutoHold::UntilFull,
        item_id: ItemId::from_bytes([99; 16]),
        ext: ExtList::empty(),
    }
    .into()
}

/// A session of two finished turns.
struct Script {
    harness: Harness,
    sub: SubId,
    chain: Chain,
}

impl Script {
    fn new() -> Self {
        let mut harness = Harness::ready();
        let sub = harness.open_session();
        let mut chain = Chain::new(SESSION);
        let events = vec![chain.genesis(master())];
        harness.push(sub, ServerBody::SessionEvents(SessionEvents { events }));
        let mut script = Self {
            harness,
            sub,
            chain,
        };
        script.send(turn_started(FIRST, None, None));
        script.send(finished(FIRST, usage(10, 1)));
        script.send(turn_started(SECOND, Some(FIRST), None));
        script.send(finished(SECOND, usage(20, 2)));
        script
    }

    fn send(&mut self, event: EventBody) -> Vec<SessionChange> {
        let events = vec![self.chain.event(event)];
        let body = ServerBody::SessionEvents(SessionEvents { events });
        let effects = self.harness.push(self.sub, body);
        session_changes(&effects).into_iter().cloned().collect()
    }

    fn view(&self) -> SessionView {
        self.harness.session_view()
    }

    fn is_broken(&self) -> bool {
        matches!(&self.view().projection, ProjectionState::IntegrityFailed(failure)
            if failure.fault == IntegrityFault::InvalidProjection)
    }
}

#[test]
fn the_work_of_a_turn_is_its_summary_while_one_is_written() {
    let mut script = Script::new();
    script.send(turn_started(THIRD, Some(SECOND), None));
    let work = |script: &Script| WorkStatus::of(&script.view()).expect("a turn runs");
    assert_eq!(work(&script).summary, None);
    let EventBody::ContextSummaryStarted(mut event) = started(1, None) else {
        panic!("a started run");
    };
    event.at_turn_id = THIRD;
    event.before_round = Some(1);
    event.cause = RecordCause::Automatic;
    script.send(EventBody::ContextSummaryStarted(event));
    assert_eq!(work(&script).summary, Some(run(1)));
    script.send(failed(1, 5));
    assert_eq!(work(&script).summary, None);
}

#[test]
fn a_run_is_followed_from_its_start_to_its_root() {
    let mut script = Script::new();
    assert_eq!(
        script.send(started(1, Some("the parser"))),
        [SessionChange::Summary(run(1))]
    );
    let view = script.view();
    let running = view.summaries.running().expect("it runs");
    assert_eq!(running.focus.as_deref(), Some("the parser"));
    assert_eq!(
        (running.cause, running.tokens_before),
        (SummaryCause::Command, 9_000)
    );
    let after = ContextPlace {
        turn: SECOND,
        before_round: None,
    };
    assert_eq!((running.place, running.model.as_str()), (after, "gpt"));
    assert_eq!(running.spent(), None);
    let changes = script.send(created(1, None, 5));
    assert_eq!(
        changes,
        [
            SessionChange::Summary(run(1)),
            SessionChange::ContextRoot(SECOND)
        ]
    );
    let view = script.view();
    assert!(view.summaries.running().is_none());
    let made = view.current_root().expect("a root");
    let covered = ContextAnchor {
        turn: FIRST,
        round: None,
    };
    assert_eq!((made.place, made.anchor), (after, covered));
    assert_eq!(made.kept[0].kept_bytes, Some(12));
    let text = ContentView::Inline(String::from("## Goal"));
    assert_eq!(made.seed, Seed::Summary { run: run(1), text });
    assert!(
        matches!(view.summaries.runs[0].state, SummaryState::Written { root: id, spent, .. }
        if id == root(1) && spent.requests == 2)
    );
}

#[test]
fn the_total_counts_every_turn_and_every_run_also_failed_ones() {
    let mut script = Script::new();
    script.send(started(1, None));
    script.send(failed(1, 30));
    script.send(started(2, None));
    script.send(created(2, None, 400));
    script.send(selected(SECOND, None));
    let view = script.view();
    let SummaryState::Failed {
        problem, message, ..
    } = &view.summaries.runs[0].state
    else {
        panic!("it failed");
    };
    let class = SummaryProblem::Model(FailureClass::ProviderTimeout);
    assert_eq!(
        (*problem, message.as_deref()),
        (class, Some("took too long"))
    );
    let total = view.total_usage();
    assert_eq!(total.input, 10 + 20 + 100 + 1_000);
    let cost = usage(0, 1 + 2 + 30 + 400).cost;
    assert_eq!(
        total.cost,
        cost.map(|cost| CostView::from_pico(cost.as_pico()))
    );
}

#[test]
fn undo_goes_back_one_root_and_redo_brings_the_newest_one_back() {
    let mut script = Script::new();
    assert_eq!(
        (script.view().undo_root(), script.view().redo_root()),
        (None, None)
    );
    for (id, previous) in [(1, None), (2, Some(1))] {
        script.send(started(id, None));
        script.send(created(id, previous, 1));
    }
    let choice = |root| Some(ContextChoice { turn: SECOND, root });
    assert_eq!(script.view().undo_root(), choice(Some(root(1))));
    assert_eq!(script.view().redo_root(), None);
    let changes = script.send(selected(SECOND, Some(root(1))));
    assert_eq!(changes, [SessionChange::ContextRoot(SECOND)]);
    assert_eq!(script.view().undo_root(), choice(None));
    assert_eq!(script.view().redo_root(), choice(Some(root(2))));
    script.send(selected(SECOND, None));
    assert_eq!(
        (script.view().undo_root(), script.view().current_root()),
        (None, None)
    );
    assert_eq!(script.view().redo_root(), choice(Some(root(2))));
    // A turn that began without a summary has none to bring back.
    script.send(turn_started(THIRD, Some(SECOND), None));
    script.send(finished(THIRD, usage(1, 1)));
    assert_eq!(script.view().redo_root(), None);
}

#[test]
fn every_mark_has_its_place_and_says_whether_it_is_in_use() {
    let mut script = Script::new();
    script.send(started(1, None));
    script.send(failed(1, 1));
    for (id, previous) in [(2, None), (3, Some(2))] {
        script.send(started(id, None));
        script.send(created(id, previous, 1));
    }
    let view = script.view();
    let marks: Vec<_> = view.summaries.marks().collect();
    assert!(marks.iter().all(|(place, _)| place.turn == SECOND));
    assert!(matches!(marks[0].1, SummaryMark::Run(failed) if failed.id == run(1)));
    assert!(matches!(marks[1].1, SummaryMark::Root(made) if made.id == root(2)));
    assert!(matches!(marks[2].1, SummaryMark::Root(made) if made.id == root(3)));
    let standing = |view: &SessionView| [2, 3].map(|id| view.root_standing(root(id)));
    let (used, replaced) = (Some(RootStanding::InUse), Some(RootStanding::Replaced));
    assert_eq!(standing(&view), [replaced, used]);
    script.send(selected(SECOND, Some(root(2))));
    let undone = Some(RootStanding::Undone);
    assert_eq!(standing(&script.view()), [used, undone]);
    script.send(selected(SECOND, None));
    assert_eq!(standing(&script.view()), [undone, undone]);
    // Another version of the second message has nothing of it.
    script.send(turn_started(THIRD, Some(FIRST), None));
    let events = vec![crate::branches::set_leaf(&mut script.chain, THIRD)];
    let body = ServerBody::SessionEvents(SessionEvents { events });
    script.harness.push(script.sub, body);
    assert_eq!(standing(&script.view()), [None, None]);
}

#[test]
fn a_summary_from_before_the_last_turn_can_be_undone_and_brought_back() {
    let mut script = Script::new();
    script.send(started(1, None));
    script.send(created(1, None, 1));
    let mut next = turn_started(THIRD, Some(SECOND), None);
    let EventBody::TurnStarted(turn) = &mut next else {
        panic!("a turn");
    };
    turn.context_root_id = Some(root(1));
    script.send(next);
    assert_eq!(script.view().undo_root(), None, "the turn runs");
    script.send(finished(THIRD, usage(1, 1)));
    let choice = |root| Some(ContextChoice { turn: THIRD, root });
    assert_eq!(script.view().undo_root(), choice(None));
    script.send(selected(THIRD, None));
    assert_eq!(script.view().redo_root(), choice(Some(root(1))));
}

#[test]
fn a_chain_that_does_not_add_up_is_not_shown() {
    let wrong = [
        vec![failed(1, 1)],
        vec![created(1, None, 1)],
        vec![started(1, None), started(2, None)],
        vec![started(1, None), failed(2, 1)],
        vec![started(1, None), created(1, Some(9), 1)],
        vec![selected(SECOND, Some(root(9)))],
    ];
    for events in wrong {
        let mut script = Script::new();
        for event in events {
            assert!(!script.is_broken());
            script.send(event);
        }
        assert!(script.is_broken());
    }
}

#[test]
fn the_changes_are_sent_as_work_for_the_turn_lane() {
    let mut harness = Harness::ready();
    let (_, effects) = harness.mutate(Mutation::Summarise {
        session: qsession(),
        focus: Some(String::from("the parser")),
    });
    let sent = crate::fixtures::request(&effects, |body| {
        matches!(body, ClientBody::EnqueueSummarise(_))
    });
    assert!(matches!(&sent.1, ClientBody::EnqueueSummarise(it)
        if it.item.focus.as_deref() == Some("the parser")));
    let (_, effects) = harness.mutate(Mutation::SelectContextRoot {
        session: qsession(),
        turn: SECOND,
        root: Some(root(1)),
    });
    let sent = crate::fixtures::request(&effects, |body| {
        matches!(body, ClientBody::EnqueueSelectContextRoot(_))
    });
    assert!(matches!(&sent.1, ClientBody::EnqueueSelectContextRoot(it)
        if it.item.turn_id == SECOND && it.item.context_root_id == Some(root(1))));
}

#[test]
fn a_running_summary_shows_its_latest_phase_and_ignores_that_of_another_run() {
    let mut script = Script::new();
    script.send(started(1, None));
    let mut report = |id, phase, ahead| {
        let progress = SummaryProgress {
            summary_id: run(id),
            phase,
            ahead,
        };
        let sub = script.sub;
        script
            .harness
            .push(sub, ServerBody::SummaryProgress(progress));
        script.view().summaries.runs[0].state.clone()
    };
    let queued = SummaryState::Running {
        phase: Some(TurnPhase::QueuedForModel),
        ahead: Some(2),
    };
    assert_eq!(
        report(1, protocol::TurnPhase::QUEUED_FOR_MODEL, Some(2)),
        queued
    );
    assert_eq!(
        report(2, protocol::TurnPhase::WAITING_FOR_MODEL, None),
        queued
    );
    let writes = SummaryState::Running {
        phase: Some(TurnPhase::WaitingForModel),
        ahead: None,
    };
    assert_eq!(
        report(1, protocol::TurnPhase::WAITING_FOR_MODEL, None),
        writes
    );
    script.send(created(1, None, 5));
    let late = SummaryProgress {
        summary_id: run(1),
        phase: protocol::TurnPhase::WAITING_FOR_MODEL,
        ahead: None,
    };
    script
        .harness
        .push(script.sub, ServerBody::SummaryProgress(late));
    assert!(script.view().summaries.running().is_none());
}
