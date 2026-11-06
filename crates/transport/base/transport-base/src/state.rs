#![allow(
    unused_imports,
    reason = "convention prelude import; this file needs none"
)]
use crate::prelude::*;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

/// Why a connection reached its terminal state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CloseCause {
    /// The peer closed or the stream ended cleanly.
    PeerClosed,
    /// This side completed a local close.
    LocalClosed,
    /// An I/O error, protocol violation, oversize message, or a timed-out or
    /// interrupted write.
    Failed,
}

const OPEN: u8 = 0;

impl CloseCause {
    const fn code(self) -> u8 {
        match self {
            Self::PeerClosed => 1,
            Self::LocalClosed => 2,
            Self::Failed => 3,
        }
    }

    const fn from_code(code: u8) -> Option<Self> {
        match code {
            1 => Some(Self::PeerClosed),
            2 => Some(Self::LocalClosed),
            3 => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Terminal state shared by both halves of one connection.
///
/// The first recorded cause wins; later calls do not change it.
#[derive(Clone, Debug, Default)]
pub struct ConnectionState(Arc<AtomicU8>);

impl ConnectionState {
    /// Creates an open state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the terminal cause, or `None` while the connection is open.
    pub fn cause(&self) -> Option<CloseCause> {
        CloseCause::from_code(self.0.load(Ordering::Acquire))
    }

    /// Returns whether the connection is terminal.
    pub fn is_closed(&self) -> bool {
        self.cause().is_some()
    }

    /// Records `cause` unless a cause is already recorded.
    pub fn close(&self, cause: CloseCause) {
        // Err means a cause is already recorded; the first one wins.
        let _already_closed =
            self.0
                .compare_exchange(OPEN, cause.code(), Ordering::AcqRel, Ordering::Acquire);
    }
}

/// Records [`CloseCause::Failed`] on drop unless completed.
///
/// Guards write paths, where an interrupted write may leave a partial frame.
#[derive(Debug)]
pub struct TerminalGuard<'a> {
    state: &'a ConnectionState,
    completed: bool,
}

impl<'a> TerminalGuard<'a> {
    /// Arms a guard over `state`.
    pub fn new(state: &'a ConnectionState) -> Self {
        Self {
            state,
            completed: false,
        }
    }

    /// Disarms the guard after the operation succeeded.
    pub fn complete(mut self) {
        self.completed = true;
    }
}

impl Drop for TerminalGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.state.close(CloseCause::Failed);
        }
    }
}
