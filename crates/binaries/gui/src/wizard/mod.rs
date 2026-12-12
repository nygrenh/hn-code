//! Navigation and chrome for a creation wizard. The owner retains its draft,
//! validation and submission state.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

pub(crate) use fields::{choice_card, choice_chip, field, review_section, stepper};
pub(crate) use focus::{anchored, focus_first};
pub(crate) use keys::nav_key;
pub(crate) use view::{Chrome, StepContent, frame, outline, solid};

mod fields;
mod focus;
mod keys;
mod view;

/// Tab (`true`) or Shift-Tab between fields.
pub(crate) fn focus_step<M: Send + 'static>(forward: bool) -> iced::Task<M> {
    crate::ui::focus_step(forward)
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
    /// Escape closes the active layer, with confirmation for a dirty draft.
    Esc,
    /// Confirms discarding the draft.
    Discard,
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
    /// Move focus: `true` forward.
    Focus(bool),
}

/// Navigation state of one wizard.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Flow {
    steps: Vec<&'static str>,
    current: usize,
    attempted: bool,
}

impl Flow {
    /// A flow over `steps`; the last one is the review.
    pub(crate) fn new(steps: &[&'static str]) -> Self {
        Self {
            steps: steps.to_vec(),
            current: 0,
            attempted: false,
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

    /// Whether the user already pressed the primary button on a blocked step,
    /// so field errors may be shown.
    pub(crate) const fn attempted(&self) -> bool {
        self.attempted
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

    /// Applies a navigation action. The owner decides whether to perform
    /// submission and whether closing needs discard confirmation.
    pub(crate) fn update(&mut self, nav: Nav, blocked: bool) -> Effect {
        match nav {
            Nav::Next => Effect::Focus(true),
            Nav::Previous => Effect::Focus(false),
            Nav::Esc | Nav::Cancel | Nav::Discard => Effect::Cancel,
            Nav::Primary if blocked => {
                self.attempt();
                Effect::None
            }
            Nav::Primary if self.is_last() => Effect::Submit,
            Nav::Primary => self.go(self.current + 1),
            Nav::Back => match self.current.checked_sub(1) {
                Some(previous) => self.go(previous),
                None => Effect::Cancel,
            },
            Nav::Edit(index) if index < self.current => self.go(index),
            Nav::Edit(_) => Effect::None,
        }
    }

    fn go(&mut self, index: usize) -> Effect {
        self.current = index;
        self.attempted = false;
        Effect::Moved
    }
}
