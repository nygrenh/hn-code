//! Composes one [`SessionCommit`], projecting each event as it is added.
use crate::prelude::*;

use std::collections::{BTreeMap, BTreeSet};

use event_log::ChainHead;
use event_records::{
    ArgsContent, BlobRef, ChainLink, Content, DiffSummary, EncodedRecord, EventBody, EventRecord,
    EventSeq, RecordMeta, ReplayBody, ReplayContent, ResultContent, SeenFilesUpdate, ToolResult,
};
use id_base::{AttemptId, EventId, ItemId};
use time_base::Timestamp;
use work_queue::{
    Actor, AttemptAction, AttemptState, ExecutionAttempt, ItemPayload, MessageContent,
    QueueChangeKind, QueueMutation, StateKind, TurnMessage, TurnPayload, WorkItem,
};

use crate::{
    AttemptChange, BlobHold, BlobHolder, BlobRegistration, IdempotencyRecord, NewEvent,
    OpenSummary, PlannedCommit, ProjectionDelta, QueueWrite, RootPlace, RootSeed, Session,
    SessionLimit, StopTargetRecord,
    convert::{actor_to_record, record_error},
    project,
    status::next_error_mark,
};

/// The events that anchor a work item's `claim_seq` and `terminal_seq`.
#[derive(Clone, Copy, Debug, Default)]
struct Anchors {
    claim: Option<EventSeq>,
    terminal: Option<EventSeq>,
}

/// Builds one transaction against a copy of the aggregate.
///
/// Add events first, then the queue changes they go with. `finish` checks the commit
/// as a whole, so an incomplete composition never reaches the store.
#[derive(Debug)]
pub struct CommitBuilder<'s> {
    pub(super) base: &'s Session,
    pub(super) next: Session,
    pub(super) at: Timestamp,
    pub(super) events: Vec<NewEvent>,
    pub(super) typed: Vec<SessionEvent>,
    pub(super) projection: ProjectionDelta,
    pub(super) queue: Vec<QueueMutation>,
    anchors: BTreeMap<ItemId, Anchors>,
    /// The state the item of an ended summary command must reach.
    pub(super) summary_ends: BTreeMap<ItemId, StateKind>,
    pub(super) stop_targets: Vec<StopTargetRecord>,
    pub(super) attempts: Vec<AttemptChange>,
    pub(super) finished_attempts: BTreeSet<AttemptId>,
    pub(super) blobs: Vec<BlobRegistration>,
    pub(super) blob_holds: Vec<BlobHold>,
    pub(super) blob_releases: Vec<BlobHold>,
    pub(super) idempotency: Option<IdempotencyRecord>,
}

impl<'s> CommitBuilder<'s> {
    pub(crate) fn new(base: &'s Session, at: Timestamp) -> Self {
        Self {
            base,
            next: base.clone(),
            at,
            events: Vec::new(),
            typed: Vec::new(),
            projection: ProjectionDelta::default(),
            queue: Vec::new(),
            anchors: BTreeMap::new(),
            summary_ends: BTreeMap::new(),
            stop_targets: Vec::new(),
            attempts: Vec::new(),
            finished_attempts: BTreeSet::new(),
            blobs: Vec::new(),
            blob_holds: Vec::new(),
            blob_releases: Vec::new(),
            idempotency: None,
        }
    }

    /// Returns the aggregate as the commit has left it so far.
    pub const fn session(&self) -> &Session {
        &self.next
    }

    /// Returns the commit time.
    pub const fn at(&self) -> Timestamp {
        self.at
    }

    /// Encodes, validates and projects one event.
    ///
    /// Its blobs, its attempt row and its item anchors are recorded automatically.
    ///
    /// # Errors
    ///
    /// Every `project` error, [`ErrorKind::LimitExceeded`] for an oversized event and
    /// [`ErrorKind::Validation`] for `Recovered` after
    /// the first event. The builder is unchanged by an `Err`.
    pub fn event(
        &mut self,
        id: EventId,
        actor: Actor,
        event: impl Into<SessionEvent>,
    ) -> Result<EventSeq, Error> {
        let event = event.into();
        self.check_write(&event)?;
        let turn_id = event.turn_id();
        let body = EventBody::try_from(event.clone())?;
        let key = self.next.state.key();
        let link = match &self.next.head {
            None => ChainLink::genesis(key.session_id),
            Some(head) => head.next_link().map_err(|source| {
                session_err!(
                    Corrupt {
                        entity: SessionEntity::Event,
                        detail: "sequence"
                    },
                    "event sequence overflowed",
                    source
                )
            })?,
        };
        let meta = RecordMeta {
            event_id: id,
            occurred_at: self.at,
            actor: actor_to_record(actor),
        };
        let record = EventRecord::new(link, meta, &body).map_err(record_error)?;
        let encoded = EncodedRecord::encode(record).map_err(record_error)?;
        let delta = project(&self.next.state, encoded.record())?;
        let seq = encoded.record().seq();
        self.track(&event, seq);
        self.next.state.apply(&delta);
        self.next.head = Some(ChainHead::from_trusted(key.session_id, seq, encoded.hash()));
        self.projection.merge(delta);
        self.events.push(NewEvent {
            record: encoded,
            turn_id,
        });
        self.typed.push(event);
        Ok(seq)
    }

    /// Adds a queue change planned by the session's [`WorkQueue`](work_queue::WorkQueue).
    ///
    /// Plan it from [`session`](Self::session)`.queue()` so that it sees earlier changes.
    pub fn queue(&mut self, mutation: QueueMutation) {
        let item = mutation.item();
        let change = mutation.change();
        let holder = BlobHolder::Item(item.id());
        if matches!(
            change,
            QueueChangeKind::Enqueued | QueueChangeKind::Replaced
        ) {
            let new = payload_digests(item.payload());
            if let Some(old) = self.next.queue.item(item.id()) {
                for digest in payload_digests(old.payload()) {
                    if !new.contains(&digest) {
                        self.blob_releases.push(BlobHold { digest, holder });
                    }
                }
            }
            self.blob_holds
                .extend(new.into_iter().map(|digest| BlobHold { digest, holder }));
        }
        self.next.mark = next_error_mark(self.next.mark, &mutation);
        self.next.queue.apply([mutation.clone()]);
        self.queue.push(mutation);
    }

    /// Adds several queue changes in order.
    pub fn queue_all(&mut self, mutations: impl IntoIterator<Item = QueueMutation>) {
        for mutation in mutations {
            self.queue(mutation);
        }
    }

    /// Registers an adopted upload in `blobs`.
    pub fn register_blob(&mut self, blob: &BlobRef) {
        self.blobs.push(BlobRegistration {
            digest: blob.digest,
            size: blob.size,
            at: self.at,
        });
    }

    /// Adds `stop_targets` rows.
    pub fn stop_targets(&mut self, stop_item: ItemId, targets: &[work_queue::StopTarget]) {
        self.stop_targets
            .extend(targets.iter().map(|target| StopTargetRecord {
                stop_item,
                target_item: target.item,
                prior: target.prior,
                result: target.result,
            }));
    }

    /// Inserts a started attempt.
    fn attempt_started(&mut self, attempt: ExecutionAttempt) {
        self.attempts.push(AttemptChange::Started {
            attempt,
            at: self.at,
        });
    }

    /// Finishes an attempt; a repeated id is ignored.
    pub(crate) fn attempt_finished(&mut self, id: AttemptId) {
        if self.finished_attempts.insert(id) {
            self.attempts
                .push(AttemptChange::Finished { id, at: self.at });
        }
    }

    /// Adds the command's idempotency row.
    pub fn idempotency(&mut self, record: IdempotencyRecord) {
        self.idempotency = Some(record);
    }

    fn check_write(&self, event: &SessionEvent) -> Result<(), Error> {
        match event {
            SessionEvent::Recovered(_) if !self.events.is_empty() => {
                Err(crate::failure::violated(ValidationRule::MisplacedRecovered))
            }
            _ => Ok(()),
        }
    }

    /// Records that a command's run ends now, and returns its item.
    fn command_ended(&mut self, state: StateKind) -> Option<ItemId> {
        let open = self.next.state.open_summary();
        let item = open.filter(OpenSummary::is_command)?.item_id;
        self.summary_ends.insert(item, state);
        Some(item)
    }

    /// Records what `event` implies, against the state before it applies.
    fn track(&mut self, event: &SessionEvent, seq: EventSeq) {
        let state = &self.next.state;
        let running_item = state.running().map(|running| running.item_id());
        let mut started: Option<ExecutionAttempt> = None;
        let mut finished: Option<AttemptId> = None;
        let mut claim: Option<ItemId> = None;
        let mut terminal: Option<ItemId> = None;
        match event {
            SessionEvent::TurnStarted(event) => claim = Some(event.item_id),
            SessionEvent::TurnFinished(event) => {
                terminal = state.tree().turn(event.turn_id).map(|turn| turn.item_id);
            }
            SessionEvent::PolicySet(event) => {
                claim = event.item_id;
                terminal = event.item_id;
            }
            SessionEvent::ActiveBranchSet(event) => {
                claim = event.item_id;
                terminal = event.item_id;
            }
            SessionEvent::ContextRootSelected(event) => {
                claim = Some(event.item_id);
                terminal = Some(event.item_id);
            }
            SessionEvent::ContextSummaryStarted(event) => {
                claim = matches!(event.place, RootPlace::AfterTurn(_)).then_some(event.item_id);
            }
            SessionEvent::ContextSummaryFailed(event) => {
                terminal = self.command_ended(event.failure.item_state());
            }
            SessionEvent::ContextRootCreated(_) => {
                terminal = self.command_ended(StateKind::Succeeded);
            }
            SessionEvent::TitleSet(event) => terminal = event.item_id,
            SessionEvent::StopRequested(event) => terminal = Some(event.stop_item_id),
            SessionEvent::ToolCallStarted(event) => {
                started = running_item.map(|item| ExecutionAttempt {
                    id: event.attempt_id,
                    item,
                    action: AttemptAction::Tool(event.tool_call_id),
                    state: AttemptState::Started,
                });
            }
            SessionEvent::ToolCallCompleted(event) => {
                finished = state
                    .running()
                    .and_then(|running| running.tools().get(&event.tool_call_id))
                    .and_then(|tool| tool.attempt);
            }
            SessionEvent::WorkspaceActionStarted(event) => {
                claim = Some(event.item_id);
                started = Some(ExecutionAttempt {
                    id: event.attempt_id,
                    item: event.item_id,
                    action: AttemptAction::WorkspaceAction,
                    state: AttemptState::Started,
                });
            }
            SessionEvent::WorkspaceActionFinished(event) => {
                terminal = Some(event.item_id);
                finished = state.open_action(event.item_id).map(|open| open.attempt);
            }
            _ => {}
        }
        if let Some(item) = claim {
            self.anchors.entry(item).or_default().claim = Some(seq);
        }
        if let Some(item) = terminal {
            self.anchors.entry(item).or_default().terminal = Some(seq);
        }
        if let Some(attempt) = started {
            self.attempt_started(attempt);
        }
        if let Some(id) = finished {
            self.attempt_finished(id);
        }
        for blob in event_blobs(event) {
            self.register_blob(blob);
            self.blob_holds.push(BlobHold {
                digest: blob.digest,
                holder: BlobHolder::Event(seq),
            });
        }
    }

    pub(super) fn writes(&self) -> Vec<QueueWrite> {
        self.queue
            .iter()
            .map(|mutation| {
                let anchors = self
                    .anchors
                    .get(&mutation.item().id())
                    .copied()
                    .unwrap_or_default();
                QueueWrite {
                    mutation: mutation.clone(),
                    claim_seq: anchors
                        .claim
                        .filter(|_| mutation.change() == QueueChangeKind::Claimed),
                    terminal_seq: anchors
                        .terminal
                        .filter(|_| mutation.item().state().is_terminal()),
                }
            })
            .collect()
    }

    /// Checks the whole commit and produces it with the next aggregate.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Validation`] for a missing follow-up, an event naming an unknown item,
    /// a steer or completion half (S3-3 §3.5 invariant), a Stop's target rows, or an empty
    /// commit. Nothing was written anywhere.
    pub fn finish(self) -> Result<PlannedCommit, Error> {
        self.check()?;
        self.into_planned()
    }

    pub(super) fn item_known(&self, item: ItemId) -> bool {
        self.base.queue.item(item).is_some() || self.queue.iter().any(|m| m.item().id() == item)
    }

    pub(super) fn base_item(&self, item: ItemId) -> Option<&WorkItem> {
        self.base.queue.item(item)
    }
}

fn message_digests(message: &TurnMessage, digests: &mut Vec<integrity_base::BlobDigest>) {
    if let MessageContent::Blob { digest, .. } = message.content() {
        digests.push(*digest);
    }
    digests.extend(
        message
            .attachments()
            .iter()
            .map(|attachment| attachment.digest),
    );
}

/// Returns the blobs a queue payload names.
fn payload_digests(payload: &ItemPayload) -> Vec<integrity_base::BlobDigest> {
    let mut digests = Vec::new();
    if let ItemPayload::Turn(
        TurnPayload::Turn(message) | TurnPayload::EditAndResend { message, .. },
    ) = payload
    {
        message_digests(message, &mut digests);
    }
    digests
}

/// Returns the blobs an event names.
fn event_blobs(event: &SessionEvent) -> Vec<&BlobRef> {
    let mut blobs: Vec<&BlobRef> = Vec::new();
    match event {
        SessionEvent::UserMessage(event) => {
            push_content(&event.content, &mut blobs);
            blobs.extend(event.attachments.iter().map(|attachment| &attachment.blob));
        }
        SessionEvent::SteerDelivered(event) => {
            push_content(&event.content, &mut blobs);
            blobs.extend(event.attachments.iter().map(|attachment| &attachment.blob));
        }
        SessionEvent::ContextRootCreated(event) => {
            if let RootSeed::Summary { text, .. } = &event.root.seed {
                push_content(text, &mut blobs);
            }
        }
        SessionEvent::BlockCompleted(event) => push_content(&event.content, &mut blobs),
        SessionEvent::ToolCallRequested(event) => {
            if let ArgsContent::Blob { blob, .. } = &event.args {
                blobs.push(blob);
            }
        }
        SessionEvent::ToolCallCompleted(event) => {
            blobs.extend(event.output.iter());
            blobs.extend(event.store_manifest.iter());
            if let SeenFilesUpdate::Stored(blob) = &event.seen_files {
                blobs.push(blob);
            }
            if let Some(ToolResult {
                fields: ResultContent::Blob(blob),
                ..
            }) = &event.result
            {
                blobs.push(blob);
            }
            push_diff(event.diff.as_ref(), &mut blobs);
        }
        SessionEvent::ApprovalRequested(event) => {
            blobs.extend(event.args.iter());
            push_diff(event.proposed_diff.as_ref(), &mut blobs);
        }
        SessionEvent::ModelCallCompleted(event) => {
            if let Some(ReplayContent {
                body: ReplayBody::Blob(blob),
                ..
            }) = &event.replay
            {
                blobs.push(blob);
            }
        }
        SessionEvent::WorkspaceActionFinished(event) => blobs.extend(event.output.iter()),
        SessionEvent::TurnFinished(event) => push_diff(event.changes.as_ref(), &mut blobs),
        _ => {}
    }
    blobs
}

fn push_content<'a>(content: &'a Content, blobs: &mut Vec<&'a BlobRef>) {
    if let Content::Blob { blob, .. } = content {
        blobs.push(blob);
    }
}

fn push_diff<'a>(diff: Option<&'a DiffSummary>, blobs: &mut Vec<&'a BlobRef>) {
    if let Some(diff) = diff {
        blobs.push(&diff.blob);
    }
}
