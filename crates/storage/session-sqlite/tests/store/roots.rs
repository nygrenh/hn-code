//! Commits context roots through the store and checks what a context read returns.
use std::num::{NonZeroU16, NonZeroU32};

use event_records::{BoundedText, BoundedVec, Content, FinishReason, Usage};
use session::{
    Anchor, AutoHold, BranchTurn, CompletionPath, ContextLimits, ContextRead, ContextRoot,
    ContextRootCreated, ContextRootSelected, ContextStart, ContextSummaryStarted, ContextView,
    Error, IdSource, KeptMessage, MessageOrigin, PlannedCommit, RootHead, RootPlace, RootSeed,
    SessionDb, SummaryCause, SummaryMethod, SummaryRun, ThinkingRead,
    re_exports::{Actor, ContextRootId, ItemId, SummaryId, TurnId},
};
use work_queue::{
    Delivery, EditCommand, EnqueueCommand, FinishOutcome, ItemPayload, Lane, TurnOverrides,
    TurnPayload,
};

use crate::support::{Fixture, model, turn_payload};

/// A read without a limit.
pub const WHOLE: ContextLimits = ContextLimits {
    max_bytes: u64::MAX,
    thinking: ThinkingRead::Keep,
};

pub fn round(turn: TurnId, round: u32) -> Anchor {
    Anchor::Round {
        turn,
        round: NonZeroU32::new(round).unwrap(),
    }
}

pub fn before(turn: TurnId, round: u32) -> RootPlace {
    RootPlace::BeforeRound {
        turn,
        round: NonZeroU32::new(round).unwrap(),
    }
}

pub fn start(root: Option<ContextRootId>, hold: AutoHold) -> ContextStart {
    ContextStart { root, hold }
}

/// The view of a read that fits.
pub fn whole(read: ContextRead) -> ContextView {
    match read {
        ContextRead::Fits(view) => view,
        ContextRead::DoesNotFit { bytes, .. } => panic!("{bytes} bytes did not fit"),
    }
}

impl Fixture {
    pub fn in_effect(&self, turn: TurnId) -> Option<ContextRootId> {
        let turn = self.session.state().tree().turn(turn).unwrap();
        turn.exit.root
    }

    pub async fn run_rounds(&mut self, turn: TurnId, rounds: u32) {
        for _ in 0..rounds {
            let round = self.open_round(turn).await;
            self.close_round(turn, round, FinishReason::EndTurn).await;
        }
    }

    /// A finished turn of `rounds` rounds.
    pub async fn turn_of(&mut self, rounds: u32) -> TurnId {
        let (item, turn) = self.start_turn().await;
        self.run_rounds(turn, rounds).await;
        self.complete(item, CompletionPath::Completed).await;
        turn
    }

    pub fn summary(&mut self, place: RootPlace, anchor: Anchor) -> ContextRootCreated {
        let id = *self.item_id().as_bytes();
        ContextRootCreated {
            root: ContextRoot {
                head: RootHead {
                    id: ContextRootId::from_bytes(id),
                    previous: self.in_effect(place.turn()),
                    place,
                    anchor,
                },
                seed: RootSeed::Summary {
                    summary: SummaryId::from_bytes(id),
                    text: Content::Inline(BoundedText::new("a summary").unwrap()),
                    carried_plan: None,
                },
                kept: BoundedVec::empty(),
            },
            run: Some(SummaryRun {
                method: SummaryMethod::Whole,
                requests: 1,
                usage: Usage::default(),
                served_model: None,
                served_provider: None,
                latency_ms: 1,
            }),
        }
    }

    /// The start of a run at `place`, for `item`.
    pub fn run_started(
        &self,
        summary_id: SummaryId,
        place: RootPlace,
        item_id: ItemId,
    ) -> ContextSummaryStarted {
        ContextSummaryStarted {
            summary_id,
            item_id,
            place,
            cause: match place {
                RootPlace::AfterTurn(_) => SummaryCause::Command { focus: None },
                RootPlace::BeforeRound { .. } => SummaryCause::Automatic,
            },
            choice_id: None,
            prompt_version: NonZeroU16::MIN,
            writer: model(),
            tokens_before: 9,
        }
    }

    /// The whole run of a summary in one commit: its item, its start and its root.
    pub fn try_summary(&mut self, event: ContextRootCreated) -> Result<PlannedCommit, Error> {
        let summary = summary_of(&event.root);
        let place = event.root.head.place;
        let command = matches!(place, RootPlace::AfterTurn(_));
        let running = self.session.state().running().map(|run| run.item_id());
        let item = match running {
            Some(item) if !command => item,
            _ => self.item_id(),
        };
        let started = self.run_started(summary, place, item);
        let by = self.by();
        let payload = ItemPayload::Turn(TurnPayload::Summarise { focus: None });
        let enqueue = EnqueueCommand::new(
            Lane::Turn,
            payload,
            TurnOverrides::default(),
            Delivery::NextTurn,
        )
        .unwrap();
        self.build(|builder, ids| {
            if command {
                let queued = builder.session().queue().enqueue(item, &enqueue, by);
                builder.queue(queued.unwrap());
            }
            builder.event(ids.event_id()?, by.by, started)?;
            if command {
                let claimed = builder.session().queue().claim(item, by);
                builder.queue(claimed.unwrap());
            }
            builder.event(ids.event_id()?, Actor::Master, event)?;
            if command {
                let outcome = FinishOutcome::Succeeded;
                let finished = builder.session().queue().finish(item, outcome, by);
                builder.queue_all(finished.unwrap());
            }
            Ok(())
        })
    }

    pub async fn commit_summary(&mut self, event: ContextRootCreated) {
        let plan = self.try_summary(event).unwrap();
        self.commit(plan).await;
    }

    pub async fn summarise(&mut self, place: RootPlace, anchor: Anchor) -> ContextRootId {
        let event = self.summary(place, anchor);
        let id = event.root.head.id;
        self.commit_summary(event).await;
        id
    }

    /// Selects `chosen` after `turn`, with an item that lives in the same commit.
    pub fn select(&mut self, turn: TurnId, chosen: ContextStart) -> Result<PlannedCommit, Error> {
        let item = self.item_id();
        let by = self.by();
        let command = EnqueueCommand::new(
            Lane::Turn,
            turn_payload(),
            TurnOverrides::default(),
            Delivery::NextTurn,
        )
        .unwrap();
        self.build(|builder, ids| {
            let queued = builder.session().queue().enqueue(item, &command, by);
            builder.queue(queued.unwrap());
            let event = ContextRootSelected {
                turn_id: turn,
                start: chosen,
                item_id: item,
            };
            builder.event(ids.event_id()?, by.by, event)?;
            let cancel = EditCommand::Cancel {
                item,
                expected: None,
            };
            let cancelled = builder.session().queue().edit(&cancel, by).unwrap();
            builder.queue_all(cancelled);
            Ok(())
        })
    }

    /// Every turn from the first one to `leaf`, read one by one.
    pub async fn branch(&self, leaf: TurnId) -> Vec<BranchTurn> {
        let mut turns = Vec::new();
        let mut next = Some(leaf);
        while let Some(turn) = next {
            let turn = self.db.read_turn(turn).await.expect("turn");
            next = turn.turn.parent_turn_id;
            turns.push(turn);
        }
        turns.reverse();
        turns
    }

    /// Checks every context read against a walk of the whole branch that is cut afterwards.
    pub async fn assert_reads_match_a_full_walk(&self) {
        let snapshot = self.db.load().await.expect("load");
        for row in &snapshot.turns {
            let view = whole(
                self.db
                    .read_context(row.turn_id, WHOLE)
                    .await
                    .expect("read"),
            );
            assert_eq!(view.root.as_ref().map(|root| root.id), row.exit.root);
            let anchor = row.exit.root.map(|id| {
                let root = snapshot.roots.iter().find(|root| root.id == id);
                root.expect("a stored root").anchor
            });
            let mut expected = Vec::new();
            let branch = self.branch(row.turn_id).await;
            let mut covered = anchor.is_some();
            for turn in branch {
                let id = turn.turn.turn_id;
                let first = match anchor {
                    Some(anchor) if covered => {
                        covered = anchor.turn() != id;
                        match anchor.round() {
                            Some(last) if !covered => last.get() + 1,
                            _ => continue,
                        }
                    }
                    _ => 0,
                };
                let messages: Vec<_> = turn
                    .messages
                    .iter()
                    .filter(|message| message.before_round >= first)
                    .map(|message| message.message_id)
                    .collect();
                let rounds = turn.rounds.iter().map(|round| round.round);
                let rounds: Vec<_> = rounds.filter(|round| *round >= first).collect();
                expected.push((id, messages, rounds));
            }
            assert!(!covered, "the anchor is on the branch");
            let read: Vec<_> = view
                .turns
                .iter()
                .map(|turn| {
                    let messages = turn.messages.iter().map(|it| it.message_id).collect();
                    let rounds = turn.rounds.iter().map(|it| it.round).collect();
                    (turn.turn.turn_id, messages, rounds)
                })
                .collect();
            assert_eq!(read, expected);
        }
    }

    /// Commits the first valid summary at `place` whose anchor lies `choice` or more back.
    pub async fn any_summary(&mut self, place: RootPlace, choice: usize) {
        let path = self
            .session
            .state()
            .tree()
            .path_from(place.turn(), usize::MAX);
        let mut anchors = Vec::new();
        for turn in &path {
            anchors.push(Anchor::Turn(*turn));
            let rounds = self.session.state().tree().turn(*turn).unwrap().rounds;
            anchors.extend((1..=rounds).map(|it| round(*turn, it)));
        }
        let shift = choice % anchors.len();
        anchors.rotate_left(shift);
        let first = self.branch(place.turn()).await.remove(0);
        for anchor in anchors {
            let mut event = self.summary(place, anchor);
            event.root.kept = first_message(&first);
            if let Ok(plan) = self.try_summary(event) {
                self.commit(plan).await;
                return;
            }
        }
    }

    /// Commits a random valid selection after the active leaf, if one exists.
    pub async fn any_selection(&mut self, choice: usize) {
        let Some(leaf) = self.session.state().tree().active_leaf() else {
            return;
        };
        let snapshot = self.db.load().await.expect("load");
        let mut roots: Vec<_> = snapshot.roots.iter().map(|root| Some(root.id)).collect();
        roots.push(None);
        let shift = choice % roots.len();
        roots.rotate_left(shift);
        for root in roots {
            for hold in [AutoHold::None, AutoHold::UntilFull] {
                if let Ok(plan) = self.select(leaf, start(root, hold)) {
                    self.commit(plan).await;
                    return;
                }
            }
        }
    }
}

/// Keeps the user message that opens a branch, which every anchor covers.
fn first_message(turn: &BranchTurn) -> BoundedVec<KeptMessage, 128> {
    let message = turn.messages.iter().find(|it| it.before_round == 0);
    let message = message.expect("a turn has a message");
    assert_eq!(message.origin, MessageOrigin::User);
    BoundedVec::new(vec![KeptMessage {
        message: message.message_id,
        kept_bytes: NonZeroU32::new(2),
    }])
    .unwrap()
}

/// The run a summary root came from.
fn summary_of(root: &ContextRoot) -> SummaryId {
    match root.seed {
        RootSeed::Summary { summary, .. } => summary,
        RootSeed::Plan(_) => panic!("a summary"),
    }
}
