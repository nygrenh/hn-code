//! Commits context roots through the store and checks what a context read returns.
use std::num::NonZeroU32;

use event_records::{BoundedText, BoundedVec, BranchCause, Content, FinishReason, Usage};
use session::{
    ActiveBranchSet, Anchor, AutoHold, BranchTurn, CompletionPath, ContextLimits, ContextRead,
    ContextRoot, ContextRootCreated, ContextRootSelected, ContextStart, ContextView, Error,
    IdSource, KeptMessage, MessageOrigin, PlannedCommit, RootHead, RootPlace, RootSeed, SessionDb,
    SummaryMethod, SummaryRun, ThinkingRead, TurnLineage, TurnStarted, UserMessage,
    re_exports::{Actor, ContextRootId, ItemId, Mode, PlanId, SummaryId, TurnId},
};
use work_queue::{Delivery, EditCommand, EnqueueCommand, Lane, TurnOverrides};

use crate::support::{Fixture, profile, turn_payload};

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
    /// Gives every root the plan and summary rows it points to; no event writes those yet.
    pub async fn root_parents(&self) {
        let raw = self.raw().await;
        sqlx::query!(
            "CREATE TRIGGER test_root_parents BEFORE INSERT ON context_roots BEGIN
               INSERT INTO context_summaries (summary_id, item_id, at_turn_id, before_round, cause,
                 prompt_version, profile_id, provider_kind, model, tokens_before, state, method, requests,
                 usage_input, usage_output, usage_reasoning, usage_cache_read, usage_cache_write,
                 latency_ms, started_seq, ended_seq)
               SELECT NEW.summary_id, item_id, turn_id, NEW.before_round,
                 iif(NEW.before_round IS NULL, 'command', 'automatic'), 1, zeroblob(16), 'x', 'm', 9,
                 'completed', 'whole', 1, 1, 1, 0, 0, 0, 1, NEW.created_seq, NEW.created_seq
               FROM turns WHERE turn_id = NEW.at_turn_id AND NEW.seed = 'summary';
               INSERT INTO plans (plan_id, turn_id, tool_call_id, title, body, proposed_seq)
               SELECT NEW.plan_id, turn_id, tool_call_id, 'title', 'body', NEW.created_seq
               FROM tool_calls WHERE turn_id = NEW.anchor_turn_id AND NEW.seed = 'plan'
                 AND tool_call_id NOT IN (SELECT tool_call_id FROM plans)
                 AND NOT EXISTS (SELECT 1 FROM plans WHERE plan_id = NEW.plan_id)
               LIMIT 1;
             END"
        )
        .execute(raw.pool())
        .await
        .expect("create trigger");
        raw.close().await;
    }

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

    /// A finished turn with a tool call, which a plan can come from.
    pub async fn planning_turn(&mut self) -> TurnId {
        let (item, turn) = self.start_turn().await;
        let round = self.open_round(turn).await;
        self.ensure_parent(turn, round).await;
        self.finish_parent(turn).await;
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

    pub async fn summarise(&mut self, place: RootPlace, anchor: Anchor) -> ContextRootId {
        let event = self.summary(place, anchor);
        let id = event.root.head.id;
        self.event(event).await;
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

    /// Starts a turn fresh from `plan` after `parent`.
    pub async fn start_fresh(
        &mut self,
        parent: TurnId,
        plan: PlanId,
    ) -> (ItemId, TurnId, ContextRootId) {
        let item = self.enqueue(turn_payload()).await;
        let turn = self.ids.turn_id().unwrap();
        let root = ContextRootId::from_bytes(*self.item_id().as_bytes());
        let previous = self.in_effect(parent);
        let by = self.by();
        let branches = self.session.state().tree().active_leaf() != Some(parent);
        let planned = self.build(|builder, ids| {
            let started = TurnStarted {
                turn_id: turn,
                item_id: item,
                parent_turn_id: Some(parent),
                lineage: TurnLineage::New,
                profile_id: Some(profile()),
                provider_kind: BoundedText::new("openai").unwrap(),
                model: BoundedText::new("gpt").unwrap(),
                mode: Mode::Agent,
                start: start(Some(root), AutoHold::None),
                plan_id: Some(plan),
            };
            builder.event(ids.event_id()?, Actor::Master, started)?;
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
            let created = ContextRootCreated {
                root: ContextRoot {
                    head: RootHead {
                        id: root,
                        previous,
                        place: before(turn, 1),
                        anchor: Anchor::Turn(parent),
                    },
                    seed: RootSeed::Plan(plan),
                    kept: BoundedVec::empty(),
                },
                run: None,
            };
            builder.event(ids.event_id()?, Actor::Master, created)?;
            builder.queue(builder.session().queue().claim(item, by).unwrap());
            Ok(())
        });
        self.commit(planned.unwrap()).await;
        (item, turn, root)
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
            let plan = self.build(|builder, ids| {
                builder
                    .event(ids.event_id()?, Actor::Master, event)
                    .map(|_| ())
            });
            if let Ok(plan) = plan {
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
