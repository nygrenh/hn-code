//! The terminal the renderer paints into.
use crate::prelude::*;

use std::io::Write;

/// Terminal size in cells; both sides are at least one.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct TermSize {
    cols: u16,
    rows: u16,
}

impl TermSize {
    /// A size, raising zero sides to one.
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            cols: cols.max(1),
            rows: rows.max(1),
        }
    }

    /// Columns.
    pub const fn cols(self) -> u16 {
        self.cols
    }

    /// Rows.
    pub const fn rows(self) -> u16 {
        self.rows
    }

    /// The tallest live region that never scrolls its own rows off screen.
    pub(crate) fn max_live_rows(self) -> usize {
        usize::from(self.rows.saturating_sub(1).max(1))
    }
}

/// Where the renderer writes; open for tests and alternative outputs.
///
/// The renderer emits ANSI/VT sequences only (no Win32 console calls), queries
/// the size once per [`InlineTerminal::new`](crate::InlineTerminal::new) and is
/// told about later changes by the caller, so a backend never needs to answer
/// a cursor-position query.
pub trait TerminalBackend {
    /// Current size.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the size cannot be read.
    fn size(&self) -> Result<TermSize, Error>;

    /// Writes one complete paint and flushes it.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when writing or flushing fails; part of the bytes may
    /// have reached the terminal.
    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), Error>;
}

/// The process's standard output. Writes block until the terminal accepts them,
/// so call it off async executor workers.
#[derive(Debug)]
pub struct StdoutBackend {
    out: std::io::Stdout,
}

impl StdoutBackend {
    /// Standard output.
    pub fn new() -> Self {
        Self {
            out: std::io::stdout(),
        }
    }
}

impl Default for StdoutBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalBackend for StdoutBackend {
    fn size(&self) -> Result<TermSize, Error> {
        let (cols, rows) = crossterm::terminal::size()
            .map_err(|error| Error::io("cannot read the terminal size", error))?;
        Ok(TermSize::new(cols, rows))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut out = self.out.lock();
        out.write_all(bytes)
            .and_then(|()| out.flush())
            .map_err(|error| Error::io("cannot write to the terminal", error))
    }
}
