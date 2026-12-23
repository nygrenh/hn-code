//! The calls panel: a page of what one script called, in the live region.
use crate::prelude::*;

use crate::composer::ComposerKey;
use crate::text::prefixed_rows;

const KEYS: &str = "↑↓ page · ←→ script · s print source · r reload · Esc done";

/// What a panel key asks for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CallsAction {
    /// Show the calls before these.
    Earlier,
    /// Show the calls after these.
    Later,
    /// Show the script before this one.
    PreviousScript,
    /// Show the script after this one.
    NextScript,
    /// Print the script's complete source to scrollback.
    PrintSource,
    /// Read the page again.
    Reload,
    /// Close the panel.
    Close,
}

/// One page of a script's calls; it has the keys while shown.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct CallsPanel {
    title: String,
    rows: Vec<String>,
    note: String,
}

impl CallsPanel {
    /// A panel titled after its script.
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            ..Self::default()
        }
    }

    /// Sets the calls shown, one row each.
    #[must_use]
    pub fn with_rows(mut self, rows: Vec<String>) -> Self {
        self.rows = rows;
        self
    }

    /// Sets the line under the calls: the position, or why none show.
    #[must_use]
    pub fn with_note(mut self, note: impl Into<String>) -> Self {
        self.note = note.into();
        self
    }

    /// The action of `key`; `None` when the panel does not use it.
    pub const fn action(key: &ComposerKey) -> Option<CallsAction> {
        Some(match key {
            ComposerKey::Up | ComposerKey::Char('k') => CallsAction::Earlier,
            ComposerKey::Down | ComposerKey::Char('j') => CallsAction::Later,
            ComposerKey::Left | ComposerKey::Char('h') => CallsAction::PreviousScript,
            ComposerKey::Right | ComposerKey::Char('l') => CallsAction::NextScript,
            ComposerKey::Char('s') => CallsAction::PrintSource,
            ComposerKey::Char('r') => CallsAction::Reload,
            _ => return None,
        })
    }

    /// Rows within `max_rows`: the title, the calls that fit, the note and the keys.
    pub fn layout(&self, width: u16, max_rows: usize) -> Vec<Row> {
        let wrap = WrapWidth::Columns(width);
        let single = |text: &str, style, marker| {
            let mut rows = prefixed_rows(text, wrap, style, marker);
            rows.truncate(1);
            rows
        };
        let mut rows = single(&self.title, RowStyle::Bold, ("", ""));
        let footer = [self.note.as_str(), KEYS];
        let room = max_rows.saturating_sub(rows.len() + footer.len());
        for text in self.rows.iter().take(room) {
            rows.extend(single(text, RowStyle::Plain, ("  ", "  ")));
        }
        for text in footer.into_iter().filter(|text| !text.is_empty()) {
            rows.push(Row::truncated(text, RowStyle::Dim, wrap));
        }
        rows.truncate(max_rows);
        rows
    }
}
