//! Renders the root and the turns of one request.
use crate::prelude::*;

use agent::ChatMessage;
use session::BranchTurn;

use super::{
    ContextInput, byte_count, notes, parent,
    render::{self, RenderedTurn, StepBytes, message_bytes, render_turn},
    root::{RenderedRoot, render_root},
};

/// The conversation of one request, with its sizes.
pub(super) struct Selection {
    /// The conversation, oldest first.
    pub(super) messages: Vec<ChatMessage>,
    /// Turns included.
    pub(super) turns: u32,
    /// Bytes of the system prompt and the tools.
    pub(super) instructions: u64,
    /// Bytes of the notes that open turns.
    pub(super) notes: u64,
    /// The rendered root.
    pub(super) root: Option<RenderedRoot>,
    /// Every included step, oldest first.
    pub(super) steps: Vec<StepBytes>,
}

impl Selection {
    /// Bytes of the whole request.
    pub(super) fn bytes(&self) -> u64 {
        self.instructions
            .saturating_add(rendered_bytes(&self.messages))
    }
}

/// Renders the root and every turn after it.
pub(super) fn select(input: &ContextInput<'_>) -> Result<Selection, Error> {
    let tool_bytes: usize = input
        .tools
        .iter()
        .map(|tool| {
            tool.name().as_str().len() + tool.description().len() + tool.input_schema().len()
        })
        .sum();
    let root = input.view.root.as_ref();
    let root = root.map(|root| render_root(root, input.blob_texts));
    let mut shown = root
        .as_ref()
        .map_or(0, |root| byte_count(notes::note_bytes(&root.text)));
    let mut opening: Vec<String> = root.iter().map(|root| root.text.clone()).collect();
    let (mut messages, mut steps) = (Vec::new(), Vec::new());
    let mut previous: Option<&BranchTurn> = None;
    for turn in &input.view.turns {
        let mut head = std::mem::take(&mut opening);
        head.extend(turn_notes(input, turn, previous));
        let rendered = render_turn(turn, input.caps, input.blob_texts)?;
        append(rendered, &head, &mut messages, &mut steps);
        previous = Some(turn);
    }
    notes::open_with(&opening, false, &mut messages);
    for step in &steps {
        shown = shown.saturating_add(step.total);
    }
    Ok(Selection {
        notes: rendered_bytes(&messages).saturating_sub(shown),
        messages,
        turns: u32::try_from(input.view.turns.len()).unwrap_or(u32::MAX),
        instructions: byte_count(input.system.map_or(0, str::len).saturating_add(tool_bytes)),
        root,
        steps,
    })
}

/// The notes before `turn`: its mode unless the turn before has the same, how that one ended, and
/// the plan it carries out.
fn turn_notes(
    input: &ContextInput<'_>,
    turn: &BranchTurn,
    previous: Option<&BranchTurn>,
) -> impl Iterator<Item = String> {
    let changed = previous.is_none_or(|previous| previous.turn.mode != turn.turn.mode);
    let mode = changed.then(|| notes::mode_note(turn.turn.mode).to_owned());
    let plan = (turn.turn.plan_id.is_some() && turn.covered_rounds == 0)
        .then(|| notes::plan_note(turn.plan.as_ref()));
    mode.into_iter()
        .chain(ended_note(input, turn, previous))
        .chain(plan)
}

/// Adds the messages of `turn` after its notes.
fn append(
    mut turn: RenderedTurn,
    head: &[String],
    messages: &mut Vec<ChatMessage>,
    steps: &mut Vec<StepBytes>,
) {
    let rendered = turn.messages.len();
    notes::open_with(head, turn.opens, &mut turn.messages);
    let mut end = messages.len() + turn.messages.len() - rendered;
    for mut step in turn.steps {
        end += step.count;
        step.end = end;
        steps.push(step);
    }
    messages.append(&mut turn.messages);
}

/// What `turn` is told about the end of `previous`. A turn whose opening is covered was told
/// before.
fn ended_note(
    input: &ContextInput<'_>,
    turn: &BranchTurn,
    previous: Option<&BranchTurn>,
) -> Option<String> {
    if turn.covered_rounds > 0 {
        return None;
    }
    let parent =
        previous.filter(|previous| turn.turn.parent_turn_id == Some(previous.turn.turn_id));
    let ended = input.parents.get(&turn.turn.turn_id).cloned();
    ended
        .or_else(|| parent.map(parent::ParentEnd::of))
        .and_then(|parent| parent.note())
        .or_else(|| parent.and_then(render::cut_note))
}

pub(super) fn rendered_bytes(messages: &[ChatMessage]) -> u64 {
    messages
        .iter()
        .map(|message| byte_count(message_bytes(message)))
        .fold(0, u64::saturating_add)
}
