//! The question a proposed plan asks. It never takes a key from the composer before the user
//! moves to it, so typing a message cannot start work.
use crate::prelude::*;

use client_present::{
    PlanChoice, plan_heading, plan_mode_effect, plan_note_hint, plan_ready, plan_sending,
    plan_status, plan_waiting,
};
use client_state::re_exports::TurnId;
use client_state::view::{PendingState, PlanStanding, PlanView, SessionView, WorkStatus};
use id_base::PlanId;

use crate::approval::PromptKey;
use crate::composer::{Composer, ComposerKey};
use crate::text::prefixed_rows;

mod rows;

pub(crate) use rows::{plan_rows, work_rows};

/// Prefixes of the question's first and later rows.
const QUESTION: (&str, &str) = ("! ", "  ");
/// Prefix of the rows under the question.
const UNDER: (&str, &str) = ("  ", "  ");
/// Prefixes of an answer's first and later rows, after its key.
const ANSWER: (&str, &str) = ("  ", "    ");

/// A plan to ask about, as the user sees it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanRequest {
    plan: PlanId,
    leaf: TurnId,
    question: String,
    answers: Vec<(PlanChoice, String)>,
    mode: String,
    sending: Option<&'static str>,
}

impl PlanRequest {
    /// The plan that waits in `view`, or with `reopened` one that was put aside. `pending`
    /// gives the state of an answer on its way.
    pub fn of(
        view: &SessionView,
        reopened: Option<PlanId>,
        pending: impl FnOnce(PlanId) -> Option<PendingState>,
    ) -> Option<Self> {
        let leaf = view.active_leaf?;
        let (plan, state, choices) = match plan_waiting(view) {
            Some(plan) => (plan, plan_ready().to_owned(), PlanChoice::ALL.as_slice()),
            None => {
                let plan = put_aside(view).filter(|plan| reopened == Some(plan.id))?;
                let choices = [PlanChoice::Here, PlanChoice::Fresh].as_slice();
                (plan, plan_status(view, plan, None), choices)
            }
        };
        let version = match plan.version {
            0 | 1 => String::new(),
            _ => format!(" ({})", plan_heading(plan.version)),
        };
        let usage = view.context_usage();
        Some(Self {
            plan: plan.id,
            leaf,
            question: format!("{state}: {}{version}", plan.title),
            answers: choices
                .iter()
                .map(|choice| (*choice, choice.effect(usage)))
                .collect(),
            mode: plan_mode_effect(None),
            sending: pending(plan.id).as_ref().map(plan_sending),
        })
    }

    /// The plan.
    pub const fn plan(&self) -> PlanId {
        self.plan
    }

    /// The last turn when the plan was shown.
    pub const fn leaf(&self) -> TurnId {
        self.leaf
    }
}

/// The current plan when it was put aside and can still be accepted now.
pub fn put_aside(view: &SessionView) -> Option<&PlanView> {
    view.current_plan().filter(|plan| {
        view.plan_standing(plan.id) == Some(PlanStanding::Rejected)
            && WorkStatus::of(view).is_none()
    })
}

/// What a key did in a [`PlanPrompt`].
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PlanAction {
    /// The prompt used the key.
    Edited,
    /// The keys go back to the composer.
    Leave,
    /// The prompt does not use the key; it belongs to the composer.
    Unhandled,
    /// Answer with this choice and note.
    Answer {
        /// The answer.
        choice: PlanChoice,
        /// The note, as typed.
        note: String,
    },
}

/// Where the keys go.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum Keys {
    /// To the composer; Tab moves them here.
    #[default]
    Composer,
    Answers,
    Note,
}

/// The question about a plan, above the composer until the user moves to it with Tab.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PlanPrompt {
    request: PlanRequest,
    note: Composer,
    keys: Keys,
}

impl PlanPrompt {
    /// Asks about `request`; the composer keeps the keys.
    pub fn new(request: PlanRequest) -> Self {
        Self {
            request,
            note: Composer::new(),
            keys: Keys::Composer,
        }
    }

    /// What it asks about.
    pub const fn request(&self) -> &PlanRequest {
        &self.request
    }

    /// Whether the prompt has the keys.
    pub fn focused(&self) -> bool {
        self.keys != Keys::Composer
    }

    /// Whether the note is being written.
    pub(crate) fn editing_note(&self) -> bool {
        self.keys == Keys::Note
    }

    /// Moves the keys here, unless an answer is on its way.
    pub const fn focus(&mut self) {
        if self.request.sending.is_none() {
            self.keys = Keys::Answers;
        }
    }

    /// Shows newer facts about the same plan and keeps the note. An answer must be about what
    /// is on screen, so the keys go back when the conversation moved on.
    pub(crate) fn update(&mut self, request: PlanRequest) {
        if request.leaf != self.request.leaf || request.sending.is_some() {
            self.keys = Keys::Composer;
        }
        self.request = request;
    }

    /// Applies one key while the prompt has the keys. Enter answers nothing.
    pub fn apply(&mut self, key: PromptKey) -> PlanAction {
        match (self.keys, key) {
            (Keys::Composer, _) => PlanAction::Unhandled,
            (Keys::Note, PromptKey::Cancel | PromptKey::Key(ComposerKey::Submit)) => {
                self.keys = Keys::Answers;
                PlanAction::Edited
            }
            (Keys::Note, PromptKey::Key(key)) => {
                self.note.apply(key);
                PlanAction::Edited
            }
            (Keys::Answers, PromptKey::Cancel | PromptKey::Key(ComposerKey::Char('\t'))) => {
                self.keys = Keys::Composer;
                PlanAction::Leave
            }
            (Keys::Answers, PromptKey::Key(ComposerKey::Char(ch))) => self.letter(ch),
            (Keys::Answers, PromptKey::Key(ComposerKey::Paste(_))) => {
                self.keys = Keys::Composer;
                PlanAction::Unhandled
            }
            (Keys::Answers, PromptKey::Key(_)) => PlanAction::Edited,
        }
    }

    fn letter(&mut self, ch: char) -> PlanAction {
        let ch = ch.to_ascii_lowercase();
        if ch == NOTE_KEY {
            self.keys = Keys::Note;
            return PlanAction::Edited;
        }
        let mut answers = self.request.answers.iter().map(|(choice, _)| *choice);
        match answers.find(|choice| key_of(*choice) == ch) {
            Some(choice) => {
                // A second press must not answer twice.
                self.keys = Keys::Composer;
                PlanAction::Answer {
                    choice,
                    note: self.note.text().to_owned(),
                }
            }
            // Any other letter starts a message.
            None => {
                self.keys = Keys::Composer;
                PlanAction::Unhandled
            }
        }
    }

    /// Rows above the composer, at most `max_rows`.
    pub(crate) fn banner(&self, width: u16, max_rows: usize) -> Vec<Row> {
        let wrap = WrapWidth::Columns(width);
        let under = match self.request.sending {
            Some(sending) => sending.to_owned(),
            None => {
                let labels: Vec<_> = self.request.answers.iter().map(|it| it.0.label()).collect();
                format!("Tab to choose: {}", labels.join(", "))
            }
        };
        let mut rows = prefixed_rows(&self.request.question, wrap, RowStyle::Bold, QUESTION);
        let hint = prefixed_rows(&under, wrap, RowStyle::Dim, UNDER);
        rows.truncate(max_rows.saturating_sub(hint.len()).max(1));
        rows.extend(hint);
        rows.truncate(max_rows);
        rows
    }

    pub(crate) fn wanted_rows(&self, width: u16) -> usize {
        self.layout(width, usize::MAX).0.len()
    }

    /// Rows in place of the composer, within `max_rows`, and the note's cursor. When the
    /// explanations do not fit, the keys stay.
    pub(crate) fn layout(&self, width: u16, max_rows: usize) -> (Vec<Row>, Option<(usize, usize)>) {
        let wrap = WrapWidth::Columns(width);
        let question = prefixed_rows(&self.request.question, wrap, RowStyle::Bold, QUESTION);
        let editing = self.keys == Keys::Note;
        let (note, cursor) = if editing {
            self.note.layout(width, max_rows.saturating_sub(2).max(1))
        } else {
            (self.note_row(wrap), (0, 0))
        };
        let hint = if editing {
            "Enter or Esc keeps the note and goes back to the answers"
        } else {
            "Esc back to the message field"
        };
        let hint = prefixed_rows(hint, wrap, RowStyle::Dim, UNDER);
        let mut rows = question.clone();
        rows.extend(self.answer_rows(wrap));
        if rows.len() + note.len() + hint.len() > max_rows {
            rows = self.short_rows(wrap, max_rows.saturating_sub(note.len()));
        }
        let top = rows.len();
        rows.extend(note);
        rows.extend(hint);
        rows.truncate(max_rows);
        let cursor = (editing && top + cursor.0 < rows.len()).then_some((top + cursor.0, cursor.1));
        (rows, cursor)
    }

    fn answer_rows(&self, wrap: WrapWidth) -> Vec<Row> {
        let mut rows = Vec::new();
        for (choice, effect) in &self.request.answers {
            if *choice == PlanChoice::Aside {
                rows.extend(prefixed_rows(
                    &self.request.mode,
                    wrap,
                    RowStyle::Dim,
                    UNDER,
                ));
            }
            let text = format!("{} {}: {effect}", key_of(*choice), choice.label());
            rows.extend(prefixed_rows(&text, wrap, RowStyle::Plain, ANSWER));
        }
        if !self
            .request
            .answers
            .iter()
            .any(|it| it.0 == PlanChoice::Aside)
        {
            rows.extend(prefixed_rows(
                &self.request.mode,
                wrap,
                RowStyle::Dim,
                UNDER,
            ));
        }
        rows
    }

    /// The keys alone, for a terminal too small for the rest.
    fn short_rows(&self, wrap: WrapWidth, max_rows: usize) -> Vec<Row> {
        let keys: Vec<_> = self
            .request
            .answers
            .iter()
            .map(|(choice, _)| format!("{} {}", key_of(*choice), choice.label()))
            .collect();
        let keys = prefixed_rows(&keys.join("   "), wrap, RowStyle::Plain, UNDER);
        let mut rows = prefixed_rows(&self.request.question, wrap, RowStyle::Bold, QUESTION);
        rows.truncate(max_rows.saturating_sub(keys.len()));
        rows.extend(keys);
        rows
    }

    fn note_row(&self, wrap: WrapWidth) -> Vec<Row> {
        let text = match self.note.text().trim() {
            "" => format!("{NOTE_KEY} {}", plan_note_hint()),
            note => format!("{NOTE_KEY} Note: {}", note.replace('\n', " ")),
        };
        // One row, so that a long note cannot push the answers away.
        vec![Row::truncated(&format!("  {text}"), RowStyle::Plain, wrap)]
    }
}

/// Opens the note.
const NOTE_KEY: char = 'a';

const fn key_of(choice: PlanChoice) -> char {
    match choice {
        PlanChoice::Here => 'h',
        PlanChoice::Fresh => 'f',
        PlanChoice::Aside => 'n',
    }
}
