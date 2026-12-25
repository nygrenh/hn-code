//! One turn in line.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session_runtime::Asker;
use tokio::time::Instant;

use super::{Rank, Reading};

/// A turn, summary or title from its first request until it ends or waits for something else.
#[derive(Debug)]
pub(super) struct Turn {
    pub(super) asker: Asker,
    pub(super) rank: Rank,
    /// Its requests that run.
    pub(super) running: usize,
    /// Until when its slot stays free for its next request.
    pub(super) kept_until: Option<Instant>,
    /// When its running request was sent, and what its time says about the server.
    pub(super) sent: Option<(Instant, Reading)>,
}

impl Turn {
    pub(super) const fn waiting(asker: Asker, rank: Rank) -> Self {
        Self {
            asker,
            rank,
            running: 0,
            kept_until: None,
            sent: None,
        }
    }

    pub(super) fn has_slot(&self) -> bool {
        self.running > 0 || self.kept_until.is_some()
    }

    /// Whether its slot waits for its next request.
    pub(super) fn is_kept(&self) -> bool {
        self.running == 0 && self.kept_until.is_some()
    }
}
