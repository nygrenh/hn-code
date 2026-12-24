//! Transcript texts parsed ahead of the view, reused while their turn is unchanged.
use crate::prelude::*;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use client_present::scratch_paths;
use client_state::re_exports::{BlockId, MessageId, ToolCallId, TurnId};
use client_state::view::{
    BlockKind, BlockState, ContentView, SessionView, ToolCallState, ToolResultView, ToolStatus,
    TranscriptEntry, TurnView,
};

use id_base::PlanId;

use crate::ui::{Doc, parse_markdown};

pub(crate) use estimate::Estimate;
pub(crate) use plan::PreparedPlan;
#[cfg(test)]
pub(crate) use script::MAX_RUNNING;
pub(crate) use script::{RunningChild, ScriptFacts, WaitingChild, cut};
pub(crate) use summary::{MarkId, PreparedMark, PreparedSummaries, Spot};

mod estimate;
mod plan;
mod script;
mod summary;

/// Which markdown text of a turn.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum TextKey {
    Message(MessageId),
    Block(BlockId),
}

/// One parsed text.
#[derive(Debug)]
pub(crate) struct PreparedText {
    pub(crate) doc: Doc,
    /// What Copy puts on the clipboard; only messages offer it.
    pub(crate) copy: Option<Arc<str>>,
}

/// What one turn shows, derived from exactly the turn it holds.
#[derive(Debug)]
pub(crate) struct PreparedTurn {
    /// Held so its address cannot be reused while it identifies this entry.
    source: Arc<TurnView>,
    texts: HashMap<TextKey, PreparedText>,
    /// What opens under each finished tool call.
    outputs: HashMap<ToolCallId, Arc<str>>,
    scripts: HashMap<ToolCallId, Arc<ScriptFacts>>,
    estimate: Estimate,
    /// The non-ASCII characters of those texts.
    unusual: HashSet<char>,
}

impl PreparedTurn {
    fn new(turn: &Arc<TurnView>) -> Self {
        let mut texts = HashMap::new();
        let mut outputs = HashMap::new();
        let mut scripts = HashMap::new();
        let mut unusual = HashSet::new();
        let mut note = |text: &str| unusual.extend(text.chars().filter(|c| !c.is_ascii()));
        for entry in &turn.entries {
            match entry {
                TranscriptEntry::User(message) => {
                    let (body, _) = content_text(&message.content);
                    note(body);
                    let text = PreparedText {
                        doc: parse_markdown(body),
                        copy: Some(body.into()),
                    };
                    texts.insert(TextKey::Message(message.message_id), text);
                }
                TranscriptEntry::Block(block) if block.kind != BlockKind::Thinking => {
                    let body = match &block.state {
                        BlockState::Open(open) => &open.text,
                        BlockState::Completed { content, .. } => content_text(content).0,
                        BlockState::Aborted { .. } => continue,
                    };
                    note(body);
                    let text = PreparedText {
                        doc: parse_markdown(body),
                        copy: None,
                    };
                    texts.insert(TextKey::Block(block.id), text);
                }
                TranscriptEntry::Block(_) => {}
                TranscriptEntry::Tool(call) => {
                    if client_present::tool_kind(&call.tool) == client_present::ToolKind::Script {
                        let facts = ScriptFacts::of(turn, call);
                        note(&facts.source);
                        scripts.insert(call.id, Arc::new(facts));
                    }
                    if let ToolCallState::Completed(result) = &call.state {
                        note(tool_output(result));
                        outputs.insert(call.id, tool_output(result).into());
                    }
                }
            }
        }
        Self {
            source: Arc::clone(turn),
            texts,
            outputs,
            scripts,
            estimate: Estimate::of(turn),
            unusual,
        }
    }

    pub(crate) const fn estimate(&self) -> Estimate {
        self.estimate
    }

    pub(crate) fn text(&self, key: TextKey) -> Option<&PreparedText> {
        self.texts.get(&key)
    }

    pub(crate) fn script(&self, call: ToolCallId) -> Option<&Arc<ScriptFacts>> {
        self.scripts.get(&call)
    }

    pub(crate) fn output(&self, call: ToolCallId) -> Option<&Arc<str>> {
        self.outputs.get(&call)
    }
}

/// The prepared turns of one session.
#[derive(Debug, Default)]
pub(crate) struct PreparedSession {
    turns: HashMap<TurnId, Arc<PreparedTurn>>,
    plans: HashMap<PlanId, Arc<PreparedPlan>>,
    summaries: PreparedSummaries,
    /// The scratch files that each plan names, given `scratch_root`.
    plan_files: HashMap<PlanId, Arc<[String]>>,
    scratch_root: Option<Arc<str>>,
}

impl PreparedSession {
    /// Prepares `view`, keeping every turn of `previous` that is still the same value.
    pub(crate) fn new(view: &SessionView, previous: Option<&Self>) -> Self {
        let turns = view
            .turns
            .iter()
            .map(|turn| {
                let kept = previous
                    .and_then(|previous| previous.turns.get(&turn.id))
                    .filter(|prepared| Arc::ptr_eq(&prepared.source, turn));
                let prepared = kept.map_or_else(|| Arc::new(PreparedTurn::new(turn)), Arc::clone);
                (turn.id, prepared)
            })
            .collect();
        let plans = view
            .plans
            .all
            .iter()
            .map(|plan| {
                let kept = previous.and_then(|previous| previous.plans.get(&plan.id));
                // A plan's text never changes, only what was decided about it.
                let prepared = kept.map_or_else(|| Arc::new(PreparedPlan::new(plan)), Arc::clone);
                (plan.id, prepared)
            })
            .collect();
        // Files are found again when the folder's path becomes known; the text is not parsed again.
        let same_root = previous.filter(|previous| previous.scratch_root == view.scratch_root);
        let plan_files = view
            .plans
            .all
            .iter()
            .map(|plan| {
                let kept = same_root.and_then(|previous| previous.plan_files.get(&plan.id));
                let find = || scratch_paths(&plan.body, view.scratch_root.as_deref()).into();
                (plan.id, kept.map_or_else(find, Arc::clone))
            })
            .collect();
        Self {
            turns,
            plans,
            summaries: PreparedSummaries::new(view, previous.map(|previous| &previous.summaries)),
            plan_files,
            scratch_root: view.scratch_root.clone(),
        }
    }

    /// Non-ASCII characters of the turns, plans and summaries not shared with `previous`.
    pub(crate) fn new_characters<'a>(
        &'a self,
        previous: Option<&'a Self>,
    ) -> impl Iterator<Item = char> + 'a {
        let fresh = self.turns.iter().filter(move |(id, turn)| {
            let kept = previous.and_then(|previous| previous.turns.get(id));
            !kept.is_some_and(|kept| Arc::ptr_eq(kept, turn))
        });
        let plans = self.plans.iter().filter(move |(id, _)| {
            previous.is_none_or(|previous| !previous.plans.contains_key(*id))
        });
        fresh
            .flat_map(|(_, turn)| turn.unusual.iter().copied())
            .chain(plans.flat_map(|(_, plan)| plan.unusual.iter().copied()))
            .chain(
                self.summaries
                    .new_characters(previous.map(|previous| &previous.summaries)),
            )
    }

    pub(crate) const fn summaries(&self) -> &PreparedSummaries {
        &self.summaries
    }

    pub(crate) fn plan(&self, plan: PlanId) -> Option<&PreparedPlan> {
        self.plans.get(&plan).map(Arc::as_ref)
    }

    /// The scratch files that `plan` names.
    pub(crate) fn plan_files(&self, plan: PlanId) -> &[String] {
        self.plan_files.get(&plan).map_or(&[], Arc::as_ref)
    }

    /// The preparation of exactly `turn`; `None` if it changed or was never prepared.
    pub(crate) fn turn(&self, turn: &TurnView) -> Option<&PreparedTurn> {
        self.turns
            .get(&turn.id)
            .filter(|prepared| std::ptr::eq(Arc::as_ptr(&prepared.source), turn))
            .map(Arc::as_ref)
    }
}

/// The text to show for `content`, and whether it is only a preview.
pub(crate) fn content_text(content: &ContentView) -> (&str, bool) {
    match content {
        ContentView::Inline(text) => (text, false),
        ContentView::Blob { preview, .. } => (preview, true),
    }
}

/// The output of a finished call, or why it failed when it printed nothing.
pub(crate) fn tool_output(result: &ToolResultView) -> &str {
    if result.output_preview.is_empty() && result.status != ToolStatus::Ok {
        &result.summary
    } else {
        &result.output_preview
    }
}
