//! Planning of new queued items: enqueue and retry.
use crate::prelude::*;

use id_base::ItemId;

use crate::{MoveTo, RetryCommand, TurnOverrides, WorkItemParts, admission_resources};

use super::{Placement, QueueChangeKind, invalid_row, position};

impl WorkQueue {
    /// Plans a new item at its lane's tail.
    ///
    /// A steer item with no running turn is a normal turn (S3-1 §2.4 rule 6).
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::DuplicateItem`] for a live id and
    /// [`ErrorKind::QueueLimit`] when a bound would be exceeded.
    pub fn enqueue(
        &self,
        id: ItemId,
        command: &EnqueueCommand,
        by: Attribution,
    ) -> Result<QueueMutation, Error> {
        let delivery = if self.turn_is_running() {
            command.delivery()
        } else {
            Delivery::NextTurn
        };
        self.new_queued(
            id,
            command.lane(),
            command.payload(),
            command.overrides(),
            delivery,
            None,
            by,
        )
    }

    /// Plans a retry of `original`, a row the caller loaded from the store (S3-1 §2.6).
    ///
    /// The new item takes the original payload and lane, at the tail. The
    /// original is never changed, and nothing re-runs without this command.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::NotRetryable`] unless `original` is Failed,
    /// Interrupted or Stopped, [`ErrorKind::InvalidItem`] when `command` names
    /// another item or sets overrides on a kind without them, and the
    /// [`WorkQueue::enqueue`] errors.
    pub fn retry(
        &self,
        id: ItemId,
        command: &RetryCommand,
        original: &WorkItem,
        by: Attribution,
    ) -> Result<QueueMutation, Error> {
        if command.item != original.id() {
            return Err(invalid_row("retry_of", "retry names another item"));
        }
        if !original.state().is_retryable() {
            let state = original.state().kind();
            return Err(work_queue_err!(
                NotRetryable {
                    item: original.id(),
                    state
                },
                format!("cannot retry a {state} item")
            ));
        }
        let overrides = command.overrides.unwrap_or_else(|| original.overrides());
        if !overrides.is_empty() && !original.kind().allows_overrides() {
            return Err(invalid_row(
                "overrides",
                "this item kind takes no overrides",
            ));
        }
        self.new_queued(
            id,
            original.lane(),
            original.payload(),
            overrides,
            Delivery::NextTurn,
            Some(original.id()),
            by,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "private constructor shared by enqueue and retry"
    )]
    fn new_queued(
        &self,
        id: ItemId,
        lane: &Lane,
        payload: &ItemPayload,
        overrides: TurnOverrides,
        delivery: Delivery,
        retry_of: Option<ItemId>,
        by: Attribution,
    ) -> Result<QueueMutation, Error> {
        if self.items.contains_key(&id) {
            return Err(work_queue_err!(
                DuplicateItem { item: id },
                "repeated item id"
            ));
        }
        self.check_limits(1, payload.payload_bytes())?;
        let others = self.lane_items(lane);
        let position = match position::place(&others, id, &MoveTo::Tail)? {
            Placement::At(position) => position,
            // Only an exhausted i64 position range reaches this arm.
            Placement::Renumber(_) => return Err(invalid_row("position", "lane is full")),
        };
        let item = WorkItem::try_from(WorkItemParts {
            id,
            lane: lane.clone(),
            payload: payload.clone(),
            state: ItemState::Queued,
            position,
            delivery,
            overrides,
            retry_of,
            revision: ItemRevision::INITIAL,
            resources: admission_resources(payload, self.config.project),
            submitted: by,
            edited: None,
            claimed_at: None,
            cancel_requested_at: None,
            finished_at: None,
        })?;
        Ok(QueueMutation::new(item, QueueChangeKind::Enqueued, by))
    }
}
