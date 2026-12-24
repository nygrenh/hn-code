//! The archive gate (S3-3 §8.2): checked and closed in one loop step, kept in memory.
use crate::prelude::*;

use super::SessionActor;

impl SessionActor {
    /// Closes the work gate when nothing is queued, running or waiting for approval.
    pub(super) fn archive(&mut self) -> Result<(), Error> {
        if self.archived {
            return Ok(());
        }
        let pending_approval = self
            .session
            .state()
            .running()
            .is_some_and(|running| running.pending_approval().is_some());
        let busy = self.session.queue().items().next().is_some()
            || self.turn.is_some()
            || self.summary.is_some()
            || self.job.is_some()
            || self.background.is_some()
            || self.admission.is_some()
            || pending_approval;
        if busy {
            let status = self
                .session
                .summary()
                .map(|summary| summary.status)
                .ok_or_else(|| session_runtime_err!(Internal, "an open session has a summary"))?;
            return Err(session_runtime_err!(
                SessionBusy { status },
                "the session has queued or running work"
            ));
        }
        self.archived = true;
        Ok(())
    }

    /// Reopens the work gate.
    pub(super) fn unarchive(&mut self) {
        self.archived = false;
    }
}
