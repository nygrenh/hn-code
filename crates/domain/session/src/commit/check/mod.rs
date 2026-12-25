//! The commit-level rows: items, steer and completion atomicity (S3-3 §3.5, §4.4).
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::ItemId;
use work_queue::{ItemPayload, Lane, QueueChangeKind, StateKind, TurnPayload};

use crate::{
    CommitBuilder, PlanDecided, PlanDecision, PlannedCommit, SessionCommit, TurnEnd,
    WorkspaceActionEnd, failure::violated,
};

impl CommitBuilder<'_> {
    pub(super) fn check(&self) -> Result<(), Error> {
        self.next.state.ensure_settled()?;
        if self.events.is_empty()
            && self.queue.is_empty()
            && self.attempts.is_empty()
            && self.idempotency.is_none()
        {
            return Err(violated(ValidationRule::EmptyCommit));
        }
        self.check_items()?;
        self.check_choice()?;
        self.check_steer()?;
        self.check_completions()
    }

    fn check_items(&self) -> Result<(), Error> {
        for event in &self.typed {
            match event {
                SessionEvent::TitleSet(_)
                | SessionEvent::PolicySet(_)
                | SessionEvent::ActiveBranchSet(_)
                | SessionEvent::ContextRootSelected(_)
                | SessionEvent::TurnStarted(_) => {
                    if event.item_id().is_some_and(|item| !self.item_known(item)) {
                        return Err(violated(ValidationRule::UnknownItem));
                    }
                }
                SessionEvent::PlanDecided(event) if !self.start_queued(event) => {
                    return Err(violated(ValidationRule::PlanWithoutStart));
                }
                SessionEvent::WorkspaceActionStarted(event) => {
                    if !self.item_claimed(event.item_id) {
                        return Err(violated(ValidationRule::ItemNotClaimed));
                    }
                }
                SessionEvent::ContextSummaryStarted(event) if !self.item_claimed(event.item_id) => {
                    return Err(violated(ValidationRule::ItemNotClaimed));
                }
                SessionEvent::StopApplied(event) => {
                    let stopping = self
                        .base_item(event.item_id)
                        .is_some_and(|item| item.state().kind() == StateKind::Stopping);
                    if !stopping {
                        return Err(violated(ValidationRule::TargetNotStopping));
                    }
                }
                SessionEvent::StopRequested(event) if !self.item_known(event.stop_item_id) => {
                    return Err(violated(ValidationRule::UnknownItem));
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// An open question has a queued item that waits, and a person who can answer.
    fn check_choice(&self) -> Result<(), Error> {
        let Some(open) = self.next.state.choices().pending() else {
            return Ok(());
        };
        let from_person = (self.next.queue.item(open.item_id))
            .is_some_and(|item| item.lane() == &Lane::Turn && item.submitted().by.is_person());
        if from_person && self.waits(open.item_id) {
            Ok(())
        } else {
            Err(violated(ValidationRule::ChoiceWithoutItem))
        }
    }

    fn item_claimed(&self, item: ItemId) -> bool {
        self.queue.iter().any(|mutation| {
            mutation.item().id() == item && mutation.change() == QueueChangeKind::Claimed
        }) || self
            .base_item(item)
            .is_some_and(|item| item.state().is_executing())
    }

    /// An accepted plan comes with the new item that carries it out as accepted.
    fn start_queued(&self, event: &PlanDecided) -> bool {
        let PlanDecision::Accepted { start, item } = event.decision else {
            return true;
        };
        self.queue.iter().any(|mutation| {
            let row = mutation.item();
            row.id() == item
                && mutation.change() == QueueChangeKind::Enqueued
                && matches!(row.payload(), ItemPayload::Turn(TurnPayload::CarryOutPlan(work))
                    if (work.plan, work.leaf, work.start)
                        == (event.plan_id, event.leaf_turn_id, start))
        })
    }

    /// `SteerDelivered` and the item's `delivered` change come together.
    fn check_steer(&self) -> Result<(), Error> {
        let events: Vec<ItemId> = self
            .typed
            .iter()
            .filter_map(|event| match event {
                SessionEvent::SteerDelivered(event) => Some(event.item_id),
                _ => None,
            })
            .collect();
        let delivered: Vec<ItemId> = self
            .queue
            .iter()
            .filter(|mutation| mutation.change() == QueueChangeKind::Delivered)
            .map(|mutation| mutation.item().id())
            .collect();
        if events != delivered {
            return Err(violated(ValidationRule::SteerMismatch));
        }
        Ok(())
    }

    /// No turn or workspace end without its item's terminal state, and vice versa.
    fn check_completions(&self) -> Result<(), Error> {
        let mut ends = self.summary_ends.clone();
        for event in &self.typed {
            match event {
                SessionEvent::TurnFinished(event) => {
                    let item = self
                        .next
                        .state
                        .tree()
                        .turn(event.turn_id)
                        .map(|turn| turn.item_id)
                        .ok_or_else(|| violated(ValidationRule::CompletionMismatch))?;
                    ends.insert(item, turn_end_item_state(&event.end));
                }
                SessionEvent::WorkspaceActionFinished(event) => {
                    ends.insert(event.item_id, action_end_item_state(event.end));
                }
                _ => {}
            }
        }
        for (item, expected) in &ends {
            let terminal = self.queue.iter().rfind(|mutation| {
                mutation.item().id() == *item && mutation.item().state().is_terminal()
            });
            if terminal.is_none_or(|mutation| mutation.item().state().kind() != *expected) {
                return Err(violated(ValidationRule::CompletionMismatch));
            }
        }
        let state = &self.next.state;
        for mutation in &self.queue {
            let item = mutation.item();
            if !item.state().is_terminal() {
                continue;
            }
            let turn_open = state
                .running()
                .is_some_and(|running| running.item_id() == item.id());
            let summary_open = state
                .open_summary()
                .is_some_and(|open| open.item_id == item.id());
            if turn_open || summary_open || state.open_action(item.id()).is_some() {
                return Err(violated(ValidationRule::CompletionMismatch));
            }
        }
        Ok(())
    }

    pub(super) fn into_planned(mut self) -> Result<PlannedCommit, Error> {
        let writes = self.writes();
        let expected_head = self.base.head;
        let summary = self.next.next_summary(
            self.base.summary.as_ref(),
            self.at,
            !self.events.is_empty() || !self.queue.is_empty(),
        )?;
        self.next.summary = Some(summary.clone());
        Ok(PlannedCommit {
            commit: SessionCommit {
                expected_head,
                events: self.events,
                projection: self.projection,
                queue: writes,
                stop_targets: self.stop_targets,
                attempts: self.attempts,
                blobs: self.blobs,
                blob_holds: self.blob_holds,
                blob_releases: self.blob_releases,
                idempotency: self.idempotency,
                summary,
            },
            next: self.next,
        })
    }
}

fn turn_end_item_state(end: &TurnEnd) -> StateKind {
    match end {
        TurnEnd::Completed => StateKind::Succeeded,
        TurnEnd::Stopped { .. } => StateKind::Stopped,
        TurnEnd::Failed { .. } | TurnEnd::CutOff { .. } => StateKind::Failed,
        TurnEnd::Interrupted { .. } => StateKind::Interrupted,
    }
}

fn action_end_item_state(end: WorkspaceActionEnd) -> StateKind {
    match end {
        WorkspaceActionEnd::Succeeded => StateKind::Succeeded,
        WorkspaceActionEnd::Stopped => StateKind::Stopped,
        WorkspaceActionEnd::Failed { .. } => StateKind::Failed,
        WorkspaceActionEnd::Interrupted { .. } => StateKind::Interrupted,
    }
}
