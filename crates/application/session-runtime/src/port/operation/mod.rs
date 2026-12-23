use crate::prelude::*;

use agent::{OperationEnd, OperationGuard, OperationRecord, OperationRequest, OperationSupervisor};

use exec::ClosedNotice;
use session::re_exports::ToolCallId;

use super::ActorTurnPort;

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
        let ledger = slot.operations.begin(request.clone())?;
        let physical =
            self.operations
                .begin_owned(request.clone(), slot.guard.clone(), slot.spool.clone())?;
        Ok(OperationGuard::new(
            request,
            Box::new(PhysicalOwner {
                ledger: Some(ledger),
                physical: Some(physical),
            }),
        ))
    }

    fn closed_notice(&self, call: ToolCallId) -> Option<ClosedNotice> {
        self.operations.closed_notice(call)
    }
}
