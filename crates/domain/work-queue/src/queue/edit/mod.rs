//! Queue edits: Queued items only, preconditioned on the item's own revision.
use crate::prelude::*;

use id_base::ItemId;

use crate::{EndedBy, ItemFamily, MoveTo, TurnOverrides};

use super::{Placement, QueueChangeKind, position};

impl WorkQueue {
    /// Plans a queue edit. There is no session-wide precondition (S3-1 §2.4).
    ///
    /// Terminal rows are not held here. On [`ErrorKind::ItemNotFound`] the
    /// caller may load the row and call [`WorkItem::ensure_queued`] to report its state.
    ///
    /// # Errors
    ///
    /// - [`ErrorKind::ItemNotFound`]: no such non-terminal item.
    /// - [`ErrorKind::NotQueued`]: the item already left the queue.
    /// - [`ErrorKind::StaleRevision`]: the client's revision is out of date.
    /// - [`ErrorKind::AnchorNotInLane`], [`ErrorKind::InvalidAnchor`]: unusable move anchor.
    /// - [`ErrorKind::KindMismatch`]: replacement outside the kind's family.
    /// - [`ErrorKind::InvalidItem`]: the edit breaks an item invariant.
    /// - [`ErrorKind::QueueLimit`]: a replacement exceeds the byte bound.
    pub fn edit(
        &self,
        command: &EditCommand,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let id = command.item();
        let item = self
            .items
            .get(&id)
            .ok_or_else(|| work_queue_err!(ItemNotFound { item: id }, "no such live queue item"))?;
        item.ensure_queued()?;
        match command {
            EditCommand::Move { expected, to, .. } => {
                check_revision(item, *expected)?;
                self.plan_move(item, to, by)
            }
            EditCommand::Replace {
                expected, payload, ..
            } => {
                check_revision(item, *expected)?;
                self.plan_replace(item, payload, by)
            }
            EditCommand::SetOptions {
                expected,
                delivery,
                overrides,
                ..
            } => {
                check_revision(item, *expected)?;
                plan_options(item, *delivery, *overrides, by)
            }
            EditCommand::Cancel { expected, .. } => {
                if let Some(expected) = expected {
                    check_revision(item, *expected)?;
                }
                plan_cancel(item, by)
            }
        }
    }

    fn plan_move(
        &self,
        item: &WorkItem,
        to: &MoveTo,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let others: Vec<_> = self
            .lane_items(item.lane())
            .into_iter()
            .filter(|other| other.id() != item.id())
            .collect();
        match position::place(&others, item.id(), to)? {
            Placement::At(position) => {
                let moved = item.edited_with(by, |parts| parts.position = position)?;
                Ok(vec![QueueMutation::new(moved, QueueChangeKind::Moved, by)])
            }
            Placement::Renumber(order) => self.plan_renumber(item, &order, by),
        }
    }

    /// Only the moved item's revision advances, so edits of its neighbours stay valid.
    fn plan_renumber(
        &self,
        item: &WorkItem,
        order: &[(ItemId, crate::LanePosition)],
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let mut mutations = Vec::with_capacity(order.len());
        for (id, position) in order {
            let renumbered = if *id == item.id() {
                item.edited_with(by, |parts| parts.position = *position)?
            } else {
                let neighbour = self.items.get(id).ok_or_else(|| {
                    work_queue_err!(ItemNotFound { item: *id }, "renumbered item vanished")
                })?;
                neighbour.repositioned(*position)
            };
            mutations.push(QueueMutation::new(renumbered, QueueChangeKind::Moved, by));
        }
        Ok(mutations)
    }

    fn plan_replace(
        &self,
        item: &WorkItem,
        payload: &ItemPayload,
        by: Attribution,
    ) -> Result<Vec<QueueMutation>, Error> {
        let (current, requested) = (item.kind(), payload.kind());
        if !same_family(current, requested) {
            return Err(work_queue_err!(
                KindMismatch { current, requested },
                format!("cannot replace a {current} item with a {requested} item")
            ));
        }
        let old = item.payload().payload_bytes();
        let added = payload.payload_bytes().saturating_sub(old);
        self.check_limits(0, added)?;
        let replaced = item.edited_with(by, |parts| parts.payload = payload.clone())?;
        Ok(vec![QueueMutation::new(
            replaced,
            QueueChangeKind::Replaced,
            by,
        )])
    }
}

fn same_family(current: ItemKind, requested: ItemKind) -> bool {
    match (current.family(), requested.family()) {
        (ItemFamily::Message, ItemFamily::Message) => true,
        (ItemFamily::Single(current), ItemFamily::Single(requested)) => current == requested,
        _ => false,
    }
}

fn check_revision(item: &WorkItem, expected: ItemRevision) -> Result<(), Error> {
    let current = item.revision();
    if expected == current {
        return Ok(());
    }
    Err(work_queue_err!(
        StaleRevision { expected, current },
        format!(
            "stale item revision: expected {}, current {}",
            expected.get(),
            current.get()
        )
    ))
}

/// Both changes share one revision bump, and each gets its own feed entry.
fn plan_options(
    item: &WorkItem,
    delivery: Option<Delivery>,
    overrides: Option<TurnOverrides>,
    by: Attribution,
) -> Result<Vec<QueueMutation>, Error> {
    let changes: Vec<_> = [
        delivery.map(|_| QueueChangeKind::SteerSet),
        overrides.map(|_| QueueChangeKind::OverridesSet),
    ]
    .into_iter()
    .flatten()
    .collect();
    if changes.is_empty() {
        return Err(work_queue_err!(
            InvalidItem { field: "options" },
            "no option to change"
        ));
    }
    let edited = item.edited_with(by, |parts| {
        parts.delivery = delivery.unwrap_or(parts.delivery);
        parts.overrides = overrides.unwrap_or(parts.overrides);
    })?;
    Ok(changes
        .into_iter()
        .map(|change| QueueMutation::new(edited.clone(), change, by))
        .collect())
}

fn plan_cancel(item: &WorkItem, by: Attribution) -> Result<Vec<QueueMutation>, Error> {
    let cancelled = item.transitioned(
        &Transition::Cancel {
            by: EndedBy {
                actor: by.by,
                stop_item: None,
            },
        },
        by.at,
    )?;
    Ok(vec![QueueMutation::new(
        cancelled,
        QueueChangeKind::Cancelled,
        by,
    )])
}
