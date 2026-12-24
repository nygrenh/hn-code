//! Picks and renders the turns of one request, newest first.
use crate::prelude::*;

use agent::{ChatMessage, MAX_CHAT_REQUEST_BYTES};
use session::{BranchTurn, re_exports::TurnId};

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
    /// The oldest included turn, when older ones were left out.
    pub(super) reads_from: Option<TurnId>,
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

/// How much of the view goes in.
#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum Scope {
    /// What one request holds.
    Request,
    /// All of it, to be read in parts.
    Everything,
}

/// A rendered turn with the notes that go before it.
struct Opened {
    turn: RenderedTurn,
    /// Its mode, unless the turn before it has the same.
    mode: Option<&'static str>,
    others: Vec<String>,
}

/// Renders the newest turn whole, then older ones until the next one no longer fits.
pub(super) fn select(input: &ContextInput<'_>, scope: Scope) -> Result<Selection, Error> {
    let tool_bytes: usize = input
        .tools
        .iter()
        .map(|tool| {
            tool.name().as_str().len() + tool.description().len() + tool.input_schema().len()
        })
        .sum();
    let instructions = byte_count(input.system.map_or(0, str::len).saturating_add(tool_bytes));
    let root_view = input.view.view.root.as_ref();
    let root = root_view.map(|root| render_root(root, input.blob_texts));
    let root_bytes = root
        .as_ref()
        .map_or(0, |root| notes::note_bytes(&root.text));
    let mut used = instructions.saturating_add(byte_count(root_bytes));
    let (bound, limit) = match scope {
        Scope::Request => {
            let bound = byte_count(MAX_CHAT_REQUEST_BYTES);
            (bound, input.budget.effective_bytes().min(bound))
        }
        Scope::Everything => (u64::MAX, u64::MAX),
    };
    let mut selected: Vec<Opened> = Vec::new();
    // The mode of the oldest selected turn, which it needs once it is the first one sent.
    let mut first_mode = None;
    let mut first_turn = None;
    let mut trimmed = input.view.trimmed;
    let mut before = input.view.view.turns.as_slice();
    while let Some((turn, older)) = before.split_last() {
        let is_current = selected.is_empty();
        if !is_current
            && scope == Scope::Request
            && parent::is_cutoff(turn, root_view.map(|root| root.id))
        {
            trimmed = true;
            break;
        }
        let mode = notes::mode_note(turn.turn.mode);
        let changed = older
            .last()
            .is_none_or(|previous| previous.turn.mode != turn.turn.mode);
        let plan = (turn.turn.plan_id.is_some() && turn.covered_rounds == 0)
            .then(|| notes::plan_note(turn.plan.as_ref()));
        let others: Vec<String> = ended_note(input, turn, older.last())
            .into_iter()
            .chain(plan)
            .collect();
        let head = byte_count(
            others
                .iter()
                .map(|note| notes::note_bytes(note))
                .fold(notes::note_bytes(mode), usize::saturating_add),
        );
        // Once something is left out, a note says so.
        let left_out = match trimmed || !older.is_empty() {
            true => byte_count(notes::note_bytes(notes::LEFT_OUT_NOTE)),
            false => 0,
        };
        let room = match is_current {
            true => bound,
            false => limit.saturating_sub(left_out),
        };
        let room = room.checked_sub(used.saturating_add(head));
        let rendered = match room {
            Some(room) => render_turn(turn, input.caps, input.blob_texts, room)?,
            None => Rendered::TooLarge,
        };
        let Rendered::Turn(rendered) = rendered else {
            if is_current {
                return Err(too_large());
            }
            trimmed = true;
            break;
        };
        let opened = Opened {
            turn: rendered,
            mode: changed.then_some(mode),
            others,
        };
        used = used.saturating_add(opened.bytes());
        first_mode = Some(mode);
        first_turn = Some(turn.turn.turn_id);
        selected.push(opened);
        before = older;
    }
    if let Some(first) = selected.last_mut() {
        first.mode = first_mode;
    }
    let turns = u32::try_from(selected.len()).unwrap_or(u32::MAX);
    let mut opening: Vec<&str> = root.iter().map(|root| root.text.as_str()).collect();
    opening.extend(trimmed.then_some(notes::LEFT_OUT_NOTE));
    let (mut messages, mut steps) = (Vec::new(), Vec::new());
    for opened in selected.into_iter().rev() {
        opened.append(&mut opening, &mut messages, &mut steps);
    }
    notes::open_with(&opening, false, &mut messages);
    let shown = steps
        .iter()
        .map(|step: &StepBytes| step.total)
        .fold(byte_count(root_bytes), u64::saturating_add);
    Ok(Selection {
        notes: rendered_bytes(&messages).saturating_sub(shown),
        messages,
        turns,
        trimmed,
        reads_from: first_turn.filter(|_| trimmed),
        instructions,
        root,
        steps,
    })
}

impl Opened {
    /// Its bytes with its own notes.
    fn bytes(&self) -> u64 {
        let notes = self
            .mode
            .into_iter()
            .chain(self.others.iter().map(String::as_str));
        let notes = notes.map(|note| byte_count(notes::note_bytes(note)));
        notes.fold(rendered_bytes(&self.turn.messages), u64::saturating_add)
    }

    /// Adds its messages after `opening`, which it takes, and its own notes.
    fn append(
        self,
        opening: &mut Vec<&str>,
        messages: &mut Vec<ChatMessage>,
        steps: &mut Vec<StepBytes>,
    ) {
        let Self {
            mut turn,
            mode,
            others,
        } = self;
        let mut head = std::mem::take(opening);
        head.extend(mode);
        head.extend(others.iter().map(String::as_str));
        let rendered = turn.messages.len();
        notes::open_with(&head, turn.opens, &mut turn.messages);
        let mut end = messages.len() + turn.messages.len() - rendered;
        for mut step in turn.steps {
            end += step.count;
            step.end = end;
            steps.push(step);
        }
        messages.append(&mut turn.messages);
    }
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
