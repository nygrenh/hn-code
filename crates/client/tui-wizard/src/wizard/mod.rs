//! The wizard state machine.
use crate::prelude::*;

use crate::Step;

mod flow;
mod keys;
mod setters;

/// Work the wizard asks the caller to do.
///
/// The wizard never performs I/O. Run the work, then report the result with
/// the matching setter; there is no deadline, so the caller owns timeouts.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Effect {
    /// Fetch the rows of a list step, then call [`Wizard::set_rows`],
    /// [`Wizard::append_rows`] or [`Wizard::set_load_failed`]. Sent on first
    /// entry (when the list has no rows yet) and when the user retries.
    Load(StepId),
    /// Run the phases of a progress step from phase `from` on, reporting each
    /// with [`Wizard::set_phase`]. Sent on entry and when the user retries.
    Run {
        /// The progress step.
        step: StepId,
        /// Index of the first phase that is not done.
        from: usize,
    },
    /// A step was accepted; adjust later steps now (for example with
    /// [`Wizard::set_skipped`] or [`Wizard::set_select_items`]).
    Answered(StepId),
}

/// A change a skip rule makes to later steps.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Adjust {
    /// Skip or unskip the step.
    Skip(String, bool),
    /// Replace the items of a select step.
    Items(String, Vec<crate::SelectItem>),
    /// Replace the text of a text step.
    Text(String, String),
    /// Whether the total of "Step N of M" is final; without it the header reads "Step N".
    Total(bool),
}

/// See [`Wizard::set_rule`].
type RuleFn = Box<dyn Fn(&Answers) -> Vec<Adjust> + Send>;

pub(crate) struct Rule(pub(crate) RuleFn);

impl std::fmt::Debug for Rule {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Rule")
    }
}

/// How a finished wizard ended.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum Outcome {
    /// The user went through every step; read [`Wizard::answers`].
    Completed,
    /// The user confirmed cancelling.
    Cancelled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Mode {
    Normal,
    ConfirmCancel,
}

/// A titled, ordered list of steps and the user's progress through them.
///
/// Drive it with [`handle`](Self::handle), draw it with
/// [`render`](crate::render), and stop when [`outcome`](Self::outcome) is set.
#[derive(Debug)]
pub struct Wizard {
    pub(crate) title: String,
    pub(crate) steps: Vec<Step>,
    pub(crate) current: usize,
    /// Steps visited before the current one, for Back.
    pub(crate) history: Vec<usize>,
    /// The review step an edit jump came from.
    pub(crate) editing_from: Option<usize>,
    pub(crate) mode: Mode,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) answers: Answers,
    pub(crate) effects: Vec<Effect>,
    pub(crate) frame: usize,
    pub(crate) cancel_note: String,
    pub(crate) rule: Option<Rule>,
    pub(crate) total_known: bool,
}

/// One row of the review screen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ReviewRow {
    pub(crate) step: usize,
    pub(crate) label: String,
    pub(crate) value: String,
}

impl Wizard {
    /// A wizard positioned on its first step that is not skipped.
    ///
    /// Read [`take_effects`](Self::take_effects) once before the first input:
    /// the first step may already ask for work.
    pub fn new(title: &str, steps: Vec<Step>) -> Self {
        Self::start(title, steps, None)
    }

    /// As [`new`](Self::new), with a [skip rule](Self::set_rule) already in
    /// force, so the first step shown is the right one.
    pub fn with_rule<F>(title: &str, steps: Vec<Step>, rule: F) -> Self
    where
        F: Fn(&Answers) -> Vec<Adjust> + Send + 'static,
    {
        Self::start(title, steps, Some(Rule(Box::new(rule))))
    }

    fn start(title: &str, steps: Vec<Step>, rule: Option<Rule>) -> Self {
        let mut wizard = Self {
            title: title.to_owned(),
            steps,
            current: 0,
            history: Vec::new(),
            editing_from: None,
            mode: Mode::Normal,
            outcome: None,
            answers: Answers::default(),
            effects: Vec::new(),
            frame: 0,
            cancel_note: String::new(),
            rule,
            total_known: true,
        };
        wizard.apply_rule();
        wizard.advance_from(None);
        wizard
    }

    /// Feeds one input and returns the work it caused.
    pub fn handle(&mut self, input: Input) -> Vec<Effect> {
        if self.outcome.is_none() {
            match input {
                Input::Key(key) => self.on_key(key),
                Input::Paste(text) if self.mode == Mode::Normal => {
                    if let Some(step) = self.steps.get_mut(self.current) {
                        step.widget.paste(&text);
                        step.error = None;
                    }
                }
                Input::Tick => self.frame = self.frame.wrapping_add(1),
                Input::Paste(_) | Input::Resize => {}
            }
        }
        self.take_effects()
    }

    /// Drains the pending effects.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// Set once the wizard finished or was cancelled.
    pub const fn outcome(&self) -> Option<Outcome> {
        self.outcome
    }

    /// The answers of every step accepted so far.
    pub const fn answers(&self) -> &Answers {
        &self.answers
    }

    /// The id of the step on screen, if any.
    pub fn current_id(&self) -> Option<&StepId> {
        self.steps.get(self.current).map(Step::id)
    }

    /// True while the cancel confirmation is on screen.
    pub fn confirming_cancel(&self) -> bool {
        self.mode == Mode::ConfirmCancel
    }

    /// Text shown in the cancel confirmation, such as what was already created.
    pub fn set_cancel_note(&mut self, note: &str) {
        note.clone_into(&mut self.cancel_note);
    }

    /// "Step N of M" over the steps that are not skipped. Progress and final
    /// screens and unnumbered steps are not steps; they have no position.
    pub fn position(&self) -> Option<(usize, usize)> {
        use crate::widget::Widget;
        let numbered = |step: &Step| {
            !step.unnumbered && !matches!(step.widget, Widget::Done(_) | Widget::Progress(_))
        };
        if !numbered(self.steps.get(self.current)?) {
            return None;
        }
        let all = self
            .steps
            .iter()
            .enumerate()
            .filter(|(_, step)| !step.is_skipped() && numbered(step));
        let total = all.clone().count();
        let number = all.filter(|(index, _)| *index <= self.current).count();
        Some((number, total))
    }

    /// Whether the header may show the total.
    pub const fn total_known(&self) -> bool {
        self.total_known
    }

    pub(crate) fn review_rows(&self) -> Vec<ReviewRow> {
        self.steps
            .iter()
            .enumerate()
            .take(self.current)
            .filter(|(_, step)| !step.is_skipped() && self.answers.get(step.id.as_str()).is_some())
            .filter_map(|(index, step)| {
                step.review_label.as_ref().map(|label| ReviewRow {
                    step: index,
                    label: label.clone(),
                    value: step.widget.summary(),
                })
            })
            .collect()
    }
}
