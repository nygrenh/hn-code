//! Picks and renders the turns of one request, newest first.
use crate::prelude::*;

use agent::{ChatMessage, MAX_CHAT_REQUEST_BYTES};
use session::BranchTurn;

use super::{
    ContextInput, byte_count, notes, parent,
    render::{self, Rendered, RenderedTurn, StepBytes, message_bytes, render_turn},
    root::{RenderedRoot, render_root},
    too_large,
};

/// What selection chose, with its sizes.
pub(super) struct Selection {
    /// The conversation, oldest first.
    pub(super) messages: Vec<ChatMessage>,
    /// Turns included.
    pub(super) turns: u32,
    /// Whether older turns were left out.
    pub(super) trimmed: bool,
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

/// Renders the newest turn whole, then older ones until the next one no longer fits.
pub(super) fn select(input: &ContextInput<'_>) -> Result<Selection, Error> {
    let tool_bytes: usize = input
        .tools
        .iter()
        .map(|tool| {
            tool.name().as_str().len() + tool.description().len() + tool.input_schema().len()
        })
        .sum();
    let instructions = byte_count(input.system.map_or(0, str::len).saturating_add(tool_bytes));
    let root = input.view.view.root.as_ref();
    let root = root.map(|root| render_root(root, input.blob_texts));
    let root_bytes = root
        .as_ref()
        .map_or(0, |root| notes::note_bytes(&root.text));
    let mut used = instructions.saturating_add(byte_count(root_bytes));
    let bound = byte_count(MAX_CHAT_REQUEST_BYTES);
    let limit = input.budget.effective_bytes().min(bound);
    let mut selected: Vec<RenderedTurn> = Vec::new();
    // The note the oldest selected turn needs once it is the first one sent.
    let mut first_note = None;
    let mut trimmed = input.view.trimmed;
    let mut before = input.view.view.turns.as_slice();
    while let Some((turn, older)) = before.split_last() {
        let is_current = selected.is_empty();
        if !is_current && parent::is_cutoff(turn) {
            trimmed = true;
            break;
        }
        let mode = notes::mode_note(turn.turn.mode);
        let changed = older
            .last()
            .is_none_or(|previous| previous.turn.mode != turn.turn.mode);
        let ended = ended_note(input, turn, older.last());
        let plan = (turn.turn.plan_id.is_some() && turn.covered_rounds == 0)
            .then(|| notes::plan_note(turn.plan.as_ref()));
        let note_bytes = |note: &Option<String>| note.as_deref().map_or(0, notes::note_bytes);
        let head = byte_count(
            notes::note_bytes(mode)
                .saturating_add(note_bytes(&ended))
                .saturating_add(note_bytes(&plan)),
        );
        let room = if is_current { bound } else { limit }.checked_sub(used.saturating_add(head));
        let rendered = match room {
            Some(room) => render_turn(turn, input.caps, input.blob_texts, room)?,
            None => Rendered::TooLarge,
        };
        let Rendered::Turn(mut rendered) = rendered else {
            if is_current {
                return Err(too_large());
            }
            trimmed = true;
            break;
        };
        if let Some(note) = plan {
            if rendered.opens {
                notes::open_with(&note, &mut rendered.messages);
            } else {
                // The first message belongs to a step, and what was sent of it must not change.
                rendered
                    .messages
                    .insert(0, ChatMessage::User { text: note });
            }
        }
        if let Some(note) = ended {
            notes::open_with(&note, &mut rendered.messages);
        }
        if changed {
            notes::open_with(mode, &mut rendered.messages);
        }
        first_note = (!changed).then_some(mode);
        used = used.saturating_add(rendered_bytes(&rendered.messages));
        selected.push(rendered);
        before = older;
    }
    if let (Some(note), Some(first)) = (first_note, selected.last_mut()) {
        notes::open_with(note, &mut first.messages);
    }
    let turns = u32::try_from(selected.len()).unwrap_or(u32::MAX);
    let (mut messages, mut steps) = (Vec::new(), Vec::new());
    for turn in selected.into_iter().rev() {
        messages.extend(turn.messages);
        steps.extend(turn.steps);
    }
    let shown = steps.iter().map(|step: &StepBytes| step.total).sum();
    let notes = rendered_bytes(&messages).saturating_sub(shown);
    if let Some(root) = &root {
        notes::open_with(&root.text, &mut messages);
    }
    Ok(Selection {
        messages,
        turns,
        trimmed,
        instructions,
        notes,
        root,
        steps,
    })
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

fn rendered_bytes(messages: &[ChatMessage]) -> u64 {
    messages
        .iter()
        .map(|message| byte_count(message_bytes(message)))
        .fold(0, u64::saturating_add)
}
