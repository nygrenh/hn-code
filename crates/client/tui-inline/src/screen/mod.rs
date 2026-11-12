//! Escape-sequence painting of history rows and the live region.
//!
//! The painter only moves the cursor relative to where it left it, so it needs
//! no cursor-position query and no scroll region. History rows are written from
//! the live region's top and scroll older rows into native scrollback; the live
//! region is then redrawn below them. Each paint is one synchronized update.
use crate::prelude::*;

use crate::live::LiveFrame;

const BEGIN_SYNC: &str = "\x1b[?2026h";
const END_SYNC: &str = "\x1b[?2026l";
const HIDE_CURSOR: &str = "\x1b[?25l";
const SHOW_CURSOR: &str = "\x1b[?25h";
const CLEAR_DOWN: &str = "\x1b[J";
const CLEAR_ALL: &str = "\x1b[H\x1b[2J\x1b[3J";
const RESET: &str = "\x1b[0m";

/// Where the last paint left things.
#[derive(Clone, Debug)]
pub(crate) struct Screen {
    size: TermSize,
    /// Rows from the live region's top down to the cursor.
    cursor_row: usize,
    last: Option<LiveFrame>,
}

impl Screen {
    pub(crate) const fn new(size: TermSize) -> Self {
        Self {
            size,
            cursor_row: 0,
            last: None,
        }
    }

    pub(crate) const fn size(&self) -> TermSize {
        self.size
    }

    /// Adopts a new size; the next paint redraws the live region in place.
    pub(crate) fn resize(&mut self, size: TermSize) {
        self.size = size;
        self.cursor_row = self.cursor_row.min(usize::from(size.rows()) - 1);
        self.last = None;
    }

    /// Forgets the drawn frame so the next paint redraws it.
    pub(crate) fn invalidate(&mut self) {
        self.last = None;
    }

    /// Bytes for one paint, or `None` when nothing changed.
    pub(crate) fn paint(
        &mut self,
        clear: bool,
        history: &[Row],
        frame: &LiveFrame,
    ) -> Option<String> {
        if !clear && history.is_empty() && self.last.as_ref() == Some(frame) {
            return None;
        }
        let mut out = String::new();
        out.push_str(BEGIN_SYNC);
        out.push_str(HIDE_CURSOR);
        if clear {
            out.push_str(CLEAR_ALL);
        } else {
            self.to_top(&mut out);
        }
        out.push_str(CLEAR_DOWN);
        for row in history {
            push_row(&mut out, row);
            out.push_str("\r\n");
        }
        let rows = frame.rows();
        for (index, row) in rows.iter().enumerate() {
            if index > 0 {
                out.push_str("\r\n");
            }
            push_row(&mut out, row);
        }
        let bottom = rows.len().saturating_sub(1);
        match frame.cursor() {
            Some((row, column)) => {
                let row = row.min(bottom);
                move_up(&mut out, bottom - row);
                out.push('\r');
                if column > 0 {
                    out.push_str(&format!("\x1b[{column}C"));
                }
                out.push_str(SHOW_CURSOR);
                self.cursor_row = row;
            }
            None => self.cursor_row = bottom,
        }
        out.push_str(END_SYNC);
        self.last = Some(frame.clone());
        Some(out)
    }

    /// Bytes that erase the live region and leave the cursor at its top.
    pub(crate) fn erase(&mut self) -> String {
        let mut out = String::new();
        self.to_top(&mut out);
        out.push_str(CLEAR_DOWN);
        out.push_str(SHOW_CURSOR);
        self.cursor_row = 0;
        self.last = None;
        out
    }

    fn to_top(&self, out: &mut String) {
        out.push('\r');
        move_up(out, self.cursor_row);
    }
}

fn move_up(out: &mut String, rows: usize) {
    if rows > 0 {
        out.push_str(&format!("\x1b[{rows}A"));
    }
}

fn push_row(out: &mut String, row: &Row) {
    let sgr = row.style().sgr();
    out.push_str(sgr);
    out.push_str(row.text());
    if !sgr.is_empty() {
        out.push_str(RESET);
    }
}
