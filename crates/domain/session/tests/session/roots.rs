//! Builds real context roots on the harness, and tries random ones.

use std::num::{NonZeroU16, NonZeroU32};

use event_records::{BoundedText, BoundedVec, BranchCause, Content, Usage};
use hn_code_session::{
    ActiveBranchSet, Anchor, AutoHold, ContextRoot, ContextRootCreated, ContextRootSelected,
    ContextStart, ContextSummaryStarted, Error, IdSource, KeptMessage, PlannedCommit, RootHead,
    RootPlace, RootSeed, SummaryCause, SummaryMethod, SummaryRun, TurnLineage, TurnStarted,
    UserMessage,
    re_exports::{
        Actor, ContextRootId, FinishReason, ItemId, Mode, PlanId, PlanStart, SummaryId, TurnId,
    },
};
use work_queue::{EditCommand, EnqueueCommand, ItemPayload, Lane, TurnOverrides, TurnPayload};

use crate::fixtures::{Harness, model, profile, turn_payload};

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

impl Harness {
    pub fn root_id(&mut self) -> ContextRootId {
        ContextRootId::from_bytes(*self.item_id().as_bytes())
    }

    /// The root a request after `turn` uses.
    pub fn in_effect(&self, turn: TurnId) -> Option<ContextRootId> {
        let turn = self.session.state().tree().turn(turn).unwrap();
        turn.exit.root
    }

    pub fn run_rounds(&mut self, turn: TurnId, rounds: u32) {
        for _ in 0..rounds {
            let round = self.open_round(turn);
            self.close_round(turn, round, FinishReason::EndTurn);
        }
    }

    /// A finished turn of `rounds` rounds.
    pub fn turn_of(&mut self, rounds: u32) -> TurnId {
        let (item, turn) = self.start_turn();
        self.run_rounds(turn, rounds);
        self.complete(item, hn_code_session::CompletionPath::Completed);
        turn
    }

    /// The event of a valid summary, unless its place or anchor is not.
    pub fn summary(&mut self, place: RootPlace, anchor: Anchor) -> ContextRootCreated {
        let id = self.root_id();
        ContextRootCreated {
            root: ContextRoot {
                head: RootHead {
                    id,
                    previous: self.in_effect(place.turn()),
                    place,
                    anchor,
                },
                seed: RootSeed::Summary {
                    summary: SummaryId::from_bytes(*id.as_bytes()),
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

    pub fn try_event(
        &mut self,
        event: impl Into<hn_code_session::SessionEvent>,
    ) -> Result<PlannedCommit, Error> {
        self.build(|builder, ids| {
            let id = ids.event_id()?;
            builder.event(id, Actor::Master, event).map(|_| ())
        })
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
        let RootSeed::Summary { summary, .. } = event.root.seed else {
            return self.try_event(event);
        };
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
            work_queue::Delivery::NextTurn,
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
                let outcome = work_queue::FinishOutcome::Succeeded;
                let finished = builder.session().queue().finish(item, outcome, by);
                builder.queue_all(finished.unwrap());
            }
            Ok(())
        })
    }

    pub fn summarise(&mut self, place: RootPlace, anchor: Anchor) -> ContextRootId {
        let event = self.summary(place, anchor);
        let id = event.root.head.id;
        let plan = self.try_summary(event).unwrap();
        self.commit(plan);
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
            work_queue::Delivery::NextTurn,
        )
        .unwrap();
        self.build(|builder, ids| {
            let queued = builder.session().queue().enqueue(item, &command, by);
            builder.queue(queued.unwrap());
            let id = ids.event_id()?;
            let event = ContextRootSelected {
                turn_id: turn,
                start: chosen,
                item_id: item,
            };
            builder.event(id, by.by, event)?;
            let cancel = EditCommand::Cancel {
                item,
                expected: None,
            };
            let cancelled = builder.session().queue().edit(&cancel, by).unwrap();
            builder.queue_all(cancelled);
            Ok(())
        })
    }

    /// The event of the root a turn after `parent` starts fresh from.
    pub fn plan_root(&mut self, turn: TurnId, parent: TurnId, plan: PlanId) -> ContextRootCreated {
        ContextRootCreated {
            root: ContextRoot {
                head: RootHead {
                    id: self.root_id(),
                    previous: self.in_effect(parent),
                    place: before(turn, 1),
                    anchor: Anchor::Turn(parent),
                },
                seed: RootSeed::Plan(plan),
                kept: BoundedVec::empty(),
            },
            run: None,
        }
    }

    /// The commit of a turn that starts fresh from `plan`; `root` may be left out or changed.
    pub fn fresh_start(
        &mut self,
        item: ItemId,
        parent: TurnId,
        named: (TurnId, ContextRootId, PlanId),
        root: Option<ContextRootCreated>,
    ) -> Result<PlannedCommit, Error> {
        let (turn, named_root, plan) = named;
        let by = self.by();
        let started = TurnStarted {
            turn_id: turn,
            item_id: item,
            parent_turn_id: Some(parent),
            lineage: TurnLineage::New,
            profile_id: Some(profile()),
            provider_kind: BoundedText::new("openai").unwrap(),
            model: BoundedText::new("gpt").unwrap(),
            mode: Mode::Agent,
            start: start(Some(named_root), AutoHold::None),
            plan_id: Some(plan),
        };
        let branches = self.session.state().tree().active_leaf() != Some(parent);
        self.build(|builder, ids| {
            let id = ids.event_id()?;
            builder.event(id, Actor::Master, started)?;
            let message = UserMessage {
                turn_id: turn,
                message_id: ids.message_id()?,
                content: Content::Inline(BoundedText::default()),
                attachments: BoundedVec::empty(),
            };
            builder.event(ids.event_id()?, Actor::Master, message)?;
            if branches {
                let set = ActiveBranchSet {
                    leaf_turn_id: turn,
                    item_id: None,
                    cause: BranchCause::BranchStarted,
                };
                builder.event(ids.event_id()?, Actor::Master, set)?;
            }
            if let Some(root) = root {
                builder.event(ids.event_id()?, Actor::Master, root)?;
            }
            let claim = builder.session().queue().claim(item, by).unwrap();
            builder.queue(claim);
            Ok(())
        })
    }

    /// Accepts `plan` for a fresh start after the active leaf, and claims the turn.
    pub fn start_fresh(&mut self, plan: PlanId) -> (ItemId, TurnId, ContextRootId) {
        let item = self.accept(plan, PlanStart::Fresh);
        let turn = self.claim(item);
        (item, turn, self.in_effect(turn).unwrap())
    }

    /// Commits a random valid summary at `place`, if one exists.
    pub fn any_summary(&mut self, place: RootPlace, choice: usize) {
        let path = self
            .session
            .state()
            .tree()
            .path_from(place.turn(), usize::MAX);
        let mut anchors = Vec::new();
        for turn in &path {
            anchors.push(Anchor::Turn(*turn));
            anchors.extend((1..=self.rows.turns[turn].rounds).map(|it| round(*turn, it)));
        }
        let shift = choice % anchors.len();
        anchors.rotate_left(shift);
        for anchor in anchors {
            let mut event = self.summary(place, anchor);
            event.root.kept = self.covered(&path, anchor);
            if let Ok(plan) = self.try_summary(event) {
                self.commit(plan);
                return;
            }
        }
    }

    /// Every message `anchor` covers, found by a walk over the rows.
    pub fn covered(&self, path: &[TurnId], anchor: Anchor) -> BoundedVec<KeptMessage, 128> {
        let from = path.iter().position(|it| *it == anchor.turn()).unwrap();
        let mut messages: Vec<_> = self
            .rows
            .messages
            .values()
            .filter(|message| {
                let last = anchor.round().map_or(u32::MAX, NonZeroU32::get);
                path[from..].contains(&message.turn_id)
                    && (message.turn_id != anchor.turn() || message.before_round <= last)
            })
            .collect();
        messages.sort_by_key(|message| message.seq);
        let kept = messages.iter().map(|message| KeptMessage {
            message: message.message_id,
            kept_bytes: None,
        });
        BoundedVec::new(kept.take(128).collect()).unwrap()
    }

    /// Commits a random valid selection after the active leaf, if one exists.
    pub fn any_selection(&mut self, choice: usize) {
        let Some(leaf) = self.session.state().tree().active_leaf() else {
            return;
        };
        let mut roots: Vec<_> = self.rows.roots.keys().copied().map(Some).collect();
        roots.push(None);
        let shift = choice % roots.len();
        roots.rotate_left(shift);
        for root in roots {
            for hold in [AutoHold::None, AutoHold::UntilFull] {
                if let Ok(plan) = self.select(leaf, start(root, hold)) {
                    self.commit(plan);
                    return;
                }
            }
        }
    }
}
