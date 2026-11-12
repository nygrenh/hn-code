//! Terminal modes and the guard that always restores them.
use crate::prelude::*;

use std::io::Write;

/// Bracketed paste on.
const ENTER_SEQUENCE: &str = "\x1b[?2004h";
/// Bracketed paste off, synchronized update ended, attributes reset, cursor
/// shown. No scroll-region reset: it would move the cursor home.
pub(crate) const RESTORE_SEQUENCE: &str = "\x1b[?2004l\x1b[?2026l\x1b[0m\x1b[?25h";

/// Switches the terminal into and out of the modes the inline UI needs.
///
/// Open: tests and other front ends supply their own.
pub trait TerminalModes {
    /// Enters the modes. On error nothing stays switched.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] when a mode cannot be switched.
    fn enter(&mut self) -> Result<(), Error>;

    /// Restores the modes; safe to call more than once.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] when a mode cannot be restored; the remaining
    /// restore steps still run.
    fn restore(&mut self) -> Result<(), Error>;
}

/// Raw mode and bracketed paste on the process's terminal.
#[derive(Debug, Default)]
pub struct CrosstermModes {
    raw: bool,
}

impl CrosstermModes {
    /// Modes not yet entered.
    pub const fn new() -> Self {
        Self { raw: false }
    }
}

impl TerminalModes for CrosstermModes {
    fn enter(&mut self) -> Result<(), Error> {
        crossterm::terminal::enable_raw_mode()
            .map_err(|error| Error::mode("cannot enable raw mode", error))?;
        self.raw = true;
        let mut out = std::io::stdout();
        if let Err(error) = out
            .write_all(ENTER_SEQUENCE.as_bytes())
            .and_then(|()| out.flush())
        {
            let failure = Error::mode("cannot enable bracketed paste", error);
            return match self.restore() {
                Ok(()) => Err(failure),
                Err(restore) => Err(restore),
            };
        }
        Ok(())
    }

    fn restore(&mut self) -> Result<(), Error> {
        let written = write_restore_sequence();
        if self.raw {
            crossterm::terminal::disable_raw_mode()
                .map_err(|error| Error::mode("cannot disable raw mode", error))?;
            self.raw = false;
        }
        written
    }
}

/// Holds terminal modes for its lifetime and restores them on drop, including
/// while unwinding from a panic.
pub struct TerminalGuard<M: TerminalModes> {
    modes: M,
    active: bool,
}

impl<M: TerminalModes> TerminalGuard<M> {
    /// Enters `modes`.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] from [`TerminalModes::enter`]; no guard is created
    /// and nothing stays switched.
    pub fn new(mut modes: M) -> Result<Self, Error> {
        modes.enter()?;
        Ok(Self {
            modes,
            active: true,
        })
    }

    /// The guarded modes.
    pub const fn modes(&self) -> &M {
        &self.modes
    }

    /// Restores now, reporting failure; dropping restores silently instead.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Mode`] from [`TerminalModes::restore`]. The guard is
    /// consumed either way and does not retry on drop.
    pub fn restore(mut self) -> Result<(), Error> {
        self.active = false;
        self.modes.restore()
    }
}

impl<M: TerminalModes> Drop for TerminalGuard<M> {
    fn drop(&mut self) {
        if self.active {
            self.active = false;
            // Drop cannot report; `restore` is the reporting path.
            match self.modes.restore() {
                Ok(()) | Err(_) => {}
            }
        }
    }
}

impl<M: TerminalModes> std::fmt::Debug for TerminalGuard<M> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("TerminalGuard")
            .field("active", &self.active)
            .finish_non_exhaustive()
    }
}

/// Restores the process's terminal without a guard, for a panic hook or a
/// signal path. Safe to call when nothing was entered.
///
/// # Errors
///
/// [`ErrorKind::Mode`] when the restore sequence cannot be written or raw
/// mode cannot be disabled; both steps are attempted.
pub fn restore_terminal() -> Result<(), Error> {
    let written = write_restore_sequence();
    crossterm::terminal::disable_raw_mode()
        .map_err(|error| Error::mode("cannot disable raw mode", error))?;
    written
}

fn write_restore_sequence() -> Result<(), Error> {
    let mut out = std::io::stdout();
    out.write_all(RESTORE_SEQUENCE.as_bytes())
        .and_then(|()| out.flush())
        .map_err(|error| Error::mode("cannot write the terminal restore sequence", error))
}
