# Master command queue

The master node holds one durable command queue shared across sessions; any
connected client can add, reorder, replace, or cancel queued items while a
single background worker claims and executes them one at a time, in order.
This lets multiple clients edit future work concurrently without racing each
other or the executing item. The FIFO is master-wide, so a busy session can
keep other sessions waiting; the worker does not currently provide per-session
fairness or independent execution lanes.

## Data model

The queue is SQLite-backed and separate from the immutable session event
log: queue items are mutable and bounded, while the event log stays the
durable history. Domain types and the persistence port trait live in
`crates/domain/session/src/queue/mod.rs`.

- `QueueItemId` — stable identity for one item.
- `QueueRevision` — per-item and per-queue monotonic revision, starting at 1;
  used as an optimistic-concurrency precondition on edits.
- `QueuePosition` — the ordering key; the total queue order is
  `(position, item_id)` (`crates/domain/session/src/queue/mod.rs:154`).
- `QueueChangeSequence` — cursor into the bounded queue change feed.
- `QueueLeaseFence` — fencing token for the worker's claim on a running item.

Item states (`QueueItemState`, `crates/domain/session/src/queue/mod.rs:419`):

```
Queued -> Running -> {Succeeded, Failed, Unknown}
Queued -> Cancelled
```

`Queued` is the only editable state. `Unknown` means a claim's lease expired
mid-execution and an external side effect could not be ruled out; such items
are never retried automatically (see Execution model below).

Payload kinds (`QueueItemPayload`, `crates/domain/session/src/queue/mod.rs:637`):

- `Message { content }` — produces the associated assistant response.
- `Execute(QueueExecutePayload)` — a validated argv execution request.
- `CreateCheckpoint { label }` — creates a named checkpoint after claim.
- `CompleteSession` — completes the session after claim.
- `SelectModelProfile { profile }` — switches the session model profile after claim.

### Bounded admission

Two constants cap how much unclaimed work the queue can hold
(`crates/domain/session/src/queue/mod.rs:17-19`):

- `MAX_QUEUE_WAITING_ITEMS = 1024` — max number of `Queued` items.
- `MAX_QUEUE_WAITING_PAYLOAD_BYTES = 8 MiB` — max aggregate payload bytes
  across `Queued` items.

Enforced on insert by the SQLite repository at
`crates/storage/session-sqlite/src/repository/queue.rs:440`; exceeding
either limit rejects the enqueue rather than growing the queue unboundedly.
Related per-payload size limits (message bytes, execute argument/env counts,
output budget, timeout) are defined alongside the state/payload types in the
same domain module.

## Client interaction

### Wire protocol

Clients submit and edit queue items through commands defined in
`crates/protocol/protocol/src/lib.rs`:

- `ListQueue` (`:846`) — bounded, cursor-paginated listing of queue items.
- `GetQueueItem` (`:854`) — payload-bearing detail for one item.
- `MoveQueueItem` (`:859`) — reposition by absolute `position`; legacy, kept
  for compatibility alongside the relative form.
- `MoveQueueItemRelative` (`:867`) — reposition via `WireQueueMoveAnchor`
  (`:609`): `Head`, `Tail`, `Before { item_id }`, `After { item_id }`.
- `ReplaceQueueItem` (`:876`) — replace a queued item's payload; the
  replacement's kind may differ from the original.
- `CancelQueueItem` (`:884`) — cancel a queued (not yet claimed) item.
- `ResumeQueue` (`ResumeQueueRequest`, `:891`) — resume the durable queue
  change feed after a disconnect, by change sequence cursor.

`MoveQueueItem`, `MoveQueueItemRelative`, `ReplaceQueueItem`, and
`CancelQueueItem` all take `expected_queue_revision` and
`expected_item_revision` preconditions, so a stale client gets a conflict
rather than silently clobbering a concurrent edit.

Access control is trust-only: any paired peer can view or mutate any other
peer's queue items, and the queue subscription broadcasts to every paired
peer. There is no per-item ACL; this is by design for the current
single-operator, single-trust-domain deployment.

Server responses:

- `QueueSnapshotResponse` (`:2637`) — a page of `ListQueue`, with the
  current `queue_revision` and a `cursor` for further pages.
- `QueueItemDetailResponse` (`:2649`) — reply to `GetQueueItem`.
- `QueueChangedResponse` (`:2664`) — correlated reply to an edit, and also
  broadcast unsolicited to every other connected client whenever the queue
  changes (enqueue, edit, claim, completion, or recovery).
- `QueueSyncResponse` (`:2677`) — bounded, ordered changes after a resumed
  cursor; `snapshot_required = true` tells the caller its cursor fell out of
  the retained feed and it must fall back to `ListQueue` instead of
  replaying history.

### CLI

The `tau-cli queue` subcommand (`crates/binaries/cli/src/command_args/mod.rs:141`,
`QueueCommand` at `:148`) wraps the wire commands: `list`, `watch`, `move`,
`replace-message`, `replace-execute`, `cancel`. Dispatch and rendering are in
`src/main.rs`.

## Concurrency and idempotency

Edits are applied through `apply_edit` / `apply_edit_idempotent`
(`crates/domain/session/src/queue/mod.rs:1339`, `:1381`) on the
`QueueRepository` port. Each edit:

- commits only when both `expected_queue_revision` and
  `expected_item_revision` match current state and the item is still
  `Queued` — otherwise it returns a typed conflict carrying the current
  revision/state so the caller can refresh and retry;
- increments the item and queue revisions and emits exactly one queue
  change, atomically with the state mutation.

`apply_edit_idempotent` additionally takes an `IdempotencyKey`
(`request_id` + `command_identity`,
`crates/domain/session/src/model/mod.rs:9`). A retried request with the same
key replays the original committed change instead of applying it twice; a
reused `request_id` with a different `command_identity` is a conflict. This
is backed by an edit-receipts table added in migration
`crates/storage/session-sqlite/migrations/0013_queue_edit_receipts.sql`,
which maps `request_id -> command_identity -> change_sequence`. Receipts are
bounded by the same retention as the change feed: whenever a queue change
prunes `queue_changes` below `QUEUE_CHANGE_RETENTION` (256), any receipt
pointing at a pruned `change_sequence` is deleted first, in the same
transaction (`record_queue_change`,
`crates/storage/session-sqlite/src/repository/queue.rs`). A retry old enough
to fall off the tail is simply treated as a fresh request.

`enqueue_or_load` (`crates/domain/session/src/queue/mod.rs:1300`) applies the
same idempotency pattern to submission: a repeated enqueue with the same key
returns the original item rather than inserting a duplicate.

## Execution model

A single master-wide background worker executes queue items one at a time, in
FIFO `(position, item_id)` order, regardless of their session. Driven by
`run_queue_worker`
(`crates/binaries/master/src/lib.rs:4516`):

1. Acquires a singleton durable worker lease (`acquire_worker`/`release_worker`
   on `QueueRepository`); only one live worker may claim work at a time.
   Renews the lease every polling turn and, during a long-running claim, on a
   concurrent heartbeat (`QUEUE_WORKER_POLL_INTERVAL = 250ms`,
   `QUEUE_WORKER_HEARTBEAT_INTERVAL = 5s`, `QUEUE_WORKER_HEARTBEAT_LEASE = 30s`
   in `crates/binaries/master/src/config.rs`). A master that dies without
   releasing the lease (e.g. `kill -9`)
   leaves it abandoned; once `QUEUE_WORKER_HEARTBEAT_LEASE` elapses with no
   renewal, the next `acquire_worker` call reclaims it automatically and logs
   a `warn!`. Item claims use their own, longer lease
   (`QUEUE_ITEM_CLAIM_LEASE = 10min`) covering the worst-case execution.
2. Recovers claims whose lease expired (`recover_expired_claims`) before
   claiming new work, so a crashed or restarted worker cannot strand items —
   a `Message` claim returns to `Queued` for retry, while an `Execute` claim
   moves to `Unknown` rather than being retried automatically, since a prior
   attempt may already have run.
3. Claims the next `Queued` item (`claim_next`, smallest `(position,
item_id)`), transitions it to `Running`, and broadcasts the change.
4. Executes it via `execute_queue_claim` (`:4648`), dispatching on payload
   kind (message, execute, checkpoint, complete-session, select-model-profile).
5. Records the terminal outcome via `complete_claim`, fenced by the claim's
   `QueueLeaseFence` so a superseded or expired claim cannot commit a stale
   result. On an execution error, the item is marked `Unknown` instead of
   retried, matching the crash-recovery policy above.
6. Broadcasts the resulting `QueueChangedResponse` to all connected clients
   and loops; when no item is queued, it waits on a notify signal or the
   poll interval, whichever comes first.

The queue is unconditionally enabled at master startup — no flag or env var
gates it. `run_master_with_shutdown` (`:1363`) wires the real queue
repository into the endpoint via `with_queue_repository`
(`:2322`, sets `queue_enabled = true`) before the transport listener binds.

## Extending the feature

- New payload kinds: add a domain variant in
  `crates/domain/session/src/queue/mod.rs`, a matching `WireQueueItemPayload`
  variant and `TryFrom` conversion in `crates/protocol/protocol/src/lib.rs`,
  and a dispatch arm in `execute_queue_claim`
  (`crates/binaries/master/src/lib.rs:4648`).
- New edit operations: extend `QueueEditOperation` in the domain queue
  module, add a wire `Command` variant with revision preconditions, and wire
  it through `apply_edit_idempotent`.
- Keep edits idempotent: any new mutating command should carry a
  `request_id` and go through the idempotency-key path rather than a bare
  `apply_edit`, to stay safe under client retry.
