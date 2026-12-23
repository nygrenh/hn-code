//! One tool call's resources: its place in the folder queue, guard, spool and operations.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::{
    collections::BTreeMap,
    sync::{Arc, MutexGuard, PoisonError},
};

use agent::re_exports::CommandEnvironment;
use event_records::Effect;
use runtime_base::CancellationToken;
use session::{
    ToolDecision,
    re_exports::{ApprovalId, EffectSet, ToolCallId},
};
use tokio::time::timeout;
use turn_engine::{ApprovalVerdict, TurnFact, TurnPhase};

use crate::{
    SessionSpool,
    project_folder::{FolderGuard, FolderTicket, LockMode},
};

use super::{ActorTurnPort, ChildRequest, port_error};

/// What one open tool call holds; dropped with its committed completion.
#[derive(Default)]
pub(super) struct ToolSlot {
    pub(super) effects: Option<EffectSet>,
    /// The place in the folder queue, taken when the call was allowed.
    pub(super) ticket: Option<FolderTicket>,
    pub(super) started: bool,
    pub(super) guard: Option<Arc<FolderGuard>>,
    pub(super) spool: Option<Arc<dyn SessionSpool>>,
    pub(super) operations: agent::OperationLedger,
}

impl ActorTurnPort {
    // A panic while holding the slot leaves a stale lock or spool that the turn's end drops.
    pub(super) fn slot(&self) -> MutexGuard<'_, BTreeMap<ToolCallId, ToolSlot>> {
        self.tool.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(super) fn approval_calls(&self) -> MutexGuard<'_, BTreeMap<ApprovalId, ToolCallId>> {
        self.approvals
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn has_active_tool_operations(&self) -> bool {
        self.slot().keys().any(|call| self.operations.owns(*call))
    }

    /// Commits `ToolCallRequested`; an allowed call then joins the folder queue, so
    /// conflicting calls run in admission order.
    pub(super) async fn request_tool(&self, fact: TurnFact) -> Result<(), turn_engine::Error> {
        let TurnFact::ToolCallRequested {
            tool_call,
            effects,
            decision,
            ..
        } = &fact
        else {
            return Err(port_error("invalid tool request"));
        };
        let (tool_call, effects) = (*tool_call, *effects);
        let allowed = matches!(
            decision,
            ToolDecision::AutoAllowed | ToolDecision::RuleAllowed(_)
        );
        self.commit_fact(fact).await?;
        self.slot().entry(tool_call).or_default().effects = Some(effects);
        if allowed {
            self.enqueue_folder(tool_call);
        }
        Ok(())
    }

    /// Waits for the verdict; an approved call joins the folder queue only now.
    pub(super) async fn approval_verdict(
        &self,
        approval: ApprovalId,
    ) -> Result<ApprovalVerdict, turn_engine::Error> {
        let verdict = self
            .ask(|reply| ChildRequest::AwaitApproval(approval, reply))
            .await?;
        let call = self.approval_calls().remove(&approval);
        if let Some(call) = call.filter(|_| verdict == ApprovalVerdict::Approved) {
            self.enqueue_folder(call);
        }
        Ok(verdict)
    }

    fn enqueue_folder(&self, tool_call: ToolCallId) {
        if let Some(slot) = self.slot().get_mut(&tool_call)
            && let Some(mode) = slot.effects.and_then(lock_mode)
        {
            slot.ticket = Some(self.folder.enqueue(mode));
        }
    }

    /// Takes the folder for `tool_call` by its effects, then commits `ToolCallStarted`.
    pub(super) async fn start_tool(
        &self,
        tool_call: ToolCallId,
        fact: TurnFact,
        environment: Option<CommandEnvironment>,
        cancel: &CancellationToken,
    ) -> Result<(), turn_engine::Error> {
        let (effects, ticket) = self
            .slot()
            .get_mut(&tool_call)
            .map(|slot| (slot.effects, slot.ticket.take()))
            .unwrap_or_default();
        if self.operations.has_unresolved() {
            return Err(port_error("physical cleanup remains unresolved"));
        }
        let mode = effects.and_then(lock_mode);
        let guard = match mode {
            Some(mode) => {
                let ticket = ticket.unwrap_or_else(|| self.folder.enqueue(mode));
                let wait = self.report_wait(ticket.acquire(), TurnPhase::WaitingForWorkspace);
                Some(tokio::select! {
                    biased;
                    () = cancel.cancelled() => return Err(port_error("child cancelled")),
                    acquired = wait =>
                        acquired.map_err(|_busy| turn_engine::Error::workspace_busy())?,
                })
            }
            None => None,
        };
        if mode == Some(LockMode::Exclusive) {
            self.changes.before_write(cancel).await;
        }
        if cancel.is_cancelled() {
            return Err(port_error("child cancelled before start"));
        }
        // Every wait is over; the executor asks once more right before the launch.
        if environment.is_some_and(|environment| !environment.is_active()) {
            return Err(turn_engine::Error::environment_changed());
        }
        self.commit_fact(fact).await?;
        let mut slots = self.slot();
        let slot = slots.entry(tool_call).or_default();
        slot.guard = guard.map(Arc::new);
        slot.started = true;
        Ok(())
    }

    /// Commits `ToolCallCompleted`, then releases the lock and discards the spool.
    pub(super) async fn complete_tool(
        &self,
        tool_call: ToolCallId,
        fact: TurnFact,
    ) -> Result<(), turn_engine::Error> {
        let operations = self.slot().get(&tool_call).map(|slot| {
            slot.operations.fence();
            slot.operations.clone()
        });
        if let Some(operations) = operations {
            timeout(self.store_deadline, self.operations.wait_call(tool_call))
                .await
                .map_err(|_elapsed| port_error("physical work still active"))?;
            if operations.active() != 0 {
                return Err(port_error("physical work still active"));
            }
        }
        self.commit_fact(fact).await?;
        let spool = self.slot().remove(&tool_call).and_then(|slot| slot.spool);
        if let Some(spool) = spool {
            // A spool left behind is removed by the next open's cleanup.
            let _discarded = timeout(self.store_deadline, spool.discard()).await;
        }
        Ok(())
    }
}

/// The folder mode a tool needs by its effects; `None` when it does not touch it.
pub(crate) fn lock_mode(effects: EffectSet) -> Option<LockMode> {
    if effects.contains(Effect::WriteWorkspace) || effects.contains(Effect::RunProcess) {
        Some(LockMode::Exclusive)
    } else if effects.contains(Effect::ReadWorkspace) {
        Some(LockMode::Shared)
    } else {
        None
    }
}
