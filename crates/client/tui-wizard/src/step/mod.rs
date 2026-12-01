//! A step: an id, a title, explanation text and one widget.
use crate::prelude::*;

use crate::widget::Widget;
use crate::{Confirm, Done, Progress, Review, SearchList, SecretInput, Select, TextInput};

/// Identifies a step; answers are looked up by it.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct StepId(String);

impl StepId {
    /// An id from a short stable name such as `"provider"`.
    pub fn new(id: &str) -> Self {
        Self(id.to_owned())
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl From<&str> for StepId {
    fn from(id: &str) -> Self {
        Self::new(id)
    }
}

impl AsRef<str> for StepId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for StepId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Checks an answer against the earlier ones; `Err` carries the human message
/// shown under the field.
type Validator = Box<dyn Fn(&Answers, &Answer) -> Result<(), String> + Send>;

/// One wizard step. Build with a widget constructor and the chained setters.
pub struct Step {
    pub(crate) id: StepId,
    pub(crate) title: String,
    pub(crate) help: String,
    pub(crate) review_label: Option<String>,
    pub(crate) skipped: bool,
    pub(crate) unnumbered: bool,
    pub(crate) error: Option<String>,
    pub(crate) validator: Option<Validator>,
    pub(crate) widget: Widget,
}

impl Step {
    fn new(id: &str, title: &str, widget: Widget) -> Self {
        Self {
            id: StepId::new(id),
            title: title.to_owned(),
            help: String::new(),
            review_label: None,
            skipped: false,
            unnumbered: false,
            error: None,
            validator: None,
            widget,
        }
    }

    /// A single-choice list.
    pub fn select(id: &str, title: &str, widget: Select) -> Self {
        Self::new(id, title, Widget::Select(widget))
    }

    /// A text field.
    pub fn text(id: &str, title: &str, widget: TextInput) -> Self {
        Self::new(id, title, Widget::Text(widget))
    }

    /// A masked secret field.
    pub fn secret(id: &str, title: &str, widget: SecretInput) -> Self {
        Self::new(id, title, Widget::Secret(widget))
    }

    /// A filterable list; entering the step emits [`Effect::Load`](crate::Effect::Load).
    pub fn search(id: &str, title: &str, widget: SearchList) -> Self {
        Self::new(id, title, Widget::Search(widget))
    }

    /// A yes/no question.
    pub fn confirm(id: &str, title: &str, widget: Confirm) -> Self {
        Self::new(id, title, Widget::Confirm(widget))
    }

    /// The review screen listing every step given a [`review_as`](Self::review_as) label.
    pub fn review(id: &str, title: &str, widget: Review) -> Self {
        Self::new(id, title, Widget::Review(widget))
    }

    /// A progress screen; entering it emits [`Effect::Run`](crate::Effect::Run).
    /// A single phase makes a "please wait" step for a check or fetch.
    pub fn progress(id: &str, title: &str, widget: Progress) -> Self {
        Self::new(id, title, Widget::Progress(widget))
    }

    /// The final screen; Enter completes the wizard.
    pub fn done(id: &str, title: &str, widget: Done) -> Self {
        Self::new(id, title, Widget::Done(widget))
    }

    /// One or two plain sentences under the title.
    #[must_use]
    pub fn help(mut self, help: &str) -> Self {
        help.clone_into(&mut self.help);
        self
    }

    /// Lists the step on the review screen under `label`.
    #[must_use]
    pub fn review_as(mut self, label: &str) -> Self {
        self.review_label = Some(label.to_owned());
        self
    }

    /// Leaves the step out of "Step N of M", for a step that may or may not
    /// appear; its own screen shows no number.
    #[must_use]
    pub const fn unnumbered(mut self) -> Self {
        self.unnumbered = true;
        self
    }

    /// Starts the step skipped; see [`Wizard::set_skipped`](crate::Wizard::set_skipped).
    #[must_use]
    pub const fn skipped(mut self, skipped: bool) -> Self {
        self.skipped = skipped;
        self
    }

    /// Checks the answer on Enter. On `Err` the message shows under the field
    /// and the wizard stays on the step with the input intact.
    #[must_use]
    pub fn validate<F>(mut self, check: F) -> Self
    where
        F: Fn(&Answers, &Answer) -> Result<(), String> + Send + 'static,
    {
        self.validator = Some(Box::new(check));
        self
    }

    /// The step's id.
    pub const fn id(&self) -> &StepId {
        &self.id
    }

    /// True when the step is skipped, explicitly or as a single-item list.
    pub(crate) fn is_skipped(&self) -> bool {
        self.skipped || self.auto_answer().is_some()
    }

    /// The answer recorded when the step is skipped as a single-item list.
    pub(crate) fn auto_answer(&self) -> Option<Answer> {
        match &self.widget {
            Widget::Select(select) => select.auto_answer(),
            _ => None,
        }
    }
}

impl std::fmt::Debug for Step {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Step")
            .field("id", &self.id)
            .field("title", &self.title)
            .field("skipped", &self.skipped)
            .finish_non_exhaustive()
    }
}
