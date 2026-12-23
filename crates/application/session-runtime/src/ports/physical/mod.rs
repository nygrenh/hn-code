use crate::prelude::*;

use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
};

use agent::{
    OperationEnd, OperationGuard, OperationKind, OperationRecord, OperationRequest,
    OperationSupervisor,
};
use exec::ClosedNotice;
use session::re_exports::ToolCallId;
use tokio::sync::watch;

use crate::{SessionSpool, project_folder::FolderGuard};

/// Session-scoped physical operation ownership retained by the master across actor replacement.
#[derive(Clone, Debug, Default)]
pub struct PhysicalOperations {
    state: Arc<State>,
}

#[derive(Debug, Default)]
struct State {
    calls: Mutex<BTreeMap<ToolCallId, Ownership>>,
    /// Counts closures, so no waiter can consume another's wake-up.
    closures: watch::Sender<u64>,
}

#[derive(Default)]
struct Ownership {
    count: usize,
    unresolved: bool,
    guard: Option<Arc<FolderGuard>>,
    spool: Option<Arc<dyn SessionSpool>>,
}

impl std::fmt::Debug for Ownership {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Ownership")
            .field("count", &self.count)
            .field("unresolved", &self.unresolved)
            .field("folder_held", &self.guard.is_some())
            .field("spool_held", &self.spool.is_some())
            .finish()
    }
}

impl PhysicalOperations {
    /// Returns whether any registered native operation has yet to end.
    pub fn is_active(&self) -> bool {
        self.state
            .calls
            .lock()
            .map_or(true, |calls| !calls.is_empty())
    }

    /// Returns whether this call's physical work may still be using its spool.
    pub fn owns(&self, call: ToolCallId) -> bool {
        self.state
            .calls
            .lock()
            .map_or(true, |calls| calls.contains_key(&call))
    }

    pub(crate) fn has_unresolved(&self) -> bool {
        self.state
            .calls
            .lock()
            .map_or(true, |calls| calls.values().any(|owner| owner.unresolved))
    }

    pub(crate) fn has_other_than(&self, current: Option<ToolCallId>) -> bool {
        self.state.calls.lock().map_or(true, |calls| {
            calls.keys().any(|call| Some(*call) != current)
        })
    }

    /// Releases an unresolved process fence once the process supervisor independently confirms cleanup.
    /// # Errors
    /// Unavailable if active work remains or accounting cannot be accessed; the fence is retained.
    pub fn confirm_closed(&self, call: ToolCallId) -> Result<(), Error> {
        let mut calls = self
            .state
            .calls
            .lock()
            .map_err(|_poisoned| Error::unavailable())?;
        if calls.get(&call).is_some_and(|owner| owner.count != 0) {
            return Err(Error::unavailable());
        }
        calls.remove(&call);
        self.state.closed_one();
        Ok(())
    }

    pub(crate) async fn wait_call(&self, call: ToolCallId) {
        self.wait_until(|| !self.owns(call)).await;
    }

    /// Waits until no operation is registered.
    pub(crate) async fn wait_idle(&self) {
        self.wait_until(|| !self.is_active()).await;
    }

    async fn wait_until(&self, done: impl Fn() -> bool) {
        let mut closures = self.state.closures.subscribe();
        loop {
            closures.borrow_and_update();
            if done() || closures.changed().await.is_err() {
                return;
            }
        }
    }

    /// The closures so far, for [`Self::closed_since`].
    pub(crate) fn closures(&self) -> u64 {
        *self.state.closures.borrow()
    }

    /// Waits for a closure after `seen` was read.
    pub(crate) async fn closed_since(&self, seen: u64) {
        let mut closures = self.state.closures.subscribe();
        let _closed = closures.wait_for(|count| *count != seen).await;
    }
}

impl State {
    fn closed_one(&self) {
        self.closures
            .send_modify(|count| *count = count.wrapping_add(1));
    }
}

impl PhysicalOperations {
    pub(crate) fn begin_owned(
        &self,
        request: OperationRequest,
        guard: Option<Arc<FolderGuard>>,
        spool: Option<Arc<dyn SessionSpool>>,
    ) -> Result<OperationGuard, agent::Error> {
        let mut calls = self.state.calls.lock().map_err(|_poisoned| {
            agent::Error::new(
                agent::ErrorKind::Cancelled,
                "physical operation accounting unavailable",
            )
        })?;
        let owner = calls.entry(request.call_id).or_default();
        if owner.unresolved {
            return Err(agent::Error::new(
                agent::ErrorKind::Cancelled,
                "physical cleanup remains unresolved",
            ));
        }
        owner.count = owner.count.checked_add(1).ok_or_else(|| {
            agent::Error::new(
                agent::ErrorKind::Internal,
                "physical operation accounting exhausted",
            )
        })?;
        if owner.guard.is_none() {
            owner.guard = guard;
        }
        if owner.spool.is_none() {
            owner.spool = spool;
        }
        let call = request.call_id;
        let kind = request.kind;
        Ok(OperationGuard::new(
            request,
            Box::new(Record {
                state: Arc::clone(&self.state),
                call,
                kind,
            }),
        ))
    }
}

impl OperationSupervisor for PhysicalOperations {
    fn begin(&self, request: OperationRequest) -> Result<OperationGuard, agent::Error> {
        self.begin_owned(request, None, None)
    }

    /// The notice is refused, and so repeated, while the call's owner is still ending.
    fn closed_notice(&self, call: ToolCallId) -> Option<ClosedNotice> {
        let operations = self.clone();
        Some(Arc::new(move || operations.confirm_closed(call).is_ok()))
    }
}

struct Record {
    state: Arc<State>,
    call: ToolCallId,
    kind: OperationKind,
}

impl OperationRecord for Record {
    fn finished(&mut self, end: OperationEnd) {
        if let Ok(mut calls) = self.state.calls.lock()
            && let Some(owner) = calls.get_mut(&self.call)
        {
            owner.count -= 1;
            // Only a completed process owner attests that its descendants are gone.
            owner.unresolved |=
                self.kind == OperationKind::Process && end != OperationEnd::Completed;
            if owner.count == 0 && !owner.unresolved {
                calls.remove(&self.call);
            }
        }
        self.state.closed_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    fn request(call_id: ToolCallId, kind: OperationKind) -> OperationRequest {
        OperationRequest {
            call_id,
            kind,
            task: "test",
            cancellation: runtime_base::CancellationToken::new(),
            deadline: Instant::now() + Duration::from_secs(5),
        }
    }

    #[tokio::test]
    async fn operation_ownership_outlives_the_actor_and_process_drop_fences_until_confirmed() {
        let operations = PhysicalOperations::default();
        let replacement = operations.clone();
        let process = ToolCallId::from_bytes([1; 16]);
        let worker = ToolCallId::from_bytes([2; 16]);
        let process_guard = operations
            .begin(request(process, OperationKind::Process))
            .expect("process");
        let worker_guard = operations
            .begin(request(worker, OperationKind::Blocking))
            .expect("worker");
        drop(operations);
        assert!(replacement.confirm_closed(worker).is_err());
        worker_guard.finish(OperationEnd::Completed);
        assert!(!replacement.owns(worker));
        drop(process_guard);
        assert!(replacement.is_active());
        assert!(replacement.owns(process));
        replacement
            .confirm_closed(process)
            .expect("physical closure confirmed");
        assert!(!replacement.is_active());
    }

    #[test]
    fn a_failed_process_stays_fenced_until_its_notice_is_accepted() {
        let operations = PhysicalOperations::default();
        let call = ToolCallId::from_bytes([4; 16]);
        let guard = operations
            .begin(request(call, OperationKind::Process))
            .expect("process");
        let closed = operations.closed_notice(call).expect("notice");
        assert!(!closed(), "its owner is still ending");
        guard.finish(OperationEnd::Failed);
        assert!(operations.has_unresolved());
        assert!(closed());
        assert!(!operations.is_active());
    }

    #[tokio::test]
    async fn one_closure_wakes_the_call_waiter_and_the_scheduler() {
        let operations = PhysicalOperations::default();
        let call = ToolCallId::from_bytes([3; 16]);
        let guard = operations
            .begin(request(call, OperationKind::Blocking))
            .expect("operation");
        let seen = operations.closures();
        let waits = async {
            tokio::join!(
                operations.wait_call(call),
                operations.wait_idle(),
                operations.closed_since(seen),
                async { guard.finish(OperationEnd::Completed) },
            )
        };
        tokio::time::timeout(Duration::from_secs(5), waits)
            .await
            .expect("every waiter woke");
        // A closure before the wait began is seen too.
        operations.closed_since(seen).await;
    }
}
