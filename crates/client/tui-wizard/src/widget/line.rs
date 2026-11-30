//! Single-line text editing with a character cursor.
use crate::prelude::*;

use unicode_width::UnicodeWidthChar;
use zeroize::Zeroize;

/// Text plus a cursor counted in characters.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct LineEditor {
    text: String,
    cursor: usize,
}

impl LineEditor {
    pub(crate) const fn new_empty() -> Self {
        Self {
            text: String::new(),
            cursor: 0,
        }
    }

    pub(crate) fn with_text(text: &str) -> Self {
        let mut editor = Self::default();
        editor.paste(text);
        editor
    }

    pub(crate) fn text(&self) -> &str {
        &self.text
    }

    pub(crate) fn len(&self) -> usize {
        self.text.chars().count()
    }

    pub(crate) const fn cursor(&self) -> usize {
        self.cursor
    }

    /// Wipes the text from memory.
    pub(crate) fn wipe(&mut self) {
        self.text.zeroize();
        self.cursor = 0;
    }

    fn byte(&self, chars: usize) -> usize {
        self.text
            .char_indices()
            .nth(chars)
            .map_or(self.text.len(), |(index, _)| index)
    }

    /// Inserts pasted text at the cursor, dropping control characters.
    pub(crate) fn paste(&mut self, text: &str) {
        for c in text.chars().filter(|c| !c.is_control()) {
            self.text.insert(self.byte(self.cursor), c);
            self.cursor += 1;
        }
    }

    /// Applies an editing key; false when the key is not an editing key.
    pub(crate) fn key(&mut self, key: Key) -> bool {
        match key {
            Key::Char(c) => self.paste(c.encode_utf8(&mut [0; 4])),
            Key::Backspace if self.cursor > 0 => {
                self.cursor -= 1;
                self.text.remove(self.byte(self.cursor));
            }
            Key::Delete if self.cursor < self.len() => {
                self.text.remove(self.byte(self.cursor));
            }
            Key::Left | Key::Ctrl('b') => self.cursor = self.cursor.saturating_sub(1),
            Key::Right | Key::Ctrl('f') => self.cursor = (self.cursor + 1).min(self.len()),
            Key::Home | Key::Ctrl('a') => self.cursor = 0,
            Key::End | Key::Ctrl('e') => self.cursor = self.len(),
            Key::Ctrl('u') => {
                self.text.zeroize();
                self.cursor = 0;
            }
            Key::Backspace | Key::Delete => {}
            _ => return false,
        }
        true
    }

    /// The part of `shown` (the text or its mask) that fits `width` columns
    /// with the cursor in view, and the cursor's column within it.
    pub(crate) fn window(shown: &[char], cursor: usize, width: usize) -> (String, usize) {
        let cell = |c: &char| c.width().unwrap_or(0);
        let mut start = 0;
        while start < cursor {
            let used: usize = shown
                .iter()
                .skip(start)
                .take(cursor - start)
                .map(cell)
                .sum();
            if used < width {
                break;
            }
            start += 1;
        }
        let mut column = 0;
        let mut out = String::new();
        let mut cursor_column = None;
        for (index, c) in shown.iter().enumerate().skip(start) {
            if index == cursor {
                cursor_column = Some(column);
            }
            if column + cell(c) > width {
                break;
            }
            column += cell(c);
            out.push(*c);
        }
        (out, cursor_column.unwrap_or(column))
    }
}
