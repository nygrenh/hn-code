//! Shared fixtures.

use hn_code_work_queue::{
    Actor, Attribution, BackgroundPayload, CommitMessage, Delivery, EnqueueCommand, Error,
    ErrorKind, ItemPayload, ItemRevision, ItemState, Lane, LaneKey, LanePosition, MessageContent,
    QueueConfig, QueueLimits, ResourceCapacity, ResourceSet, ResourceTable, TurnMessage,
    TurnOverrides, TurnPayload, WorkItem, WorkItemParts, WorkQueue, WorkspacePayload,
    admission_resources,
    re_exports::{DeviceId, ItemId, ProjectId, Timestamp, TurnId},
};

pub fn item(n: u8) -> ItemId {
    ItemId::from_bytes([n; 16])
}

pub fn turn(n: u8) -> TurnId {
    TurnId::from_bytes([n; 16])
}

pub fn project() -> ProjectId {
    ProjectId::from_bytes([0xaa; 16])
}

pub fn at(millis: i64) -> Timestamp {
    Timestamp::from_unix_millis(millis).unwrap()
}

pub fn master() -> Attribution {
    Attribution {
        by: Actor::Master,
        at: at(1_000),
    }
}

pub fn device() -> Attribution {
    Attribution {
        by: Actor::Device(DeviceId::from_bytes([7; 32])),
        at: at(2_000),
    }
}

pub fn message(text: &str) -> TurnMessage {
    TurnMessage::new(MessageContent::inline(text).unwrap(), Vec::new()).unwrap()
}

pub fn turn_payload(text: &str) -> ItemPayload {
    ItemPayload::Turn(TurnPayload::Turn(message(text)))
}

pub fn commit_payload() -> ItemPayload {
    ItemPayload::Workspace(WorkspacePayload::Commit {
        message: CommitMessage::new("save").unwrap(),
    })
}

pub fn title_payload() -> ItemPayload {
    ItemPayload::Background(BackgroundPayload::GenerateTitle { from_turn: turn(1) })
}

pub fn background(key: &str) -> Lane {
    Lane::Background(LaneKey::new(key).unwrap())
}

pub fn enqueue_turn(text: &str) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Turn,
        turn_payload(text),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap()
}

pub fn enqueue_steer(text: &str) -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Turn,
        turn_payload(text),
        TurnOverrides::default(),
        Delivery::Steer,
    )
    .unwrap()
}

pub fn enqueue_commit() -> EnqueueCommand {
    EnqueueCommand::new(
        Lane::Workspace,
        commit_payload(),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap()
}

pub fn enqueue_title(key: &str) -> EnqueueCommand {
    EnqueueCommand::new(
        background(key),
        title_payload(),
        TurnOverrides::default(),
        Delivery::NextTurn,
    )
    .unwrap()
}

pub fn config() -> QueueConfig {
    QueueConfig {
        project: project(),
        limits: QueueLimits::default(),
    }
}

pub fn limited_queue(limits: QueueLimits) -> WorkQueue {
    let config = QueueConfig {
        project: project(),
        limits,
    };
    WorkQueue::restore(config, Vec::new()).unwrap()
}

pub fn empty_queue() -> WorkQueue {
    limited_queue(QueueLimits::default())
}

/// A queue holding the commands, enqueued in order under ids 1, 2, 3...
pub fn queue_of(commands: &[EnqueueCommand]) -> WorkQueue {
    let mut queue = empty_queue();
    for (index, command) in commands.iter().enumerate() {
        add(&mut queue, u8::try_from(index + 1).unwrap(), command);
    }
    queue
}

pub fn add(queue: &mut WorkQueue, id: u8, command: &EnqueueCommand) {
    let mutation = queue.enqueue(item(id), command, device()).unwrap();
    queue.apply([mutation]);
}

pub fn claim(queue: &mut WorkQueue, id: u8) {
    let mutation = queue.claim(item(id), master()).unwrap();
    queue.apply([mutation]);
}

pub fn table() -> ResourceTable {
    table_with(8, 4, 16)
}

pub fn table_with(
    max_processes: u32,
    max_model_per_profile: u32,
    session_active: u32,
) -> ResourceTable {
    ResourceTable::new(ResourceCapacity {
        max_processes,
        max_model_per_profile,
        session_active,
    })
}

/// Parts of a valid queued item, for tests that restore rows.
pub fn parts(id: u8, lane: Lane, payload: ItemPayload, position: i64) -> WorkItemParts {
    let resources = admission_resources(&payload, project());
    parts_with(id, lane, payload, position, resources)
}

pub fn parts_with(
    id: u8,
    lane: Lane,
    payload: ItemPayload,
    position: i64,
    resources: ResourceSet,
) -> WorkItemParts {
    WorkItemParts {
        id: item(id),
        lane,
        payload,
        state: ItemState::Queued,
        position: LanePosition::new(position),
        delivery: Delivery::NextTurn,
        overrides: TurnOverrides::default(),
        retry_of: None,
        revision: ItemRevision::INITIAL,
        resources,
        submitted: device(),
        edited: None,
        claimed_at: None,
        cancel_requested_at: None,
        finished_at: None,
    }
}

pub fn queued_row(id: u8, lane: Lane, payload: ItemPayload, position: i64) -> WorkItem {
    WorkItem::try_from(parts(id, lane, payload, position)).unwrap()
}

pub fn running_row(id: u8, lane: Lane, payload: ItemPayload, position: i64) -> WorkItem {
    let mut row = parts(id, lane, payload, position);
    row.state = ItemState::Running;
    row.claimed_at = Some(at(1_500));
    WorkItem::try_from(row).unwrap()
}

/// Lane ids in position order.
pub fn lane_order(queue: &WorkQueue, lane: &Lane) -> Vec<ItemId> {
    queue
        .lane_items(lane)
        .iter()
        .map(|item| item.id())
        .collect()
}

pub fn expect_err<T: std::fmt::Debug>(result: Result<T, Error>) -> ErrorKind {
    result.unwrap_err().kind()
}
