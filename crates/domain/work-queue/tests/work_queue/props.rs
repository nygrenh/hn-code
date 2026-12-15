//! Scheduler invariants over random queues and random runs.

use std::collections::{BTreeMap, HashMap};

use hn_code_work_queue::{
    Contender, Delivery, EnqueueCommand, FinishOutcome, Holding, ItemState, Lane, LaneLimits,
    ResourceRequest, ResourceSet, ToolCallWait, WorkItem, WorkQueue,
    re_exports::{ItemId, ToolCallId},
    select_runnable,
};
use proptest::prelude::*;

use crate::fixtures::{
    background, command_payload, device, empty_queue, enqueue_command, enqueue_steer,
    enqueue_title, enqueue_turn, item, master, parts, table_with, title_payload, turn_payload,
};

#[derive(Clone, Copy, Debug)]
struct RowSpec {
    lane: u8,
    running: bool,
    steer: bool,
    position: i64,
}

fn lane_and_payload(index: u8) -> (Lane, hn_code_work_queue::ItemPayload) {
    match index {
        0 => (Lane::Turn, turn_payload("x")),
        1 => (Lane::Workspace, command_payload()),
        2 => (background("a"), title_payload()),
        _ => (background("b"), title_payload()),
    }
}

/// Builds rows from specs, dropping those a real store could not hold together.
fn rows(specs: &[RowSpec]) -> Vec<WorkItem> {
    let mut positions: BTreeMap<u8, Vec<i64>> = BTreeMap::new();
    let mut running = [false; 4];
    let mut rows = Vec::new();
    for (index, spec) in specs.iter().enumerate() {
        let lane_positions = positions.entry(spec.lane).or_default();
        let slot = usize::from(spec.lane);
        if lane_positions.contains(&spec.position) || (spec.running && running[slot]) {
            continue;
        }
        lane_positions.push(spec.position);
        running[slot] |= spec.running;
        let (lane, payload) = lane_and_payload(spec.lane);
        let mut row = parts(u8::try_from(index).unwrap(), lane, payload, spec.position);
        if spec.running {
            row.state = ItemState::Running;
            row.claimed_at = Some(crate::fixtures::at(1));
        } else if spec.steer && spec.lane == 0 {
            row.delivery = Delivery::Steer;
        }
        rows.push(WorkItem::try_from(row).unwrap());
    }
    rows
}

fn row_spec() -> impl Strategy<Value = RowSpec> {
    (0_u8..4, any::<bool>(), any::<bool>(), 0_i64..16).prop_map(
        |(lane, running, steer, position)| RowSpec {
            lane,
            running,
            steer,
            position,
        },
    )
}

fn wait_request(index: u8) -> ResourceRequest {
    match index % 3 {
        0 => ResourceRequest::folder_shared(),
        1 => ResourceRequest::folder_exclusive(),
        _ => ResourceRequest::process(),
    }
}

proptest! {
    #[test]
    fn selection_respects_lanes_heads_steer_and_capacity(
        specs in prop::collection::vec(row_spec(), 0..24),
        waits in prop::collection::vec(0_u8..3, 0..3),
        processes in 0_u32..3,
        session_slots in 0_u32..2,
        max_background in 0_u32..3,
    ) {
        let rows = rows(&specs);
        let waits: Vec<_> = waits
            .iter()
            .enumerate()
            .map(|(index, request)| ToolCallWait {
                tool_call: ToolCallId::from_bytes([u8::try_from(index).unwrap(); 16]),
                resources: ResourceSet::new([wait_request(*request)]),
            })
            .collect();
        let table = table_with(processes, 4, session_slots);
        let limits = LaneLimits { max_background_per_session: max_background };
        let schedule = select_runnable(&rows, &waits, &table, &limits);

        // The pure decision is repeatable and leaves the table alone.
        prop_assert_eq!(&schedule, &select_runnable(&rows, &waits, &table, &limits));

        let mut live = table.clone();
        for grant in schedule.grants() {
            // Grants fit together: all-or-nothing acquisition succeeds for each.
            prop_assert!(live.acquire_all(&grant.resources).is_ok());
        }

        let by_id: HashMap<ItemId, &WorkItem> = rows.iter().map(|row| (row.id(), row)).collect();
        let mut granted_lanes = Vec::new();
        for id in schedule.runnable_items() {
            let row = by_id[&id];
            prop_assert_eq!(row.state(), &ItemState::Queued);
            // Lane concurrency is one, and a lane grants at most its head.
            prop_assert!(!rows
                .iter()
                .any(|other| other.lane() == row.lane() && other.state().is_executing()));
            let lowest = rows
                .iter()
                .filter(|other| other.lane() == row.lane() && other.state() == &ItemState::Queued)
                .map(|other| other.position())
                .min();
            prop_assert_eq!(Some(row.position()), lowest);
            prop_assert!(!granted_lanes.contains(row.lane()));
            granted_lanes.push(row.lane().clone());
        }

        // Grants come in lane priority order.
        let mut sorted = granted_lanes.clone();
        sorted.sort();
        prop_assert_eq!(&granted_lanes, &sorted);

        // A pending steer item is never granted.
        let turn_busy = rows
            .iter()
            .any(|row| row.lane() == &Lane::Turn && row.state().is_executing());
        if turn_busy {
            let turn_granted = schedule.grants().iter().any(|grant| matches!(
                &grant.contender,
                Contender::Item { lane: Lane::Turn, .. }
            ));
            prop_assert!(!turn_granted);
        }

        // The background bound holds across already running and granted lanes.
        let background_running = rows
            .iter()
            .filter(|row| {
                matches!(row.lane(), Lane::Background(_)) && row.state().is_executing()
            })
            .count();
        let background_granted = granted_lanes
            .iter()
            .filter(|lane| matches!(lane, Lane::Background(_)))
            .count();
        if background_granted > 0 {
            prop_assert!(
                background_running + background_granted
                    <= usize::try_from(max_background).unwrap()
            );
        }
    }

    #[test]
    fn random_runs_keep_lane_order_and_never_exceed_resources(
        steps in prop::collection::vec((0_u8..4, any::<bool>(), 0_u8..3), 1..60),
        session_slots in 1_u32..2,
    ) {
        let mut queue = empty_queue();
        let mut table = table_with(8, 4, session_slots);
        let mut holdings: HashMap<ItemId, Holding> = HashMap::new();
        let mut enqueued: BTreeMap<Lane, Vec<ItemId>> = BTreeMap::new();
        let mut claimed: BTreeMap<Lane, Vec<ItemId>> = BTreeMap::new();
        let mut next_id: u8 = 1;
        for (lane, steer, action) in steps {
            let id = item(next_id);
            next_id = next_id.wrapping_add(1).max(1);
            let command = command_for(lane, steer);
            let mutation = queue.enqueue(id, &command, device()).unwrap();
            let lane_of = mutation.item().lane().clone();
            enqueued.entry(lane_of).or_default().push(id);
            queue.apply([mutation]);

            tick(&mut queue, &mut table, &mut holdings, &mut claimed);
            if action == 0 {
                finish_one(&mut queue, &mut table, &mut holdings);
            } else if action == 1 {
                let mutations = queue.deliver_steer(crate::fixtures::turn(1), master()).unwrap();
                queue.apply(mutations);
            }
        }
        // Drain: everything left either runs or is delivered.
        for _ in 0..200 {
            tick(&mut queue, &mut table, &mut holdings, &mut claimed);
            if !finish_one(&mut queue, &mut table, &mut holdings) {
                break;
            }
        }
        prop_assert_eq!(queue.items().count(), 0, "the queue drains completely");
        prop_assert!(holdings.is_empty());
        for (lane, ran) in &claimed {
            // Claims in a lane are a subsequence of its enqueue order.
            let order = &enqueued[lane];
            let mut cursor = order.iter();
            for id in ran {
                prop_assert!(cursor.any(|candidate| candidate == id), "{lane:?} reordered");
            }
        }
    }
}

fn command_for(lane: u8, steer: bool) -> EnqueueCommand {
    match lane {
        0 if steer => enqueue_steer("s"),
        0 => enqueue_turn("t"),
        1 => enqueue_command(),
        2 => enqueue_title("a"),
        _ => enqueue_title("b"),
    }
}

fn tick(
    queue: &mut WorkQueue,
    table: &mut hn_code_work_queue::ResourceTable,
    holdings: &mut HashMap<ItemId, Holding>,
    claimed: &mut BTreeMap<Lane, Vec<ItemId>>,
) {
    let schedule = queue.select_runnable(&[], table, &LaneLimits::default());
    for grant in schedule.grants() {
        let Contender::Item { item: id, lane } = &grant.contender else {
            continue;
        };
        let mutation = queue.claim(*id, master()).unwrap();
        queue.apply([mutation]);
        holdings.insert(*id, table.acquire_all(&grant.resources).unwrap());
        claimed.entry(lane.clone()).or_default().push(*id);
    }
}

fn finish_one(
    queue: &mut WorkQueue,
    table: &mut hn_code_work_queue::ResourceTable,
    holdings: &mut HashMap<ItemId, Holding>,
) -> bool {
    let running = queue
        .items()
        .find(|item| item.state().is_executing())
        .map(WorkItem::id);
    let Some(id) = running else {
        return false;
    };
    let mutations = queue
        .finish(id, FinishOutcome::Succeeded, master())
        .unwrap();
    queue.apply(mutations);
    table.release(holdings.remove(&id).unwrap());
    true
}
