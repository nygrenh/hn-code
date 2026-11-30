//! Painting frames and owning the terminal modes.
use crate::prelude::*;

use crate::{Frame, Wizard, render};
use std::io::Write;
use unicode_width::UnicodeWidthChar;

/// Alternate screen on, bracketed paste on.
const ENTER: &str = "\x1b[?1049h\x1b[?2004h";
/// Attributes reset, cursor shown, bracketed paste off, alternate screen off.
const RESTORE: &str = "\x1b[0m\x1b[?25h\x1b[?2004l\x1b[?1049l";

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
}

/// Where frames are written; open so tests can drive an emulator.
pub trait Backend {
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
    /// [`ErrorKind::Io`] when writing fails; part of the bytes may have arrived.
    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), Error>;
}

/// The process's standard output.
#[derive(Debug, Default)]
pub struct StdoutBackend;

impl Backend for StdoutBackend {
    fn size(&self) -> Result<TermSize, Error> {
        crossterm::terminal::size()
            .map(|(cols, rows)| TermSize::new(cols, rows))
            .map_err(|error| Error::io("cannot read the terminal size", error))
    }

    fn write_frame(&mut self, bytes: &[u8]) -> Result<(), Error> {
        let mut out = std::io::stdout().lock();
        out.write_all(bytes)
            .and_then(|()| out.flush())
            .map_err(|error| Error::io("cannot write to the terminal", error))
    }
}

/// Encodes `frame` as a full repaint of a `size` terminal: every row is
/// rewritten and cut to the width, so stale content never survives a resize.
pub fn paint(frame: &Frame, size: TermSize) -> Vec<u8> {
    let cols = usize::from(size.cols());
    let mut out = String::from("\x1b[?25l");
    for row in 0..usize::from(size.rows()) {
        out.push_str(&format!("\x1b[{};1H", row + 1));
        if let Some(line) = frame.lines().get(row) {
            let mut used = 0;
            for span in line.spans() {
                let mut text = String::new();
                for c in span.text().chars() {
                    let cell = c.width().unwrap_or(0);
                    if used + cell > cols {
                        break;
                    }
                    used += cell;
                    text.push(c);
                }
                match span.style().sgr() {
                    "" => out.push_str(&text),
                    sgr => out.push_str(&format!("\x1b[{sgr}m{text}\x1b[0m")),
                }
            }
        }
        out.push_str("\x1b[K");
    }
    if let Some((col, row)) = frame.cursor() {
        out.push_str(&format!("\x1b[{};{}H\x1b[?25h", row + 1, col + 1));
    }
    out.into_bytes()
}

/// Draws wizards through a [`Backend`].
#[derive(Debug)]
pub struct Terminal<B: Backend> {
    backend: B,
}

impl<B: Backend> Terminal<B> {
    /// A terminal over `backend`.
    pub const fn new(backend: B) -> Self {
        Self { backend }
    }

    /// The backend.
    pub const fn backend(&self) -> &B {
        &self.backend
    }

    /// Renders `wizard` at the backend's current size, so a resize needs only a redraw.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Io`] when the size cannot be read or the write fails.
    pub fn draw(&mut self, wizard: &Wizard) -> Result<(), Error> {
        let size = self.backend.size()?;
        let bytes = paint(&render(wizard, size), size);
        self.backend.write_frame(&bytes)
    }
}

/// Raw mode, alternate screen and bracketed paste for the guard's lifetime.
///
/// Dropping restores the terminal, including while unwinding from a panic or
/// returning an error.
#[derive(Debug)]
pub struct TerminalGuard {
    active: bool,
}

impl TerminalGuard {
    /// Enters the modes.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] when a mode cannot be set; nothing stays switched.
    pub fn enter() -> Result<Self, Error> {
        crossterm::terminal::enable_raw_mode()
            .map_err(|error| Error::mode("cannot enable raw mode", error))?;
        let guard = Self { active: true };
        let mut out = std::io::stdout();
        out.write_all(ENTER.as_bytes())
            .and_then(|()| out.flush())
            .map_err(|error| Error::mode("cannot switch to the alternate screen", error))?;
        Ok(guard)
    }

    /// Restores now and reports failure; dropping restores silently instead.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] when the restore sequence or raw mode fails; both are attempted.
    pub fn restore(mut self) -> Result<(), Error> {
        self.active = false;
        restore_modes()
    }
}

impl Drop for TerminalGuard {
    fn drop(&mut self) {
        if self.active {
            // Drop cannot report; `restore` is the reporting path.
            match restore_modes() {
                Ok(()) | Err(_) => {}
            }
        }
    }
}

fn restore_modes() -> Result<(), Error> {
    let mut out = std::io::stdout();
    let written = out
        .write_all(RESTORE.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| Error::mode("cannot restore the terminal screen", error));
    let raw = crossterm::terminal::disable_raw_mode()
        .map_err(|error| Error::mode("cannot disable raw mode", error));
    written.and(raw)
}
