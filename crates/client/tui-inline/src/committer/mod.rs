//! Moves final transcript rows into scrollback exactly once.
use crate::prelude::*;

use std::collections::{HashMap, HashSet, VecDeque};

use client_present::{Case, block_abort_reason, bytes, files_changed, provider_quote, turn_ending};
use client_state::re_exports::{
    BlockId, ItemId, MessageId, ProfileId, SessionId, ToolCallId, TurnId,
};
use client_state::view::{
    BlockKind, BlockState, BlockView, BranchPosition, ContentView, ContextSeed, MessageOrigin,
    OpenBlock, PlanView, Q, SessionView, SummaryMark, ToolCallState, ToolCallView, TranscriptEntry,
    TurnFinish, TurnState, TurnView, UserMessageView, WorkspaceActionState,
};

use id_base::{ContextRootId, PlanId, SummaryId};

use crate::failure::wording_lines;
use crate::plan::{plan_rows, work_rows};
use crate::spill::stable_cut;
use crate::summary::mark_rows;
use crate::text::{prefixed_rows, wrap_rows};
use crate::tool::{action_rows, tool_rows};
use crate::usage::usage_rows;

/// Prefixes of a user message's first and later rows.
const USER_PREFIX: (&str, &str) = ("› ", "  ");
/// Printed before the active path is reprinted after a branch switch.
const BRANCH_SEPARATOR: &str = "── conversation path switched ──";

/// One unit of the transcript that is committed as a whole.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
enum CommitKey {
    Message(MessageId),
    Block(BlockId),
    Tool(ToolCallId),
    TurnEnd(TurnId),
    Plan(PlanId),
    Work(TurnId),
    Run(SummaryId),
    Root(ContextRootId),
}

/// A transcript unit in display order.
#[derive(Clone, Copy, Debug)]
enum Item<'a> {
    /// A user message; the position is set on a turn's opening message when
    /// the turn has siblings.
    User(&'a UserMessageView, Option<BranchPosition>),
    Block(&'a BlockView),
    Tool(&'a ToolCallView),
    TurnEnd(&'a SessionView, &'a TurnView, &'a TurnFinish),
    /// A plan, after the turn that proposed it.
    Plan(&'a SessionView, &'a PlanView),
    /// The start of a turn that carries out a plan. It has the position when no message does.
    Work(&'a SessionView, &'a TurnView, Option<BranchPosition>),
    /// A summary where it applies, or a run that wrote none.
    Summary(&'a SessionView, SummaryMark<'a>),
}

impl Item<'_> {
    const fn key(&self) -> CommitKey {
        match self {
            Self::User(message, _) => CommitKey::Message(message.message_id),
            Self::Block(block) => CommitKey::Block(block.id),
            Self::Tool(call) => CommitKey::Tool(call.id),
            Self::TurnEnd(_, turn, _) => CommitKey::TurnEnd(turn.id),
            Self::Plan(_, plan) => CommitKey::Plan(plan.id),
            Self::Work(_, turn, _) => CommitKey::Work(turn.id),
            Self::Summary(_, SummaryMark::Run(run)) => CommitKey::Run(run.id),
            Self::Summary(_, SummaryMark::Root(root)) => CommitKey::Root(root.id),
        }
    }

    const fn is_final(&self) -> bool {
        match self {
            Self::User(..) | Self::TurnEnd(..) | Self::Plan(..) | Self::Work(..) => true,
            Self::Block(block) => !matches!(block.state, BlockState::Open(_)),
            Self::Tool(call) => matches!(call.state, ToolCallState::Completed(_)),
            Self::Summary(_, SummaryMark::Run(run)) => !run.state.is_running(),
            Self::Summary(_, SummaryMark::Root(_)) => true,
        }
    }
}

/// The head of an open block already printed to scrollback.
#[derive(Clone, Debug)]
struct Spill {
    block: BlockId,
    text: String,
}

/// The outcome of one [`Committer::advance`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Advance {
    clear: bool,
    history: Vec<Row>,
    live: Vec<Row>,
}

impl Advance {
    /// Whether the screen and scrollback must be cleared before `history`,
    /// because `history` replays the whole transcript.
    pub const fn clear(&self) -> bool {
        self.clear
    }

    /// Rows to print above the live region, in order, exactly once.
    pub fn history(&self) -> &[Row] {
        &self.history
    }

    /// Rows of the transcript that are not final yet, for the live region.
    pub fn live(&self) -> &[Row] {
        &self.live
    }

    /// Splits into clear flag, history rows and live rows.
    pub fn into_parts(self) -> (bool, Vec<Row>, Vec<Row>) {
        (self.clear, self.history, self.live)
    }
}

/// Tracks which transcript units of the shown session are already printed.
///
/// Units commit in active-branch order: user messages at once, blocks when they
/// complete or abort, tool calls when they complete, and a footer with a usage
/// line when the turn finishes, followed by the plans it proposed and the summaries made there. Workspace actions are a separate stream: each commits when it
/// finishes, and running ones show below the transcript tail. A unit after a
/// non-final one waits. When the live tail does not fit, an open block's oldest
/// stable lines spill to scrollback and its completion prints only the rest.
/// A session switch or [`Committer::reset`] clears the screen and replays
/// everything; a branch switch keeps scrollback, prints a separator and then
/// the new active path. A turn with siblings shows its place as `‹2/3›`.
#[derive(Debug, Default)]
pub struct Committer {
    session: Option<Q<SessionId>>,
    committed: Vec<CommitKey>,
    /// Workspace actions already printed.
    actions: HashSet<ItemId>,
    spill: Option<Spill>,
    force_replay: bool,
    /// Profile names, to say which profile's key a provider rejected.
    profile_names: HashMap<ProfileId, String>,
}

impl Committer {
    /// Nothing committed yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Units committed so far for the shown session.
    pub fn committed_len(&self) -> usize {
        self.committed.len()
    }

    /// Sets the profile names a rejected-key footer can mention.
    pub fn set_profile_names(&mut self, names: HashMap<ProfileId, String>) {
        self.profile_names = names;
    }

    /// Makes the next advance replay the whole transcript, for a reflow.
    pub fn reset(&mut self) {
        self.force_replay = true;
    }

    /// Commits whatever became final in `view` and returns the rows to print
    /// plus the live tail, wrapped to `width`. `live_budget` is how many live
    /// rows fit; beyond it the first open block spills its stable head.
    ///
    /// The caller must print [`Advance::history`]: it is counted as printed
    /// whether or not the write succeeds, so a failed write is never repeated.
    pub fn advance(
        &mut self,
        view: Option<&SessionView>,
        width: WrapWidth,
        live_budget: usize,
    ) -> Advance {
        let items = self.settled(view.map(items).unwrap_or_default());
        let session = view.map(|view| view.session);
        let switched = self.force_replay || session != self.session;
        let branched = !switched && !self.follows(&items);
        let printed =
            !self.committed.is_empty() || !self.actions.is_empty() || self.spill.is_some();
        let mut clear = false;
        let mut history = Vec::new();
        if switched || branched {
            clear = switched && printed;
            if branched {
                history.push(Row::blank());
                history.extend(wrap_rows(BRANCH_SEPARATOR, width, RowStyle::Dim));
                history.push(Row::blank());
                // Workspace actions are not part of a branch; keep them printed once.
            } else {
                self.actions.clear();
            }
            self.committed.clear();
            self.spill = None;
            self.session = session;
            self.force_replay = false;
        }
        let mut index = self.committed.len();
        while let Some(item) = items.get(index).filter(|item| item.is_final()) {
            history.extend(self.commit(item, width));
            self.committed.push(item.key());
            index += 1;
        }
        let running = self.advance_actions(view, width, &mut history);
        let pending = items.get(index..).unwrap_or_default();
        let mut live = self.live_rows(pending, width);
        live.extend(running.iter().cloned());
        if live.len() > live_budget
            && let Some(first) = pending.first()
        {
            let spilled = self.spill_head(first, width, live.len() - live_budget);
            if !spilled.is_empty() {
                history.extend(spilled);
                live = self.live_rows(pending, width);
                live.extend(running);
            }
        }
        Advance {
            clear,
            history,
            live,
        }
    }

    /// Commits finished workspace actions to `history`; returns running ones' rows.
    fn advance_actions(
        &mut self,
        view: Option<&SessionView>,
        width: WrapWidth,
        history: &mut Vec<Row>,
    ) -> Vec<Row> {
        let mut running = Vec::new();
        for action in view.iter().flat_map(|view| view.workspace_actions.iter()) {
            let rows = action_rows(action, width);
            if matches!(action.state, WorkspaceActionState::Finished(_)) {
                if self.actions.insert(action.item) {
                    history.extend(rows);
                    history.push(Row::blank());
                }
            } else {
                running.extend(rows);
                running.push(Row::blank());
            }
        }
        running
    }

    /// `items` with every summary where it was printed, or below what was printed before it: a
    /// message can be there first, although the summary stands above it.
    fn settled<'a>(&self, items: Vec<Item<'a>>) -> Vec<Item<'a>> {
        let mut rest: VecDeque<_> = items.iter().copied().collect();
        let mut settled = Vec::with_capacity(items.len());
        for key in &self.committed {
            let at = rest.iter().position(|item| item.key() == *key);
            let passed = at.map(|at| rest.iter().take(at));
            let only_marks =
                passed.is_some_and(|mut it| it.all(|item| matches!(item, Item::Summary(..))));
            match at.filter(|_| only_marks).and_then(|at| rest.remove(at)) {
                Some(item) => settled.push(item),
                // Another branch.
                None => return items,
            }
        }
        settled.extend(rest);
        settled
    }

    /// Whether `items` continues what was printed: same committed prefix, and a
    /// spilled block is still the next unit.
    fn follows(&self, items: &[Item<'_>]) -> bool {
        let prefix = items.get(..self.committed.len()).is_some_and(|head| {
            head.iter()
                .map(Item::key)
                .eq(self.committed.iter().copied())
        });
        let spill = self.spill.as_ref().is_none_or(|spill| {
            items.get(self.committed.len()).map(Item::key) == Some(CommitKey::Block(spill.block))
        });
        prefix && spill
    }

    fn commit(&mut self, item: &Item<'_>, width: WrapWidth) -> Vec<Row> {
        let mut rows = match item {
            Item::User(message, branch) => user_rows(message, *branch, width),
            Item::Block(block) => self.block_rows(block, width),
            Item::Tool(call) => tool_rows(call, width),
            Item::TurnEnd(view, turn, finish) => {
                footer_rows(view, (turn, finish), width, &self.profile_names)
            }
            Item::Plan(view, plan) => plan_rows(view, plan, width),
            Item::Work(view, turn, branch) => work_rows(view, turn, *branch, width),
            Item::Summary(view, mark) => mark_rows(view, mark, width),
        };
        rows.push(Row::blank());
        rows
    }

    fn block_rows(&mut self, block: &BlockView, width: WrapWidth) -> Vec<Row> {
        let spilled = self
            .spill
            .take()
            .filter(|spill| spill.block == block.id)
            .map(|spill| spill.text)
            .unwrap_or_default();
        let style = block_style(block.kind);
        match &block.state {
            BlockState::Completed { content, partial } => {
                let text = content_text(content);
                let mut rows = match text.strip_prefix(spilled.as_str()) {
                    Some(rest) => wrap_rows(rest, width, style),
                    None => {
                        let mut rows = marker(width, "earlier streamed text was superseded");
                        rows.extend(wrap_rows(&text, width, style));
                        rows
                    }
                };
                if *partial {
                    rows.extend(marker(width, "partial"));
                }
                rows
            }
            BlockState::Aborted { reason } => {
                marker(width, &block_abort_reason(*reason).headline(Case::Lower))
            }
            BlockState::Open(_) => Vec::new(),
        }
    }

    fn live_rows(&self, pending: &[Item<'_>], width: WrapWidth) -> Vec<Row> {
        let mut rows = Vec::new();
        for (index, item) in pending.iter().enumerate() {
            match item {
                Item::User(message, branch) => {
                    rows.extend(user_rows(message, *branch, width));
                    rows.push(Row::blank());
                }
                Item::Block(block) => match &block.state {
                    BlockState::Open(open) => {
                        let style = block_style(block.kind);
                        match (index, self.unspilled(block.id, open)) {
                            (0, Some(rest)) => rows.extend(wrap_rows(rest, width, style)),
                            _ => {
                                if open.omitted_prefix_bytes > 0 {
                                    rows.extend(marker(width, "…"));
                                }
                                rows.extend(wrap_rows(&open.text, width, style));
                            }
                        }
                    }
                    BlockState::Completed { .. } | BlockState::Aborted { .. } => {
                        let mut copy = Self::new();
                        rows.extend(copy.block_rows(block, width));
                        rows.push(Row::blank());
                    }
                },
                Item::Tool(call) => {
                    rows.extend(tool_rows(call, width));
                    rows.push(Row::blank());
                }
                Item::TurnEnd(view, turn, finish) => {
                    let names = &self.profile_names;
                    rows.extend(footer_rows(view, (turn, finish), width, names));
                }
                Item::Summary(view, mark) => {
                    rows.extend(mark_rows(view, mark, width));
                    rows.push(Row::blank());
                }
                Item::Plan(view, plan) => {
                    rows.extend(plan_rows(view, plan, width));
                    rows.push(Row::blank());
                }
                Item::Work(view, turn, branch) => {
                    rows.extend(work_rows(view, turn, *branch, width));
                    rows.push(Row::blank());
                }
            }
        }
        rows
    }

    /// The part of an open block not yet spilled, or `None` when the overlay no
    /// longer lines up with what was printed.
    fn unspilled<'a>(&self, block: BlockId, open: &'a OpenBlock) -> Option<&'a str> {
        let spilled = self
            .spill
            .as_ref()
            .filter(|spill| spill.block == block)
            .map_or("", |spill| spill.text.as_str());
        let omitted = usize::try_from(open.omitted_prefix_bytes).ok()?;
        let skip = spilled.len().checked_sub(omitted)?;
        let printed_tail = spilled.get(omitted..)?;
        (open.text.get(..skip)? == printed_tail)
            .then(|| open.text.get(skip..))
            .flatten()
    }

    /// Spills the stable head of the first pending unit when it is open.
    fn spill_head(&mut self, item: &Item<'_>, width: WrapWidth, overflow: usize) -> Vec<Row> {
        let Item::Block(block) = item else {
            return Vec::new();
        };
        let BlockState::Open(open) = &block.state else {
            return Vec::new();
        };
        let Some(rest) = self.unspilled(block.id, open) else {
            return Vec::new();
        };
        let cut = stable_cut(rest, width, overflow);
        let Some(head) = rest.get(..cut).filter(|head| !head.is_empty()) else {
            return Vec::new();
        };
        let rows = wrap_rows(head, width, block_style(block.kind));
        match &mut self.spill {
            Some(spill) if spill.block == block.id => spill.text.push_str(head),
            slot => {
                *slot = Some(Spill {
                    block: block.id,
                    text: head.to_owned(),
                });
            }
        }
        rows
    }
}

/// The active branch as commit units.
fn items(view: &SessionView) -> Vec<Item<'_>> {
    let mut items = Vec::new();
    // The line that starts the work on a plan already says when it starts from the plan alone.
    let marks = view.summaries.marks().filter(
        |(_, mark)| !matches!(mark, SummaryMark::Root(root) if root.seed == ContextSeed::Plan),
    );
    let marks: Vec<_> = marks.collect();
    for turn in view.active_turns() {
        let here = marks.iter().filter(|(place, _)| place.turn == turn.id);
        let here: Vec<_> = here
            .map(|(place, mark)| (place.index_in(turn), Item::Summary(view, *mark)))
            .collect();
        let at = |index| {
            let found = here.iter().filter(move |(place, _)| *place == index);
            found.map(|(_, mark)| *mark)
        };
        let branch = view
            .branch_position(turn.id)
            .filter(|position| position.count > 1);
        if turn.plan.is_some() {
            let noted = turn.entries.iter().any(|entry| {
                matches!(entry, TranscriptEntry::User(message)
                    if !content_text(&message.content).is_empty())
            });
            items.push(Item::Work(view, turn, branch.filter(|_| !noted)));
        }
        for (index, entry) in turn.entries.iter().enumerate() {
            items.extend(at(Some(index)));
            match entry {
                // Work on a plan without a note has nothing to say here.
                TranscriptEntry::User(message)
                    if turn.plan.is_some() && content_text(&message.content).is_empty() => {}
                TranscriptEntry::User(message) => {
                    let opening = matches!(message.origin, MessageOrigin::TurnStart);
                    items.push(Item::User(message, branch.filter(|_| opening)));
                }
                TranscriptEntry::Block(block) => items.push(Item::Block(block)),
                TranscriptEntry::Tool(call) => items.push(Item::Tool(call)),
            }
        }
        items.extend(at(Some(turn.entries.len())));
        if let TurnState::Finished(finish) = &turn.state {
            items.push(Item::TurnEnd(view, turn, finish));
            let plans = view.plans.all.iter().filter(|plan| plan.turn == turn.id);
            items.extend(plans.map(|plan| Item::Plan(view, plan)));
        }
        items.extend(at(None));
    }
    items
}

fn user_rows(
    message: &UserMessageView,
    branch: Option<BranchPosition>,
    width: WrapWidth,
) -> Vec<Row> {
    let text = content_text(&message.content);
    let text = with_branch(branch, &text);
    prefixed_rows(&text, width, RowStyle::Accent, USER_PREFIX)
}

/// `text` after its place among the versions of the turn.
pub(crate) fn with_branch(branch: Option<BranchPosition>, text: &str) -> String {
    match branch {
        Some(position) => format!("‹{}/{}› {text}", position.index + 1, position.count),
        None => text.to_owned(),
    }
}

fn footer_rows(
    view: &SessionView,
    (turn, finish): (&TurnView, &TurnFinish),
    width: WrapWidth,
    names: &HashMap<ProfileId, String>,
) -> Vec<Row> {
    let ending = turn_ending(finish, turn.profile);
    let mut outcome = wording_lines(ending.outcome, names);
    let mut rows = Vec::new();
    if let Some(line) = outcome.next() {
        rows.extend(wrap_rows(&format!("─ {line}"), width, RowStyle::Dim));
    }
    if let Some(changes) = &finish.changes {
        let line = files_changed(changes.files_total, changes.insertions, changes.deletions);
        rows.extend(wrap_rows(&line, width, RowStyle::Dim));
    }
    for wording in [
        ending.failure,
        ending.interruption,
        ending.effects,
        ending.cleanup,
    ]
    .into_iter()
    .flatten()
    {
        for line in wording_lines(wording, names) {
            rows.extend(wrap_rows(&line, width, RowStyle::Dim));
        }
    }
    if let Some(quote) = ending.provider_detail.as_deref() {
        rows.extend(wrap_rows(&provider_quote(quote), width, RowStyle::Dim));
    }
    rows.extend(usage_rows(view, turn, width));
    rows
}

fn marker(width: WrapWidth, text: &str) -> Vec<Row> {
    wrap_rows(&format!("[{text}]"), width, RowStyle::Dim)
}

fn content_text(content: &ContentView) -> String {
    match content {
        ContentView::Inline(text) => text.clone(),
        ContentView::Blob { blob, preview } => {
            format!("{preview}\n[… {} in total]", bytes(blob.size))
        }
    }
}

const fn block_style(kind: BlockKind) -> RowStyle {
    match kind {
        BlockKind::Thinking => RowStyle::Dim,
        BlockKind::Text | BlockKind::Unknown(_) => RowStyle::Plain,
    }
}
