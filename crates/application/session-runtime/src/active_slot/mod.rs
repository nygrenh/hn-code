//! `session-active`: one permit per session, shared by everything that works in it.
use crate::prelude::*;

use std::{
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError, Weak},
};

use work_queue::ResourceRequest;

use crate::{MasterResources, ResourcePermit};

/// A share of the session's `session-active` permit; the last one dropped releases it.
#[derive(Clone, Debug)]
pub(crate) struct ActiveGuard(
    #[expect(dead_code, reason = "held for its drop")] Arc<ResourcePermit>,
);

/// Hands out shares of the session's one permit.
#[derive(Clone)]
pub(crate) struct ActiveSlot {
    resources: Arc<dyn MasterResources>,
    /// Locked while the permit is waited for, so a session stands in line only once.
    held: Arc<tokio::sync::Mutex<Weak<ResourcePermit>>>,
}

impl ActiveSlot {
    pub(crate) fn new(resources: Arc<dyn MasterResources>) -> Self {
        Self {
            resources,
            held: Arc::default(),
        }
    }

    /// Shares the permit if the session holds it, else waits in line for one. Has no
    /// deadline; dropping the future leaves the line.
    ///
    /// # Errors
    ///
    /// `Port` when the master grants none any more. Nothing is held then.
    pub(crate) async fn share(&self) -> Result<ActiveGuard, Error> {
        let mut held = self.held.lock().await;
        if let Some(permit) = held.upgrade() {
            return Ok(ActiveGuard(permit));
        }
        let request = ResourceRequest::session_active();
        let permit = Arc::new(self.resources.acquire(request).await?);
        *held = Arc::downgrade(&permit);
        Ok(ActiveGuard(permit))
    }
}

impl fmt::Debug for ActiveSlot {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("ActiveSlot").finish_non_exhaustive()
    }
}

/// The running turn's share, which it gives back while it is parked.
#[derive(Debug)]
pub(crate) struct TurnActive {
    slot: ActiveSlot,
    share: Mutex<Option<ActiveGuard>>,
}

impl TurnActive {
    pub(crate) fn new(slot: ActiveSlot, share: ActiveGuard) -> Self {
        Self {
            slot,
            share: Mutex::new(Some(share)),
        }
    }

    fn held(&self) -> MutexGuard<'_, Option<ActiveGuard>> {
        self.share.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn give_back(&self) {
        *self.held() = None;
    }

    /// As [`ActiveSlot::share`]; returns at once while the turn holds its share.
    pub(crate) async fn take(&self) -> Result<(), Error> {
        if self.held().is_some() {
            return Ok(());
        }
        let share = self.slot.share().await?;
        *self.held() = Some(share);
        Ok(())
    }
}
