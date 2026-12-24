use crate::prelude::*;

use std::sync::Arc;

use agent::{
    OperationEnd, OperationGuard, OperationLedger, OperationRecord, OperationRequest,
    OperationSupervisor,
};

use exec::ClosedNotice;
use session::re_exports::ToolCallId;

use crate::{PhysicalOperations, SessionSpool, project_folder::FolderGuard};

use super::{ActorTurnPort, tool::ToolSlot};

struct PhysicalOwner {
    ledger: Option<OperationGuard>,
    physical: Option<OperationGuard>,
}

impl OperationRecord for PhysicalOwner {
    fn finished(&mut self, end: OperationEnd) {
        if let Some(ledger) = self.ledger.take() {
            ledger.finish(end);
        }
        if let Some(physical) = self.physical.take() {
            physical.finish(end);
        }
    }
}

/// Where one call's physical work is registered, and what the call holds until it ends.
#[derive(Clone)]
pub(super) struct CallOperations {
    ledger: OperationLedger,
    physical: PhysicalOperations,
    guard: Option<Arc<FolderGuard>>,
    spool: Option<Arc<dyn SessionSpool>>,
}

impl CallOperations {
    pub(super) fn of(slot: &ToolSlot, physical: &PhysicalOperations) -> Self {
        Self {
            ledger: slot.operations.clone(),
            physical: physical.clone(),
            guard: slot.guard.clone(),
            spool: slot.spool.clone(),
        }
    }
}

impl OperationSupervisor for CallOperations {
    fn begin(&self, request: OperationRequest) -> Result<OperationGuard, agent::Error> {
        let ledger = self.ledger.begin(request.clone())?;
        let physical =
            self.physical
                .begin_owned(request.clone(), self.guard.clone(), self.spool.clone())?;
        Ok(OperationGuard::new(
            request,
            Box::new(PhysicalOwner {
                ledger: Some(ledger),
                physical: Some(physical),
            }),
        ))
    }

    fn closed_notice(&self, call: ToolCallId) -> Option<ClosedNotice> {
        self.physical.closed_notice(call)
    }
}

impl OperationSupervisor for ActorTurnPort {
    fn begin(&self, request: OperationRequest) -> Result<OperationGuard, agent::Error> {
        let slots = self.slot();
        let slot = slots
            .get(&request.call_id)
            .filter(|slot| slot.started && slot.spool.is_some())
            .ok_or_else(|| {
                agent::Error::new(
                    agent::ErrorKind::Cancelled,
                    "tool call is no longer admitted",
                )
            })?;
        CallOperations::of(slot, &self.operations).begin(request)
    }

    fn closed_notice(&self, call: ToolCallId) -> Option<ClosedNotice> {
        self.operations.closed_notice(call)
    }
}
