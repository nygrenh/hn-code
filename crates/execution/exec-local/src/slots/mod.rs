//! The `process` resource: a FIFO-fair counted slot pool.
use crate::prelude::*;

use std::{fmt, sync::Arc};

use tokio::sync::{OwnedSemaphorePermit, Semaphore};

/// Counted, FIFO-fair process slots shared by clones.
#[derive(Clone)]
pub struct ProcessSlots {
    semaphore: Arc<Semaphore>,
    capacity: usize,
}

impl ProcessSlots {
    /// Creates `capacity` slots.
    ///
    /// # Errors
    /// [`ErrorKind::InvalidConfiguration`] for zero or more than the semaphore maximum.
    ///
    /// # Panics
    /// Never.
    pub fn new(capacity: usize) -> Result<Self, Error> {
        if capacity == 0 || capacity > Semaphore::MAX_PERMITS {
            return Err(exec_local_err!(
                InvalidConfiguration,
                "process slot count is invalid"
            ));
        }
        Ok(Self {
            semaphore: Arc::new(Semaphore::new(capacity)),
            capacity,
        })
    }

    /// Returns the configured slot count.
    pub const fn capacity(&self) -> usize {
        self.capacity
    }

    /// Returns the slots free right now.
    pub fn available(&self) -> usize {
        self.semaphore.available_permits()
    }

    /// Waits FIFO for a slot. No deadline of its own: the caller selects against one.
    /// Dropping the future gives up the place in line and holds nothing.
    #[cfg_attr(not(unix), expect(dead_code, reason = "commands run on unix only"))]
    pub(crate) async fn acquire(&self) -> Result<ProcessPermit, Error> {
        let permit = Arc::clone(&self.semaphore)
            .acquire_owned()
            .await
            .map_err(|error| exec_local_err!(Internal, "process slots are closed", error))?;
        Ok(ProcessPermit(permit))
    }
}

impl fmt::Debug for ProcessSlots {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ProcessSlots")
            .field("capacity", &self.capacity)
            .field("available", &self.available())
            .finish()
    }
}

/// One held process slot; dropping it frees the slot.
pub struct ProcessPermit(OwnedSemaphorePermit);

impl fmt::Debug for ProcessPermit {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("ProcessPermit")
            .field(&self.0.num_permits())
            .finish()
    }
}
