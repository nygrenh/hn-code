//! The typed request for a summary.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

/// Longest focus a master takes, in bytes.
const MAX_FOCUS: usize = 2_048;

/// A typed `/summarise`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SummariseText {
    /// Asks for a summary that pays attention to this.
    Ask(Option<String>),
    /// The focus is longer than a master takes.
    FocusTooLong,
}

impl SummariseText {
    /// The request with `focus`; a blank one is none.
    pub fn new(focus: &str) -> Self {
        let focus = focus.trim();
        match focus.len() {
            0 => Self::Ask(None),
            1..=MAX_FOCUS => Self::Ask(Some(focus.to_owned())),
            _ => Self::FocusTooLong,
        }
    }

    /// What to say about a focus that is too long.
    pub const fn too_long() -> &'static str {
        "Say in fewer words what the summary should pay attention to"
    }
}

/// Reads `/summarise [focus]`, in either spelling; `None` for any other text.
pub fn summarise_text(text: &str) -> Option<SummariseText> {
    let text = text.trim();
    let rest = text
        .strip_prefix("/summarise")
        .or_else(|| text.strip_prefix("/summarize"))?;
    (rest.is_empty() || rest.starts_with(char::is_whitespace)).then(|| SummariseText::new(rest))
}
