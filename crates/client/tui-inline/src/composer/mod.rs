//! Multi-line input with a cursor and submit.
use crate::prelude::*;

use unicode_width::UnicodeWidthChar;

use crate::text::{display_width, sanitize};

/// Prefix of the first input row.
const PROMPT: &str = "› ";
/// Prefix of later input rows.
const CONTINUATION: &str = "  ";
/// Rows the composer shows at most before scrolling.
const MAX_ROWS: usize = 8;

/// An editing key, mapped from terminal events by the front end.
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ComposerKey {
    /// Inserts a character.
    Char(char),
    /// Inserts pasted text; newlines are kept.
    Paste(String),
    /// Inserts a line break.
    Newline,
    /// Submits the input.
    Submit,
    /// Deletes before the cursor.
    Backspace,
    /// Deletes at the cursor.
    Delete,
    /// Cursor left.
    Left,
    /// Cursor right.
    Right,
    /// Cursor up a line.
    Up,
    /// Cursor down a line.
    Down,
    /// Start of the line.
    Home,
    /// End of the line.
    End,
    /// Clears the input.
    Clear,
}

/// What a key did.
#[derive(Clone, Eq, PartialEq)]
#[non_exhaustive]
pub enum ComposerAction {
    /// Nothing changed.
    None,
    /// Text or cursor changed.
    Edited,
    /// Non-blank input was submitted and the composer cleared.
    Submitted(String),
}

impl std::fmt::Debug for ComposerAction {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::None => formatter.write_str("None"),
            Self::Edited => formatter.write_str("Edited"),
            Self::Submitted(text) => write!(formatter, "Submitted({} bytes)", text.len()),
        }
    }
}

/// The input buffer. Input can hold secrets, so `Debug` shows only its size.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct Composer {
    text: String,
    /// Byte offset, always on a char boundary.
    cursor: usize,
}

impl std::fmt::Debug for Composer {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Composer")
            .field("bytes", &self.text.len())
            .field("cursor", &self.cursor)
            .finish()
    }
}

impl Composer {
    /// Empty input.
    pub fn new() -> Self {
        Self::default()
    }

    /// The input.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether the input is empty.
    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Cursor byte offset.
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Replaces the input and puts the cursor at the end.
    pub fn set_text(&mut self, text: &str) {
        self.text = clean_input(text);
        self.cursor = self.text.len();
    }

    /// Applies one key.
    pub fn apply(&mut self, key: ComposerKey) -> ComposerAction {
        match key {
            ComposerKey::Char(ch) => self.insert(&ch.to_string()),
            ComposerKey::Paste(text) => self.insert(&text),
            ComposerKey::Newline => self.insert("\n"),
            ComposerKey::Submit => self.submit(),
            ComposerKey::Backspace => match self.before().chars().next_back() {
                Some(ch) => {
                    let at = self.cursor - ch.len_utf8();
                    self.text.replace_range(at..self.cursor, "");
                    self.cursor = at;
                    ComposerAction::Edited
                }
                None => ComposerAction::None,
            },
            ComposerKey::Delete => match self.after().chars().next() {
                Some(ch) => {
                    self.text
                        .replace_range(self.cursor..self.cursor + ch.len_utf8(), "");
                    ComposerAction::Edited
                }
                None => ComposerAction::None,
            },
            ComposerKey::Left => {
                let to = self
                    .before()
                    .chars()
                    .next_back()
                    .map(|ch| self.cursor - ch.len_utf8());
                self.move_to(to)
            }
            ComposerKey::Right => {
                let to = self
                    .after()
                    .chars()
                    .next()
                    .map(|ch| self.cursor + ch.len_utf8());
                self.move_to(to)
            }
            ComposerKey::Up => {
                let to = self.vertical(-1);
                self.move_to(to)
            }
            ComposerKey::Down => {
                let to = self.vertical(1);
                self.move_to(to)
            }
            ComposerKey::Home => {
                let to = self.line_start();
                self.move_to(Some(to))
            }
            ComposerKey::End => {
                let to = self
                    .after()
                    .find('\n')
                    .map_or(self.text.len(), |offset| self.cursor + offset);
                self.move_to(Some(to))
            }
            ComposerKey::Clear => {
                if self.text.is_empty() {
                    return ComposerAction::None;
                }
                self.text.clear();
                self.cursor = 0;
                ComposerAction::Edited
            }
        }
    }

    /// Shows `hint` after the prompt while the input is empty.
    pub(crate) fn layout_hinted(
        &self,
        hint: &str,
        width: u16,
        max_rows: usize,
    ) -> (Vec<Row>, (usize, usize)) {
        let (rows, cursor) = self.layout(width, max_rows);
        if !self.is_empty() {
            return (rows, cursor);
        }
        let row = Row::truncated(
            &format!("{PROMPT}{hint}"),
            RowStyle::Dim,
            WrapWidth::Columns(width),
        );
        (vec![row], cursor)
    }

    /// Lays the input out at `width`, at most `max_rows` rows (scrolled to keep
    /// the cursor visible). Returns the rows and the cursor's row and column.
    pub fn layout(&self, width: u16, max_rows: usize) -> (Vec<Row>, (usize, usize)) {
        let columns = usize::from(width.max(1));
        let prefix = display_width(PROMPT);
        let prefixed = columns > prefix;
        let inner = if prefixed { columns - prefix } else { columns };
        let mut rows: Vec<String> = Vec::new();
        let mut cursor = (0, 0);
        let mut start = 0;
        for (line_index, line) in self.text.split('\n').enumerate() {
            let lead = match (prefixed, line_index) {
                (false, _) => "",
                (true, 0) => PROMPT,
                (true, _) => CONTINUATION,
            };
            let lead_width = display_width(lead);
            let mut row = lead.to_owned();
            let mut used = 0;
            let mut offset = start;
            for ch in line.chars() {
                let mut ch_width = ch.width().unwrap_or(0);
                let shown = if ch_width > inner {
                    ch_width = 1;
                    '?'
                } else {
                    ch
                };
                if used + ch_width > inner {
                    rows.push(std::mem::replace(&mut row, continuation(prefixed)));
                    used = 0;
                }
                if offset == self.cursor {
                    cursor = (rows.len(), lead_width + used);
                }
                row.push(shown);
                used += ch_width;
                offset += ch.len_utf8();
            }
            if offset == self.cursor {
                if used >= inner {
                    rows.push(std::mem::replace(&mut row, continuation(prefixed)));
                    used = 0;
                }
                cursor = (rows.len(), lead_width + used);
            }
            rows.push(row);
            start = offset + 1;
        }
        let limit = max_rows.clamp(1, MAX_ROWS);
        let first = cursor.0.saturating_sub(limit - 1);
        let shown = rows
            .into_iter()
            .skip(first)
            .take(limit)
            .map(|text| Row::from_sanitized(text, RowStyle::Plain))
            .collect();
        (shown, (cursor.0 - first, cursor.1))
    }

    /// Rows the input needs at `width` before any cap.
    pub(crate) fn wanted_rows(&self, width: u16) -> usize {
        self.layout(width, MAX_ROWS).0.len()
    }

    fn insert(&mut self, text: &str) -> ComposerAction {
        let clean = clean_input(text);
        if clean.is_empty() {
            return ComposerAction::None;
        }
        self.text.insert_str(self.cursor, &clean);
        self.cursor += clean.len();
        ComposerAction::Edited
    }

    fn submit(&mut self) -> ComposerAction {
        if self.text.trim().is_empty() {
            return ComposerAction::None;
        }
        self.cursor = 0;
        ComposerAction::Submitted(std::mem::take(&mut self.text))
    }

    fn before(&self) -> &str {
        self.text.get(..self.cursor).unwrap_or_default()
    }

    fn after(&self) -> &str {
        self.text.get(self.cursor..).unwrap_or_default()
    }

    fn line_start(&self) -> usize {
        self.before().rfind('\n').map_or(0, |at| at + 1)
    }

    fn move_to(&mut self, to: Option<usize>) -> ComposerAction {
        match to {
            Some(to) if to != self.cursor => {
                self.cursor = to;
                ComposerAction::Edited
            }
            _ => ComposerAction::None,
        }
    }

    /// The offset one logical line up or down at about the same column.
    fn vertical(&self, direction: i8) -> Option<usize> {
        let start = self.line_start();
        let column = display_width(self.text.get(start..self.cursor).unwrap_or_default());
        let target_start = if direction < 0 {
            let previous_end = start.checked_sub(1)?;
            self.text
                .get(..previous_end)
                .and_then(|head| head.rfind('\n'))
                .map_or(0, |at| at + 1)
        } else {
            self.cursor + self.after().find('\n')? + 1
        };
        let line = self.text.get(target_start..).unwrap_or_default();
        let line = line.split('\n').next().unwrap_or_default();
        let mut used = 0;
        let mut offset = target_start;
        for ch in line.chars() {
            let width = ch.width().unwrap_or(0);
            if used + width > column {
                break;
            }
            used += width;
            offset += ch.len_utf8();
        }
        Some(offset)
    }
}

fn continuation(prefixed: bool) -> String {
    if prefixed {
        CONTINUATION.to_owned()
    } else {
        String::new()
    }
}

/// Input text without terminal controls; CR and CRLF become newlines.
fn clean_input(text: &str) -> String {
    sanitize(&text.replace("\r\n", "\n").replace('\r', "\n"))
}
