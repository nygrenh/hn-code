//! The pure scheduler (S3-1 §2.4 rules 1-7).
use crate::prelude::*;

use std::collections::BTreeMap;

use id_base::{ItemId, ToolCallId};

use crate::{Resource, ResourceTable};

/// Default bound on simultaneously running background lanes.
const DEFAULT_MAX_BACKGROUND: u32 = 2;

/// Lane concurrency bounds.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LaneLimits {
    /// Most background lanes running at once.
    pub max_background_per_session: u32,
}

impl Default for LaneLimits {
    fn default() -> Self {
        Self {
            max_background_per_session: DEFAULT_MAX_BACKGROUND,
        }
    }
}

/// A running turn's tool call waiting for resources, the top contention priority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ToolCallWait {
    /// The tool call.
    pub tool_call: ToolCallId,
    /// What it needs.
    pub resources: ResourceSet,
}

/// Something competing for resources.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Contender {
    /// A waiting tool call.
    ToolCall(ToolCallId),
    /// The head of a lane.
    Item {
        /// The item.
        item: ItemId,
        /// Its lane.
        lane: Lane,
    },
}

/// A contender the snapshot can run, with the resources it must acquire.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Grant {
    /// Who runs.
    pub contender: Contender,
    /// What to acquire, in acquisition order.
    pub resources: ResourceSet,
}

/// Why a contender cannot run now.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum BlockedOn {
    /// A resource is unavailable or reserved for a waiting writer.
    Resource(Resource),
    /// `max_background_per_session` lanes are already running.
    BackgroundLimit,
}

/// A contender that stays waiting, holding nothing.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Blocked {
    /// Who waits.
    pub contender: Contender,
    /// What it waits for.
    pub on: BlockedOn,
}

/// The scheduler's decision. Grants are in priority order and fit together.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Schedule {
    grants: Vec<Grant>,
    blocked: Vec<Blocked>,
}

impl Schedule {
    /// Returns the grants in priority order.
    pub fn grants(&self) -> &[Grant] {
        &self.grants
    }

    /// Returns the contenders left waiting.
    pub fn blocked(&self) -> &[Blocked] {
        &self.blocked
    }

    /// Returns the granted items in priority order.
    pub fn runnable_items(&self) -> impl Iterator<Item = ItemId> {
        self.grants
            .iter()
            .filter_map(|grant| match grant.contender {
                Contender::Item { item, .. } => Some(item),
                Contender::ToolCall(_) => None,
            })
    }
}

/// The running simulation of one scheduling pass.
struct Pass {
    table: ResourceTable,
    // A blocked exclusive worktree request closes the worktree to later
    // contenders, which makes the lock writer-preferring.
    worktree_reserved: bool,
    schedule: Schedule,
}

impl Pass {
    /// Grants `contender` all of `resources`, or records it as blocked with nothing held.
    fn contend(&mut self, contender: Contender, resources: &ResourceSet) -> bool {
        let blocked = if self.worktree_reserved && resources.requests_worktree() {
            Some(Resource::Worktree)
        } else {
            self.table.first_unavailable(resources)
        };
        if let Some(resource) = blocked {
            self.worktree_reserved |= resources.requests_exclusive_worktree();
            self.schedule.blocked.push(Blocked {
                contender,
                on: BlockedOn::Resource(resource),
            });
            return false;
        }
        self.table.take_all(resources);
        self.schedule.grants.push(Grant {
            contender,
            resources: resources.clone(),
        });
        true
    }
}

/// Returns a lane's next claimable item: the lowest queued position, skipping
/// steer items while the lane executes, since those wait for delivery (rule 2).
pub fn lane_head<'a>(
    items: impl IntoIterator<Item = &'a WorkItem>,
    lane: &Lane,
) -> Option<&'a WorkItem> {
    let lane_items: Vec<_> = items
        .into_iter()
        .filter(|item| item.lane() == lane)
        .collect();
    let executing = lane_items.iter().any(|item| item.state().is_executing());
    lane_items
        .into_iter()
        .filter(|item| item.state() == &ItemState::Queued)
        .filter(|item| !(executing && item.delivery() == Delivery::Steer))
        .min_by_key(|item| item.position())
}

/// Decides what can run now from a snapshot of non-terminal items and resources.
///
/// Waiting tool calls contend first, in the given order, then lane heads in
/// [`Lane`] order: turn, subagent, workspace, background (rule 5). An executing
/// lane has no free concurrency, and only a lane's head is considered, so
/// nothing is reordered within a lane. `table` is not changed: apply each grant
/// with [`ResourceTable::acquire_all`] when it is claimed.
pub fn select_runnable<'a>(
    items: impl IntoIterator<Item = &'a WorkItem>,
    waits: &[ToolCallWait],
    table: &ResourceTable,
    limits: &LaneLimits,
) -> Schedule {
    let mut lanes: BTreeMap<&Lane, Vec<&WorkItem>> = BTreeMap::new();
    for item in items {
        if !item.state().is_terminal() && item.lane() != &Lane::Control {
            lanes.entry(item.lane()).or_default().push(item);
        }
    }
    let mut pass = Pass {
        table: table.clone(),
        worktree_reserved: false,
        schedule: Schedule::default(),
    };
    for wait in waits {
        pass.contend(Contender::ToolCall(wait.tool_call), &wait.resources);
    }
    let is_busy = |lane: &[&WorkItem]| lane.iter().any(|item| item.state().is_executing());
    let mut background = lanes
        .iter()
        .filter(|(lane, items)| lane.kind() == LaneKind::Background && is_busy(items))
        .count();
    let max_background = usize::try_from(limits.max_background_per_session).unwrap_or(usize::MAX);
    for (lane, lane_items) in &lanes {
        if is_busy(lane_items) {
            continue;
        }
        let Some(head) = lane_head(lane_items.iter().copied(), lane) else {
            continue;
        };
        let contender = Contender::Item {
            item: head.id(),
            lane: (*lane).clone(),
        };
        let is_background = lane.kind() == LaneKind::Background;
        if is_background && background >= max_background {
            pass.schedule.blocked.push(Blocked {
                contender,
                on: BlockedOn::BackgroundLimit,
            });
            continue;
        }
        if pass.contend(contender, head.resources()) && is_background {
            background += 1;
        }
    }
    pass.schedule
}

impl WorkQueue {
    /// Runs [`select_runnable`] over this queue.
    pub fn select_runnable(
        &self,
        waits: &[ToolCallWait],
        table: &ResourceTable,
        limits: &LaneLimits,
    ) -> Schedule {
        select_runnable(self.items(), waits, table, limits)
    }
}
