//! Leaves out what a context read could not fit.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::{ContextRead, ContextView};

/// What a request is assembled from, after turns over the limit were left out.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrimmedView {
    /// The root and the newest turns.
    pub view: ContextView,
    /// Whether older turns were left out.
    pub trimmed: bool,
}

impl From<ContextRead> for TrimmedView {
    /// Keeps the newest turns of a read that does not fit.
    fn from(read: ContextRead) -> Self {
        match read {
            ContextRead::Fits(view) => Self {
                view,
                trimmed: false,
            },
            ContextRead::DoesNotFit { newest, .. } => Self {
                view: newest,
                trimmed: true,
            },
        }
    }
}

impl TrimmedView {
    /// Leaves out the `count` oldest turns.
    pub(crate) fn drop_oldest(&mut self, count: usize) {
        self.view.turns.drain(..count.min(self.view.turns.len()));
        self.trimmed |= count > 0;
    }
}
