//! How many helpers work, and how many exist at all.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    sync::{Arc, Mutex, PoisonError, Weak},
    time::Duration,
};

use agent::{Hold, ToolOutcome, ToolStatus, re_exports::BoxFuture};
use runtime_base::CancellationToken;
use tokio::{
    sync::{OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

/// How many helpers work at once in one master.
const WORKING: usize = 2;
/// How many helpers may exist, most of them parked. Each costs a process and its pipes.
const OPEN: usize = 64;

/// Why a script did not start; nothing of it ran.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Refused {
    /// The script was cancelled while it waited in line.
    Cancelled,
    /// Every helper worked for this whole time.
    Busy(Duration),
    /// This many scripts already run, wait in line or wait for an answer.
    TooManyOpen(usize),
}

impl Refused {
    pub(super) fn outcome(self) -> ToolOutcome {
        let text = match self {
            Self::Cancelled => return ToolOutcome::new(ToolStatus::Cancelled, ""),
            Self::Busy(wait) => format!(
                "all script helpers were busy for {} seconds; no call ran, try again",
                wait.as_secs()
            ),
            Self::TooManyOpen(open) => format!(
                "{open} scripts are already open, most of them waiting for an answer from the \
                 user; no call ran. Another script can start once some of them are answered or \
                 stopped"
            ),
        };
        let message = text.clone();
        ToolOutcome::new(ToolStatus::Error { message }, text)
    }
}

/// The helper slots of one master, shared by all sessions.
#[derive(Clone, Debug)]
pub(super) struct Helpers {
    working: Arc<Semaphore>,
    open: Arc<Semaphore>,
    max_open: usize,
}

impl Helpers {
    pub(super) fn new() -> Self {
        Self::with_open(OPEN)
    }

    pub(super) fn with_open(max_open: usize) -> Self {
        Self {
            working: Arc::new(Semaphore::new(WORKING)),
            open: Arc::new(Semaphore::new(max_open)),
            max_open,
        }
    }

    pub(super) fn available(&self) -> usize {
        self.working.available_permits()
    }

    /// Waits in line for at most `wait` for a helper that may work.
    pub(super) async fn admit(
        &self,
        wait: Duration,
        cancellation: &CancellationToken,
    ) -> Result<Arc<HelperSlot>, Refused> {
        if cancellation.is_cancelled() {
            return Err(Refused::Cancelled);
        }
        let open = Arc::clone(&self.open)
            .try_acquire_owned()
            .map_err(|_full| Refused::TooManyOpen(self.max_open))?;
        let working = tokio::select! {
            biased;
            () = cancellation.cancelled() => return Err(Refused::Cancelled),
            working = timeout(wait, Arc::clone(&self.working).acquire_owned()) => working,
        };
        let Ok(Ok(working)) = working else {
            return Err(Refused::Busy(wait));
        };
        Ok(Arc::new(HelperSlot {
            line: Arc::clone(&self.working),
            working: Mutex::new(Some(working)),
            _open: open,
        }))
    }
}

/// The slots of one helper process, kept until its process tree is gone.
pub(super) struct HelperSlot {
    line: Arc<Semaphore>,
    /// `None` while the script is parked.
    working: Mutex<Option<OwnedSemaphorePermit>>,
    _open: OwnedSemaphorePermit,
}

impl HelperSlot {
    fn set(&self, permit: Option<OwnedSemaphorePermit>) {
        *self.working.lock().unwrap_or_else(PoisonError::into_inner) = permit;
    }

    fn works(&self) -> bool {
        let working = self.working.lock().unwrap_or_else(PoisonError::into_inner);
        working.is_some()
    }
}

/// The engine's handle on a [`HelperSlot`]; without effect once the helper is gone.
pub(super) struct HelperHold(pub(super) Weak<HelperSlot>);

impl Hold for HelperHold {
    fn give_back(&self) {
        if let Some(slot) = self.0.upgrade() {
            slot.set(None);
        }
    }

    fn take(&self) -> BoxFuture<'_, Result<(), agent::Error>> {
        Box::pin(async move {
            let line = match self.0.upgrade() {
                Some(slot) if !slot.works() => Arc::clone(&slot.line),
                _ => return Ok(()),
            };
            let permit = line.acquire_owned().await.map_err(|closed| {
                agent::Error::new_with_source(
                    agent::ErrorKind::Internal,
                    "no script helper can work any more",
                    Some(Box::new(closed)),
                )
            })?;
            if let Some(slot) = self.0.upgrade() {
                slot.set(Some(permit));
            }
            Ok(())
        })
    }
}
