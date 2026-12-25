//! Instant turn-lane items and the control-lane transactions.
use crate::prelude::*;

use event_records::{self as records, BoundedVec, BranchCause, StopTarget as StoredTarget};
use id_base::{ApprovalId, ItemId, TurnId};
use time_base::Timestamp;
use work_queue::{
    Actor, Attribution, FinishOutcome, ItemPayload, StateKind, StopPlan, StopScope, Title,
    TurnPayload, WorkItem,
};

use crate::{
    ActiveBranchSet, AllowRule, AllowRuleAdded, ApprovalDecision, ApprovalResolution,
    ApprovalResolved, ContextRootSelected, IdSource, IdempotencyRecord, PlannedCommit, Session,
    StopRequested, TitleSet, TitleSource, WithdrawnReason,
    convert::{queue_error, record_error, state_to_record},
};

impl Session {
    /// Plans a `set_policy` item: `PolicySet` and the item through to succeeded.
    ///
    /// The rule ids of added rules are minted here.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] for another item kind, [`ErrorKind::Validation`] or
    /// [`ErrorKind::LimitExceeded`] when the change no longer applies, and the errors of
    /// the queue, builder and `ids`. The caller decides what happens to such an item.
    pub fn apply_set_policy(
        &self,
        item: ItemId,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let row = self.live_item(item)?;
        let ItemPayload::Turn(TurnPayload::SetPolicy(change)) = row.payload() else {
            return Err(wrong_kind());
        };
        let event = self.state.policy().plan_set(Some(item), change, ids)?;
        let mut builder = self.begin(at);
        builder.event(ids.event_id()?, row.submitted().by, event)?;
        builder.queue_all(
            self.queue
                .claim_and_finish(item, FinishOutcome::Succeeded, master(at))
                .map_err(queue_error)?,
        );
        builder.finish()
    }

    /// Plans a `set_active_branch` item: `ActiveBranchSet` and the item to succeeded.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] for another item kind, [`ErrorKind::Validation`] with
    /// `UnknownLeaf`, and the errors of the queue, builder and `ids`.
    pub fn apply_set_active_branch(
        &self,
        item: ItemId,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let row = self.live_item(item)?;
        let ItemPayload::Turn(TurnPayload::SetActiveBranch { leaf }) = row.payload() else {
            return Err(wrong_kind());
        };
        let leaf_turn_id: TurnId = *leaf;
        let mut builder = self.begin(at);
        let by = row.submitted().by;
        builder.withdraw_choice(WithdrawnReason::ConversationChanged, by, ids)?;
        builder.event(
            ids.event_id()?,
            by,
            ActiveBranchSet {
                leaf_turn_id,
                item_id: Some(item),
                cause: BranchCause::Explicit,
            },
        )?;
        builder.queue_all(
            self.queue
                .claim_and_finish(item, FinishOutcome::Succeeded, master(at))
                .map_err(queue_error)?,
        );
        builder.finish()
    }

    /// Plans a `select_context_root` item: `ContextRootSelected` and the item to succeeded.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::InvalidValue`] for another item kind, [`ErrorKind::Validation`] with
    /// `NotIdleLeaf`, `UnknownRoot`, `RootOffBranch` or `RootAlreadySelected`, and the errors
    /// of the queue, builder and `ids`.
    pub fn apply_select_context_root(
        &self,
        item: ItemId,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let row = self.live_item(item)?;
        let ItemPayload::Turn(TurnPayload::SelectContextRoot(select)) = row.payload() else {
            return Err(wrong_kind());
        };
        let tree = self.state.tree();
        let turn = tree
            .turn(select.turn)
            .ok_or_else(|| crate::failure::violated(ValidationRule::NotIdleLeaf))?;
        let event = ContextRootSelected {
            turn_id: select.turn,
            start: tree.selected_start(turn, select.root)?.exit,
            item_id: item,
        };
        let mut builder = self.begin(at);
        let by = row.submitted().by;
        builder.withdraw_choice(WithdrawnReason::ConversationChanged, by, ids)?;
        builder.event(ids.event_id()?, by, event)?;
        builder.queue_all(
            self.queue
                .claim_and_finish(item, FinishOutcome::Succeeded, master(at))
                .map_err(queue_error)?,
        );
        builder.finish()
    }

    /// Plans a device's answer to an approval: `ApprovalResolved` and, with `remember`,
    /// `AllowRuleAdded`, whose rule id is minted here.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::NotFound`] for an unknown approval, [`ErrorKind::Conflict`] carrying the
    /// first writer's outcome when it is already resolved, [`ErrorKind::LimitExceeded`] for
    /// too many rules, and the errors of the builder and `ids`.
    pub fn respond_approval(
        &self,
        approval: ApprovalId,
        decision: &ApprovalDecision,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let (resolution, reason, rule) = match decision {
            ApprovalDecision::Approve { remember } => {
                let rule = remember
                    .as_ref()
                    .map(|spec| Ok::<_, Error>(AllowRule::mint(ids.rule_id()?, spec)))
                    .transpose()?;
                let remember_rule_id = rule.as_ref().map(|rule| rule.id);
                (
                    ApprovalResolution::Approved { remember_rule_id },
                    None,
                    rule,
                )
            }
            ApprovalDecision::Deny { reason } => (ApprovalResolution::Denied, reason.clone(), None),
        };
        let mut builder = self.begin(by.at);
        let event = self.resolved_event(approval, resolution, reason)?;
        builder.event(ids.event_id()?, by.by, event)?;
        if resolution == ApprovalResolution::Denied {
            interrupt_pending_siblings(&mut builder, ids)?;
        }
        if let Some(rule) = rule {
            builder.event(
                ids.event_id()?,
                by.by,
                AllowRuleAdded {
                    rule,
                    approval_id: Some(approval),
                },
            )?;
        }
        if let Some(record) = idempotency {
            builder.idempotency(record);
        }
        builder.finish()
    }

    /// Plans the end of an approval wait by the per-session timeout.
    ///
    /// # Errors
    ///
    /// As [`respond_approval`](Self::respond_approval), without the rule limit.
    pub fn time_out_approval(
        &self,
        approval: ApprovalId,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let mut builder = self.begin(at);
        let event = self.resolved_event(approval, ApprovalResolution::TimedOut, None)?;
        builder.event(ids.event_id()?, Actor::Master, event)?;
        interrupt_pending_siblings(&mut builder, ids)?;
        builder.finish()
    }

    /// Plans a Stop: the control row, `StopRequested`, cancels and stop requests, and
    /// `ApprovalResolved{cancelled_by_stop}` for the targets' pending approvals, all in one
    /// transaction.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Queue`] with `ItemNotFound` when `Item` names no live item: load the row
    /// and use [`stop_terminal`](Self::stop_terminal). Also the builder's and `ids`' errors.
    pub fn stop(
        &self,
        stop_item: ItemId,
        scope: StopScope,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let plan = self
            .queue
            .plan_stop(stop_item, scope, by)
            .map_err(queue_error)?;
        self.stop_commit(stop_item, scope, plan, by, idempotency, ids)
    }

    /// Plans a Stop of an already terminal item: a durable no-op reporting its state.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Queue`] when `target` is not terminal, and the builder's and `ids`' errors.
    pub fn stop_terminal(
        &self,
        stop_item: ItemId,
        target: &WorkItem,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let plan = self
            .queue
            .plan_stop_terminal(stop_item, target, by)
            .map_err(queue_error)?;
        let scope = StopScope::Item(target.id());
        self.stop_commit(stop_item, scope, plan, by, idempotency, ids)
    }

    /// Plans a device's rename: the `set_title` control row and `TitleSet`.
    ///
    /// # Errors
    ///
    /// The errors of the queue, builder and `ids`.
    pub fn set_title(
        &self,
        item: ItemId,
        title: Title,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let mutation = self
            .queue
            .record_set_title(item, title.clone(), by)
            .map_err(queue_error)?;
        let mut builder = self.begin(by.at);
        builder.event(
            ids.event_id()?,
            by.by,
            TitleSet {
                title,
                source: TitleSource::User,
                item_id: Some(item),
            },
        )?;
        builder.queue(mutation);
        if let Some(record) = idempotency {
            builder.idempotency(record);
        }
        builder.finish()
    }

    /// Plans the end of a title job: `TitleSet` and the background item to succeeded.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Queue`] when the item is not executing, and the builder's and `ids`' errors.
    pub fn finish_title_job(
        &self,
        item: ItemId,
        title: Title,
        at: Timestamp,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let mut builder = self.begin(at);
        builder.event(
            ids.event_id()?,
            Actor::Master,
            TitleSet {
                title,
                source: TitleSource::Auto,
                item_id: Some(item),
            },
        )?;
        builder.queue_all(
            self.queue
                .finish(item, FinishOutcome::Succeeded, master(at))
                .map_err(queue_error)?,
        );
        builder.finish()
    }

    fn stop_commit(
        &self,
        stop_item: ItemId,
        scope: StopScope,
        plan: StopPlan,
        by: Attribution,
        idempotency: Option<IdempotencyRecord>,
        ids: &mut dyn IdSource,
    ) -> Result<PlannedCommit, Error> {
        let (stored_scope, target_item_id) = match scope {
            StopScope::RunningTurn => (records::StopScope::RunningTurn, None),
            StopScope::Item(item) => (records::StopScope::Item, Some(item)),
            StopScope::Everything => (records::StopScope::Everything, None),
        };
        let mut builder = self.begin(by.at);
        builder.stop_targets(stop_item, plan.targets());
        builder.event(
            ids.event_id()?,
            by.by,
            StopRequested {
                stop_item_id: stop_item,
                scope: stored_scope,
                target_item_id,
                targets: event_targets(&plan)?,
            },
        )?;
        let stopped_turn = self.state.running().filter(|running| {
            plan.targets().iter().any(|target| {
                target.item == running.item_id() && target.result == StateKind::Stopping
            })
        });
        for approval in stopped_turn
            .into_iter()
            .flat_map(|running| running.pending_approvals())
        {
            let event = self.resolved_event(approval, ApprovalResolution::CancelledByStop, None)?;
            builder.event(ids.event_id()?, by.by, event)?;
        }
        builder.queue_all(plan.into_mutations());
        builder.withdraw_gone_choice(by.by, ids)?;
        if let Some(record) = idempotency {
            builder.idempotency(record);
        }
        builder.finish()
    }

    fn resolved_event(
        &self,
        approval: ApprovalId,
        resolution: ApprovalResolution,
        reason: Option<crate::DenyReason>,
    ) -> Result<ApprovalResolved, Error> {
        let entry = self.state.approval(approval).ok_or_else(|| {
            session_err!(
                NotFound {
                    entity: SessionEntity::Approval
                },
                "no such approval"
            )
        })?;
        entry.ensure_pending()?;
        Ok(ApprovalResolved {
            approval_id: approval,
            turn_id: entry.turn_id,
            tool_call_id: entry.tool_call_id,
            resolution,
            reason,
        })
    }

    pub(super) fn live_item(&self, item: ItemId) -> Result<&WorkItem, Error> {
        self.queue.item(item).ok_or_else(|| {
            session_err!(
                NotFound {
                    entity: SessionEntity::WorkItem
                },
                "no such live queue item"
            )
        })
    }
}

/// Lists targets executing first. Past the event's bound the rest stay in `stop_targets`.
fn event_targets(plan: &StopPlan) -> Result<BoundedVec<StoredTarget, 256>, Error> {
    let mut targets: Vec<_> = plan.targets().iter().collect();
    targets.sort_by_key(|target| target.result != StateKind::Stopping);
    let stored = targets
        .into_iter()
        .take(BoundedVec::<StoredTarget, 256>::MAX_LEN)
        .map(|target| StoredTarget {
            item_id: target.item,
            prior: state_to_record(target.prior),
            result: state_to_record(target.result),
        })
        .collect();
    BoundedVec::new(stored).map_err(record_error)
}

fn master(at: Timestamp) -> Attribution {
    Attribution {
        by: Actor::Master,
        at,
    }
}

fn wrong_kind() -> Error {
    session_err!(
        InvalidValue { field: "item_kind" },
        "this plan does not fit the item's kind"
    )
}

fn interrupt_pending_siblings(
    builder: &mut crate::CommitBuilder<'_>,
    ids: &mut dyn IdSource,
) -> Result<(), Error> {
    let pending: Vec<_> = builder
        .session()
        .state()
        .running()
        .into_iter()
        .flat_map(|running| running.pending_approvals())
        .collect();
    for approval in pending {
        let event =
            builder
                .session()
                .resolved_event(approval, ApprovalResolution::Interrupted, None)?;
        builder.event(ids.event_id()?, Actor::Master, event)?;
    }
    Ok(())
}
