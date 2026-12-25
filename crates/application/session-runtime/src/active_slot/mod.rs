//! `session-active`: one permit per session, shared by everything that works in it.
use crate::prelude::*;

use std::{
    fmt,
    sync::{Arc, Mutex, PoisonError, Weak},
};

use session::re_exports::SessionId;
use tokio::sync::Notify;

use crate::{Asker, MasterResources, ResourcePermit, WorkOrigin};

/// A share of the session's `session-active` permit; the last one dropped releases it.
#[derive(Clone, Debug)]
pub(crate) struct ActiveGuard(
    #[expect(dead_code, reason = "held for its drop")] Arc<ResourcePermit>,
);

/// Hands out shares of the session's one permit.
#[derive(Clone)]
pub(crate) struct ActiveSlot {
    resources: Arc<dyn MasterResources>,
    session: SessionId,
    permit: Arc<SharedPermit>,
}

#[derive(Default)]
struct SharedPermit {
    held: Mutex<Weak<ResourcePermit>>,
    /// Wakes the others of the session that wait, so they share the new permit.
    granted: Notify,
}

impl SharedPermit {
    fn held(&self) -> Option<ActiveGuard> {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        held.upgrade().map(ActiveGuard)
    }

    /// Returns a share of `permit`, or of the one the session got meanwhile.
    fn hold(&self, permit: ResourcePermit) -> ActiveGuard {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let shared = held.upgrade().unwrap_or_else(|| Arc::new(permit));
        *held = Arc::downgrade(&shared);
        drop(held);
        self.granted.notify_waiters();
        ActiveGuard(shared)
    }
}

impl ActiveSlot {
    pub(crate) fn new(resources: Arc<dyn MasterResources>, session: SessionId) -> Self {
        Self {
            resources,
            session,
            permit: Arc::default(),
        }
    }

    /// Shares the permit if the session holds it, else waits in line for one. Each waits with
    /// its own `origin`, so a person's message never waits behind the title of its session. Has
    /// no deadline; dropping the future leaves the line.
    ///
    /// # Errors
    ///
    /// `Port` when the master grants none any more. Nothing is held then.
    pub(crate) async fn share(&self, origin: WorkOrigin) -> Result<ActiveGuard, Error> {
        if let Some(share) = self.permit.held() {
            return Ok(share);
        }
        let asker = Asker::of_session(self.session, origin);
        let mut own = self.resources.work_permit(asker);
        loop {
            // Listens before it looks, so no permit in between is missed.
            let mut granted = std::pin::pin!(self.permit.granted.notified());
            granted.as_mut().enable();
            if let Some(share) = self.permit.held() {
                return Ok(share);
            }
            tokio::select! {
                permit = &mut own => return Ok(self.permit.hold(permit?)),
                () = granted => {}
            }
        }
    }
}

impl fmt::Debug for ActiveSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ActiveSlot").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
