//! The shared wizard component: step navigation, discard confirmation and a
//! phased submission, plus the views that draw them. Flow owners keep their
//! own data and validation; they pass the blocking reason of the current step.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use fields::{choice_card, field, review_section, stepper};
pub(crate) use keys::nav_key;
pub(crate) use submit::{Phase, PhaseState, Submission};
pub(crate) use view::{Chrome, done_screen, frame, modal, outline, solid};

mod fields;
mod keys;
mod submit;
mod view;

/// Focuses the first field of a step that was just shown.
pub(crate) fn focus_first<M: Send + 'static>() -> iced::Task<M> {
    iced::widget::operation::focus_next()
}

/// Tab (`true`) or Shift-Tab between fields.
pub(crate) fn focus_step<M: Send + 'static>(forward: bool) -> iced::Task<M> {
    if forward {
        iced::widget::operation::focus_next()
    } else {
        iced::widget::operation::focus_previous()
    }
}

/// What a press or key asks of the flow.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Nav {
    /// Enter or the primary button.
    Primary,
    /// The Back button.
    Back,
    /// The Cancel button.
    Cancel,
    /// Escape: back, then cancel from the first step.
    Esc,
    /// Confirms discarding the draft.
    Discard,
    /// Dismisses the discard question.
    KeepEditing,
    /// Jumps to an earlier step from the review.
    Edit(usize),
    /// Tab.
    Next,
    /// Shift-Tab.
    Previous,
}

/// What the owner must do after [`Flow::update`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Effect {
    /// Nothing more.
    None,
    /// The step changed; focus its first field.
    Moved,
    /// Close the flow; the draft is dropped.
    Cancel,
    /// Start the submission.
    Submit,
    /// Run the failed phase again.
    Retry(usize),
    /// The done screen's action.
    Finish,
    /// Move focus: `true` forward.
    Focus(bool),
}

/// Navigation state of one wizard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Flow {
    steps: Vec<&'static str>,
    current: usize,
    dirty: bool,
    confirm: bool,
    attempted: bool,
    pub(crate) submission: Submission,
}

impl Flow {
    /// A flow over `steps`; the last one is the review.
    pub(crate) fn new(steps: &[&'static str]) -> Self {
        Self {
            steps: steps.to_vec(),
            current: 0,
            dirty: false,
            confirm: false,
            attempted: false,
            submission: Submission::Idle,
        }
    }

    pub(crate) const fn current(&self) -> usize {
        self.current
    }

    pub(crate) fn titles(&self) -> &[&'static str] {
        &self.steps
    }

    pub(crate) fn is_last(&self) -> bool {
        self.current + 1 >= self.steps.len()
    }

    /// Whether the discard question is showing.
    pub(crate) const fn confirming(&self) -> bool {
        self.confirm
    }

    /// Whether the user already pressed the primary button on a blocked step,
    /// so field errors may be shown.
    pub(crate) const fn attempted(&self) -> bool {
        self.attempted
    }

    /// Records that the draft holds something worth confirming before discard.
    pub(crate) fn touch(&mut self) {
        self.dirty = true;
        self.confirm = false;
    }

    /// Marks the draft as saved or empty again.
    pub(crate) fn clean(&mut self) {
        self.dirty = false;
        self.confirm = false;
        self.attempted = false;
    }

    /// Reveals field errors, as after pressing a blocked primary button.
    pub(crate) fn attempt(&mut self) {
        self.attempted = true;
    }

    /// Shows step `index` as current without any checks (derived progress).
    pub(crate) fn show(&mut self, index: usize) {
        let index = index.min(self.steps.len().saturating_sub(1));
        if index != self.current {
            self.current = index;
            self.attempted = false;
        }
    }

    /// Applies `nav`. `blocked` is why the current step cannot advance, if so.
    pub(crate) fn update(&mut self, nav: Nav, blocked: Option<&str>) -> Effect {
        match nav {
            Nav::Next => return Effect::Focus(true),
            Nav::Previous => return Effect::Focus(false),
            Nav::KeepEditing => {
                self.confirm = false;
                return Effect::None;
            }
            Nav::Discard => return Effect::Cancel,
            _ => {}
        }
        if self.submission.is_busy() {
            return Effect::None;
        }
        if matches!(self.submission, Submission::Done) {
            return match nav {
                Nav::Primary => Effect::Finish,
                _ => Effect::None,
            };
        }
        match nav {
            Nav::Primary => self.primary(blocked),
            Nav::Back | Nav::Esc if self.confirm => {
                self.confirm = false;
                Effect::None
            }
            Nav::Back | Nav::Esc => self.back(),
            Nav::Cancel => self.cancel(),
            Nav::Edit(index) if index < self.current => {
                self.submission = Submission::Idle;
                self.go(index)
            }
            _ => Effect::None,
        }
    }

    fn primary(&mut self, blocked: Option<&str>) -> Effect {
        if let Some(index) = self.submission.failed() {
            self.submission.reset_phase(index);
            return Effect::Retry(index);
        }
        if blocked.is_some() {
            self.attempted = true;
            return Effect::None;
        }
        self.confirm = false;
        if self.is_last() {
            return Effect::Submit;
        }
        self.go(self.current + 1)
    }

    fn back(&mut self) -> Effect {
        if matches!(self.submission, Submission::Running(_)) {
            self.submission = Submission::Idle;
            return Effect::Moved;
        }
        match self.current.checked_sub(1) {
            Some(previous) => self.go(previous),
            None => self.cancel(),
        }
    }

    fn cancel(&mut self) -> Effect {
        if self.dirty && !self.confirm {
            self.confirm = true;
            return Effect::None;
        }
        Effect::Cancel
    }

    fn go(&mut self, index: usize) -> Effect {
        self.current = index;
        self.attempted = false;
        Effect::Moved
    }
}
