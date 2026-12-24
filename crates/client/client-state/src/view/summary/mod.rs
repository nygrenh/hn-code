//! Summaries of a session and the context roots that later requests start from.
use crate::prelude::*;

use std::sync::Arc;

use id_base::{ContextRootId, ItemId, MessageId, PlanId, ProfileId, SummaryId, TurnId};
use time_base::Timestamp;

use super::codes::{FailureClass, SummaryCause, TurnPhase};
use super::session::{
    Actor, ContentView, MessageOrigin, SessionView, TranscriptEntry, TurnView, UsageView,
};

/// A place between two steps of a branch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextPlace {
    /// The turn.
    pub turn: TurnId,
    /// The place is before this round of the turn; `None` means after the turn.
    pub before_round: Option<u32>,
}

/// The last thing a context root covers.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextAnchor {
    /// The turn.
    pub turn: TurnId,
    /// Its last covered round; `None` covers the whole turn.
    pub round: Option<u32>,
}

/// What a run cost.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SummarySpent {
    /// Model requests made.
    pub requests: u16,
    /// Their usage together.
    pub usage: UsageView,
    /// How long the run took, in milliseconds.
    pub latency_ms: u64,
}

/// Why a summary was not written. The conversation is read as before.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SummaryProblem {
    /// The model could not be called, or its call failed.
    Model(FailureClass),
    /// The model's answers were cut off, empty, or no summary.
    UnusableAnswer,
    /// The summary would not have been shorter than what it replaces.
    NotSmaller,
    /// The conversation is too long for the model, even in parts.
    TooLong,
    /// A user stopped it.
    Stopped,
    /// The master stopped while it ran.
    Interrupted,
}

/// How far a run is.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SummaryState {
    /// The model writes, or the run waits for it.
    Running {
        /// Latest reported phase.
        phase: Option<TurnPhase>,
        /// Requests before this one while it is queued for the model.
        ahead: Option<u32>,
    },
    /// The summary is there.
    Written {
        /// The context root that holds its text.
        root: ContextRootId,
        /// What it cost.
        spent: SummarySpent,
        /// When it was written.
        at: Timestamp,
    },
    /// Nothing changed for later requests.
    Failed {
        /// Why.
        problem: SummaryProblem,
        /// Sanitised message.
        message: Option<String>,
        /// What it cost.
        spent: SummarySpent,
        /// When it ended.
        at: Timestamp,
    },
}

/// One run of a model that writes a summary.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SummaryView {
    /// The run.
    pub id: SummaryId,
    /// The `summarise` item, or the item of the turn it runs in.
    pub item: ItemId,
    /// Where its context root goes.
    pub place: ContextPlace,
    /// Who or what asked for it.
    pub cause: SummaryCause,
    /// What the user asked it to pay attention to.
    pub focus: Option<String>,
    /// The writer's profile.
    pub profile: ProfileId,
    /// The writer's provider kind.
    pub provider_kind: String,
    /// The writer.
    pub model: String,
    /// Estimated tokens of the next request without the summary.
    pub tokens_before: u64,
    /// Who started it.
    pub by: Actor,
    /// When it started.
    pub started_at: Timestamp,
    /// How far it is.
    pub state: SummaryState,
}

/// What a context root starts from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ContextSeed {
    /// The plan in [`ContextRootView::plan`], without the discussion before it.
    Plan,
    /// A summary of everything up to the anchor.
    Summary {
        /// The run that wrote it.
        run: SummaryId,
        /// The text the model reads.
        text: ContentView,
    },
}

/// A covered user message that requests still carry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeptMessageView {
    /// The message.
    pub message: MessageId,
    /// Bytes kept from its start; `None` keeps all of it.
    pub kept_bytes: Option<u32>,
}

/// A text that replaces the start of a branch in later requests. What it covers stays in the
/// transcript.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContextRootView {
    /// The root.
    pub id: ContextRootId,
    /// The root it replaced; `None` for the first one of a branch.
    pub previous: Option<ContextRootId>,
    /// Where it was made: its marker goes here.
    pub place: ContextPlace,
    /// The last thing it covers.
    pub anchor: ContextAnchor,
    /// What it starts from.
    pub seed: ContextSeed,
    /// The plan it starts from, or the accepted plan a summary keeps whole.
    pub plan: Option<PlanId>,
    /// Covered user messages that stay word for word, oldest first.
    pub kept: Vec<KeptMessageView>,
    /// When it was made.
    pub at: Timestamp,
}

/// Every summary run and context root of a session, on all branches, oldest first.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct SummariesView {
    /// The runs, also the failed ones.
    pub runs: Vec<Arc<SummaryView>>,
    /// The roots. [`TurnView::context_root`](super::TurnView::context_root) names the one a
    /// turn's follow-ups start from.
    pub roots: Vec<Arc<ContextRootView>>,
}

/// Whether later requests start from a context root.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RootStanding {
    /// The next message starts from it.
    InUse,
    /// A later root took it in.
    Replaced,
    /// The conversation goes on without it.
    Undone,
}

/// What stands at a place in the transcript.
#[derive(Clone, Copy, Debug)]
pub enum SummaryMark<'a> {
    /// A run that wrote nothing, or not yet.
    Run(&'a SummaryView),
    /// Later requests start from here, or did.
    Root(&'a ContextRootView),
}

/// What to send as [`Mutation::SelectContextRoot`](super::Mutation::SelectContextRoot).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ContextChoice {
    /// The active leaf.
    pub turn: TurnId,
    /// The root to start from; `None` reads the whole branch.
    pub root: Option<ContextRootId>,
}

impl ContextPlace {
    /// The index of the entry of `turn` that comes right after this place; its number of entries
    /// when none does yet. `None` for a place after the turn.
    pub fn index_in(&self, turn: &TurnView) -> Option<usize> {
        let place = self.before_round?;
        let after = turn.entries.iter().position(|entry| match entry {
            TranscriptEntry::User(message) => match message.origin {
                MessageOrigin::Steer { before_round, .. } => before_round >= place,
                _ => false,
            },
            TranscriptEntry::Block(block) => block.round >= place,
            TranscriptEntry::Tool(call) => call.round >= place,
        });
        Some(after.unwrap_or(turn.entries.len()))
    }
}

impl SummaryState {
    /// A run that reported nothing yet.
    pub const STARTED: Self = Self::Running {
        phase: None,
        ahead: None,
    };

    /// Whether the run has not ended.
    pub const fn is_running(&self) -> bool {
        matches!(self, Self::Running { .. })
    }
}

impl SummaryView {
    /// What the run cost; `None` while it runs.
    pub const fn spent(&self) -> Option<SummarySpent> {
        match self.state {
            SummaryState::Running { .. } => None,
            SummaryState::Written { spent, .. } | SummaryState::Failed { spent, .. } => Some(spent),
        }
    }
}

impl SummariesView {
    /// The run with `id`.
    pub fn run(&self, id: SummaryId) -> Option<&SummaryView> {
        self.runs.iter().find(|run| run.id == id).map(Arc::as_ref)
    }

    /// The root with `id`.
    pub fn root(&self, id: ContextRootId) -> Option<&ContextRootView> {
        self.roots
            .iter()
            .find(|root| root.id == id)
            .map(Arc::as_ref)
    }

    /// The run that has not ended. A session has at most one.
    pub fn running(&self) -> Option<&SummaryView> {
        self.runs
            .last()
            .filter(|run| run.state.is_running())
            .map(Arc::as_ref)
    }

    /// Every mark with its place; those of one place are oldest first.
    pub fn marks(&self) -> impl Iterator<Item = (ContextPlace, SummaryMark<'_>)> {
        // A plan opens its turn, so no run comes before it at the same place.
        let plans = self.roots.iter().filter(|it| it.seed == ContextSeed::Plan);
        let plans = plans.map(|root| (root.place, SummaryMark::Root(root)));
        let runs = self.runs.iter().map(|run| {
            let root = match run.state {
                SummaryState::Written { root, .. } => self.root(root),
                SummaryState::Running { .. } | SummaryState::Failed { .. } => None,
            };
            (
                run.place,
                root.map_or(SummaryMark::Run(run), SummaryMark::Root),
            )
        });
        plans.chain(runs)
    }

    /// `root` and what it replaced, newest first. A root names only older ones.
    fn chain(&self, root: Option<ContextRootId>) -> impl Iterator<Item = &ContextRootView> {
        let first = root.and_then(|id| self.root(id));
        std::iter::successors(first, |root| root.previous.and_then(|id| self.root(id)))
    }
}

impl SessionView {
    /// The root the next message starts from; `None` when it reads the whole conversation.
    pub fn current_root(&self) -> Option<&ContextRootView> {
        let leaf = self.turn(self.active_leaf?)?;
        self.summaries.root(leaf.context_root?)
    }

    /// How the root `id` stands on the active branch; `None` when it belongs to another one.
    pub fn root_standing(&self, id: ContextRootId) -> Option<RootStanding> {
        let root = self.summaries.root(id)?;
        if !self.is_on_active_path(root.place.turn) {
            return None;
        }
        let current = self.current_root().map(|current| current.id);
        Some(match current {
            Some(current) if current == id => RootStanding::InUse,
            _ if self.summaries.chain(current).any(|root| root.id == id) => RootStanding::Replaced,
            _ => RootStanding::Undone,
        })
    }

    /// The choice that undoes [`Self::current_root`]; `None` while a turn runs.
    pub fn undo_root(&self) -> Option<ContextChoice> {
        let turn = self.idle_leaf()?;
        let root = self.current_root()?.previous;
        Some(ContextChoice { turn, root })
    }

    /// The choice that brings back the newest root undone since the last turn began.
    pub fn redo_root(&self) -> Option<ContextChoice> {
        let turn = self.idle_leaf()?;
        let leaf = self.turn(turn)?;
        let current = leaf.context_root;
        let newest_first = self.summaries.roots.iter().rev();
        let undone = newest_first
            .filter(|root| root.place.turn == turn || leaf.began_with == Some(root.id))
            .find(|root| self.summaries.chain(current).all(|it| it.id != root.id))?;
        Some(ContextChoice {
            turn,
            root: Some(undone.id),
        })
    }

    /// The root to show when the user asks for the summary: [`Self::current_root`], else the
    /// undone one that can come back.
    pub fn readable_root(&self) -> Option<&ContextRootView> {
        self.current_root()
            .or_else(|| self.summaries.root(self.redo_root()?.root?))
    }

    /// What the whole session used: every turn and every summary, on all branches.
    ///
    /// The one place that adds them up, so no display can leave the summaries out.
    pub fn total_usage(&self) -> UsageView {
        let turns = self.turns.iter().map(|turn| turn.usage);
        let runs = self.summaries.runs.iter().filter_map(|run| run.spent());
        turns
            .chain(runs.map(|spent| spent.usage))
            .fold(UsageView::default(), UsageView::saturating_add)
    }

    fn idle_leaf(&self) -> Option<TurnId> {
        let leaf = self.turn(self.active_leaf?)?;
        matches!(leaf.state, super::TurnState::Finished(_)).then_some(leaf.id)
    }
}
