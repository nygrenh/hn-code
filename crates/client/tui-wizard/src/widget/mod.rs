//! Widget state: the pure, key-driven part of each step kind.
use crate::prelude::*;

pub use confirm::Confirm;
pub use done::Done;
pub use progress::{Phase, PhaseState, Progress};
pub use review::Review;
pub use search::{Column, SearchList, SearchRow, SearchStatus};
pub use secret::SecretInput;
pub use select::{Select, SelectItem};
pub use text::TextInput;

pub(crate) use line::LineEditor;

mod confirm;
mod done;
mod line;
mod progress;
mod review;
mod search;
mod secret;
mod select;
mod text;

/// What a widget wants after a key.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Flow {
    /// Nothing for the wizard to do.
    Stay,
    /// Accept the step.
    Submit,
    /// Load the list again.
    Reload,
}

/// The widget of one step.
#[derive(Debug)]
pub(crate) enum Widget {
    Select(Select),
    Text(TextInput),
    Secret(SecretInput),
    Search(SearchList),
    Confirm(Confirm),
    Review(Review),
    Progress(Progress),
    Done(Done),
}

impl Widget {
    /// The answer the widget would give now; `None` for display-only widgets
    /// and for a list with nothing selected.
    pub(crate) fn answer(&self) -> Option<Answer> {
        match self {
            Self::Select(w) => w.answer(),
            Self::Text(w) => Some(w.answer()),
            Self::Secret(w) => Some(w.answer()),
            Self::Search(w) => w.answer(),
            Self::Confirm(w) => Some(w.answer()),
            Self::Review(_) | Self::Progress(_) | Self::Done(_) => None,
        }
    }

    /// A one-line description of the current value, for the review screen.
    pub(crate) fn summary(&self) -> String {
        match self {
            Self::Select(w) => w.summary(),
            Self::Text(w) => w.summary(),
            Self::Secret(w) => w.summary(),
            Self::Search(w) => w.summary(),
            Self::Confirm(w) => w.summary(),
            Self::Review(_) | Self::Progress(_) | Self::Done(_) => String::new(),
        }
    }

    pub(crate) fn key(&mut self, key: Key) -> Flow {
        match self {
            Self::Select(w) => w.key(key),
            Self::Text(w) => w.key(key),
            Self::Secret(w) => w.key(key),
            Self::Search(w) => w.key(key),
            Self::Confirm(w) => w.key(key),
            Self::Review(_) | Self::Progress(_) | Self::Done(_) => Flow::Stay,
        }
    }

    pub(crate) fn paste(&mut self, text: &str) {
        match self {
            Self::Text(w) => w.paste(text),
            Self::Secret(w) => w.paste(text),
            Self::Search(w) => w.paste(text),
            _ => {}
        }
    }
}
