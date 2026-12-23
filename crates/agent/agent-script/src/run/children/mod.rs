//! The children one script admitted, and the results that reached it.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use agent::{CancelReason, SubCalls};

use crate::effects::CallKind;

/// Counts admitted children, and cancels them if the run is dropped.
pub(super) struct Children<'a> {
    port: &'a dyn SubCalls,
    admitted: u32,
    admitted_reads: u32,
    delivered: u32,
    delivered_reads: u32,
    closed: bool,
}

impl<'a> Children<'a> {
    pub(super) const fn new(port: &'a dyn SubCalls) -> Self {
        Self {
            port,
            admitted: 0,
            admitted_reads: 0,
            delivered: 0,
            delivered_reads: 0,
            closed: false,
        }
    }

    pub(super) const fn port(&self) -> &'a dyn SubCalls {
        self.port
    }

    pub(super) fn admit(&mut self, kind: CallKind) {
        self.admitted += 1;
        self.admitted_reads += u32::from(kind == CallKind::Read);
    }

    pub(super) fn deliver(&mut self, kind: CallKind) {
        self.delivered += 1;
        self.delivered_reads += u32::from(kind == CallKind::Read);
    }

    pub(super) const fn undelivered(&self) -> u32 {
        self.admitted.saturating_sub(self.delivered)
    }

    pub(super) const fn unconsumed_reads(&self) -> u32 {
        self.admitted_reads.saturating_sub(self.delivered_reads)
    }

    /// Ends a run that never started, leaving the engine's port unused.
    pub(super) const fn abandon(&mut self) {
        self.closed = true;
    }

    /// Closes admission and cancels every open child.
    pub(super) fn cancel(&mut self, reason: CancelReason) {
        self.closed = true;
        self.port.cancel_all(reason);
    }
}

impl Drop for Children<'_> {
    fn drop(&mut self) {
        if !self.closed {
            self.port.cancel_all(CancelReason::ParentAbort);
        }
    }
}
