//! Every session's physical operations, shared with the composed script tool.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::HashMap,
    fmt,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

use agent::OperationSupervisor;
use id_base::SessionId;
use session_runtime::PhysicalOperations;

/// The physical operations of each session with an actor or unfinished physical work.
///
/// Clones share one index. The supervisor adds a session before it opens its actor and
/// keeps it across actor restarts until no operation is left. Use one index per runtime.
#[derive(Clone, Default)]
pub struct OperationIndex(Arc<Mutex<HashMap<SessionId, PhysicalOperations>>>);

impl OperationIndex {
    /// Returns the operation supervisor of `session`, or `None` when it is closed.
    pub fn supervisor(&self, session: SessionId) -> Option<Arc<dyn OperationSupervisor>> {
        let operations = self.lock().get(&session).cloned()?;
        Some(Arc::new(operations))
    }

    pub(crate) fn open(&self, session: SessionId) -> PhysicalOperations {
        self.lock().entry(session).or_default().clone()
    }

    pub(crate) fn is_active(&self, session: SessionId) -> bool {
        self.lock()
            .get(&session)
            .is_some_and(PhysicalOperations::is_active)
    }

    pub(crate) fn any_active(&self) -> bool {
        self.lock().values().any(PhysicalOperations::is_active)
    }

    /// Drops the sessions that `keep` rejects and that have no operation left.
    pub(crate) fn sweep(&self, keep: impl Fn(&SessionId) -> bool) {
        self.lock()
            .retain(|session, operations| keep(session) || operations.is_active());
    }

    /// Each change is one map operation, so a poisoned map is still consistent.
    fn lock(&self) -> MutexGuard<'_, HashMap<SessionId, PhysicalOperations>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl fmt::Debug for OperationIndex {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OperationIndex")
            .field("sessions", &self.lock().len())
            .finish()
    }
}

const _: () = {
    const fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<OperationIndex>();
};

#[cfg(test)]
mod tests {
    use super::*;
    use agent::{OperationEnd, OperationKind, OperationRequest};
    use std::time::{Duration, Instant};

    #[test]
    fn a_session_stays_indexed_until_its_last_operation_ended() {
        let index = OperationIndex::default();
        let session = SessionId::from_bytes([7; 16]);
        assert!(index.supervisor(session).is_none());
        let _operations = index.open(session);
        let supervisor = index.clone().supervisor(session).expect("open session");
        let guard = supervisor
            .begin(OperationRequest {
                call_id: agent::re_exports::ToolCallId::from_bytes([1; 16]),
                kind: OperationKind::Process,
                task: "test",
                cancellation: runtime_base::CancellationToken::new(),
                deadline: Instant::now() + Duration::from_secs(5),
            })
            .expect("operation");
        index.sweep(|_session| false);
        assert!(index.is_active(session) && index.any_active());
        guard.finish(OperationEnd::Completed);
        assert!(!index.any_active());
        index.sweep(|_session| false);
        assert!(index.supervisor(session).is_none());
    }
}
