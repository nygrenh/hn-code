//! One master: connection lifecycle, heartbeat, and sending what is due.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use id_base::{MasterId, SessionId};
use protocol::{
    Capability, ClientBody, ClientInfo, CodecName, Corr, FrameHeaderParts, Goodbye, GoodbyeReason,
    Hello, LimitsW, Ping, ProtocolRange, StaticPub, SubId, WireCodec,
};

use crate::attention::AttentionProjection;
use crate::catalog::CatalogProjection;
use crate::config::ClientConfig;
use crate::correlation::{CorrTable, Pending, Purpose};
use crate::machine::{ConnectionId, OutboundFrame, TransportEvent};
use crate::outbox::Outbox;
use crate::ports::{CachedRecord, Clock, Entropy, MasterState as Standing};
use crate::queue::QueueModel;
use crate::session::SessionModel;
use crate::store::StoreWrite;
use crate::subscriptions::{SubTable, Target, Wanted};
use crate::view::{
    AttentionView, ClientEvent, ConnectionView, DeltaPreference, DeviceView, Fetch, FollowMode,
    IntentFailure, IntentId, IntentStatus, MasterPhase, MasterSpec, Mutation, OutboxRow,
    PairingTicket, ProtocolViolation, QueueView, Remote, RemoteSource, RequestViews, SessionChange,
    SessionListView, SessionView, SyncState,
};

mod ahead;
mod frames;
mod intents;
mod outbox;
mod pump;
mod queue;
mod store;

/// What one `handle` call works with.
pub(crate) struct Ctx<'a> {
    pub(crate) now: Instant,
    pub(crate) config: &'a ClientConfig,
    pub(crate) entropy: &'a mut dyn Entropy,
    pub(crate) clock: &'a mut dyn Clock,
    pub(crate) next_conn: &'a mut u64,
    pub(crate) requests: &'a mut Arc<RequestViews>,
    pub(crate) effects: &'a mut Vec<Effect>,
}

impl Ctx<'_> {
    pub(crate) fn emit(&mut self, event: ClientEvent) {
        if let ClientEvent::Connection { master, phase } = &event {
            match phase {
                MasterPhase::Revoked => Arc::make_mut(self.requests).forget_reads(*master),
                MasterPhase::Ready => {}
                MasterPhase::Disconnected
                | MasterPhase::Connecting
                | MasterPhase::Handshaking
                | MasterPhase::Negotiating
                | MasterPhase::PairingRequired
                | MasterPhase::Pairing
                | MasterPhase::Backoff { .. }
                | MasterPhase::VersionMismatch { .. }
                | MasterPhase::WrongMaster => Arc::make_mut(self.requests).disconnected(*master),
            }
        }
        self.effects.push(Effect::Emit(event));
    }

    pub(crate) fn intent(&mut self, id: IntentId, status: IntentStatus) {
        let action = self.requests.action(id).map(Arc::new);
        Arc::make_mut(self.requests).apply(id, &status);
        self.emit(ClientEvent::Intent { id, status, action });
    }

    pub(crate) fn persist(&mut self, write: StoreWrite) {
        self.effects.push(Effect::Persist(write));
    }
}

/// What `Welcome` and `Paired` settled for the current connection.
#[derive(Debug)]
pub(crate) struct Negotiated {
    pub(crate) codec: WireCodec,
    pub(crate) limits: LimitsW,
    pub(crate) capabilities: Vec<Capability>,
}

#[derive(Debug)]
pub(crate) struct MasterState {
    id: MasterId,
    label: String,
    endpoints: Vec<String>,
    phase: MasterPhase,
    conn: Option<ConnectionId>,
    ticket: Option<PairingTicket>,
    negotiated: Option<Negotiated>,
    device: Option<DeviceView>,
    master_name: Option<String>,
    corr: CorrTable,
    subs: SubTable,
    outbox: Outbox,
    catalog: CatalogProjection,
    attention: AttentionProjection,
    sessions: BTreeMap<SessionId, SessionModel>,
    queues: BTreeMap<SessionId, QueueModel>,
    /// Verified records from the cache, projected when the session opens.
    cached_sessions: BTreeMap<SessionId, Vec<CachedRecord>>,
    phase_deadline: Option<Instant>,
    next_ping: Option<Instant>,
    liveness_deadline: Option<Instant>,
    ping_nonce: u64,
    backoff_attempt: u32,
}

impl MasterState {
    pub(crate) fn new(spec: MasterSpec, config: &ClientConfig) -> Self {
        let mut subs = SubTable::new();
        subs.want(
            Target::SessionList,
            Wanted::new(DeltaPreference::Off, FollowMode::Live),
        );
        let phase = match spec.state {
            Standing::Active => MasterPhase::Disconnected,
            Standing::Revoked => MasterPhase::Revoked,
        };
        Self {
            id: spec.id,
            label: spec.label,
            endpoints: spec.endpoints,
            phase,
            conn: None,
            ticket: spec.ticket,
            negotiated: None,
            device: None,
            master_name: None,
            corr: CorrTable::new(),
            subs,
            outbox: Outbox::new(config.max_outbox),
            catalog: CatalogProjection::default(),
            attention: AttentionProjection::default(),
            sessions: BTreeMap::new(),
            queues: BTreeMap::new(),
            cached_sessions: BTreeMap::new(),
            phase_deadline: None,
            next_ping: None,
            liveness_deadline: None,
            ping_nonce: 0,
            backoff_attempt: 0,
        }
    }

    pub(crate) fn connection_view(&self) -> ConnectionView {
        ConnectionView {
            master: self.id,
            label: self.label.clone(),
            master_name: self.master_name.clone(),
            phase: self.phase,
            device: self.device.clone(),
            capabilities: self
                .negotiated
                .as_ref()
                .map_or_else(Vec::new, |negotiated| {
                    negotiated
                        .capabilities
                        .iter()
                        .map(|capability| capability.as_str().to_owned())
                        .collect()
                }),
            max_blob_chunk: self
                .negotiated
                .as_ref()
                .map(|negotiated| negotiated.limits.max_blob_chunk),
        }
    }

    /// The catalog with this client's unconfirmed lifecycle changes laid over it.
    pub(crate) fn session_list(&self) -> SessionListView {
        let mut view = self.catalog.view();
        for entry in self.outbox.entries() {
            if entry.state() == crate::view::OutboxState::Conflict {
                continue;
            }
            match &entry.mutation {
                Mutation::UpdateProject { project, name, .. } => {
                    if let Some(row) = view.projects.iter_mut().find(|row| row.id == *project)
                        && let Some(name) = name
                    {
                        row.name.clone_from(name);
                    }
                    continue;
                }
                Mutation::ArchiveProject { project } => {
                    if let Some(row) = view.projects.iter_mut().find(|row| row.id == *project) {
                        row.archived = true;
                    }
                    continue;
                }
                Mutation::UnarchiveProject { project, .. } => {
                    if let Some(row) = view.projects.iter_mut().find(|row| row.id == *project) {
                        row.archived = false;
                    }
                    continue;
                }
                Mutation::RegisterProject { .. }
                | Mutation::CreateSession { .. }
                | Mutation::RenameSession { .. }
                | Mutation::ArchiveSession { .. }
                | Mutation::UnarchiveSession { .. }
                | Mutation::DeleteSession { .. }
                | Mutation::SendTurn { .. }
                | Mutation::Regenerate { .. }
                | Mutation::EditAndResend { .. }
                | Mutation::Retry { .. }
                | Mutation::SetActiveBranch { .. }
                | Mutation::Summarise { .. }
                | Mutation::SelectContextRoot { .. }
                | Mutation::SetPolicy { .. }
                | Mutation::GenerateTitle { .. }
                | Mutation::MoveQueueItem { .. }
                | Mutation::ReplaceQueueItem { .. }
                | Mutation::SetQueueItemOptions { .. }
                | Mutation::CancelQueueItem { .. }
                | Mutation::Stop { .. }
                | Mutation::AddProfile { .. }
                | Mutation::UpdateProfile { .. }
                | Mutation::SetProfileSecret { .. }
                | Mutation::RespondApproval { .. }
                | Mutation::RespondPlan { .. }
                | Mutation::RespondSummaryChoice { .. }
                | Mutation::Execute { .. }
                | Mutation::CreateInvite { .. }
                | Mutation::RevokeInvite { .. }
                | Mutation::RenameDevice { .. }
                | Mutation::RevokeDevice { .. } => {}
            }
            let Some(session) = entry.mutation.session() else {
                continue;
            };
            let row = view.sessions.iter_mut().find(|row| *row.id.id() == session);
            match (&entry.mutation, row) {
                (Mutation::ArchiveSession { .. }, Some(row)) => row.archived = true,
                (Mutation::UnarchiveSession { .. }, Some(row)) => {
                    row.archived = false;
                }
                (Mutation::RenameSession { title, .. }, Some(row)) => {
                    row.title.clone_from(title);
                    row.title_source = crate::view::TitleSource::User;
                }
                (Mutation::DeleteSession { .. }, Some(_)) => {
                    view.sessions.retain(|row| *row.id.id() != session);
                }
                (
                    Mutation::ArchiveSession { .. }
                    | Mutation::DeleteSession { .. }
                    | Mutation::RenameSession { .. }
                    | Mutation::UnarchiveSession { .. },
                    None,
                )
                | (Mutation::RegisterProject { .. }, _)
                | (Mutation::UpdateProject { .. }, _)
                | (Mutation::ArchiveProject { .. }, _)
                | (Mutation::UnarchiveProject { .. }, _)
                | (Mutation::CreateSession { .. }, _)
                | (Mutation::SendTurn { .. }, _)
                | (Mutation::Regenerate { .. }, _)
                | (Mutation::EditAndResend { .. }, _)
                | (Mutation::Retry { .. }, _)
                | (Mutation::SetActiveBranch { .. }, _)
                | (Mutation::Summarise { .. }, _)
                | (Mutation::SelectContextRoot { .. }, _)
                | (Mutation::SetPolicy { .. }, _)
                | (Mutation::GenerateTitle { .. }, _)
                | (Mutation::MoveQueueItem { .. }, _)
                | (Mutation::ReplaceQueueItem { .. }, _)
                | (Mutation::SetQueueItemOptions { .. }, _)
                | (Mutation::CancelQueueItem { .. }, _)
                | (Mutation::Stop { .. }, _)
                | (Mutation::AddProfile { .. }, _)
                | (Mutation::UpdateProfile { .. }, _)
                | (Mutation::SetProfileSecret { .. }, _)
                | (Mutation::RespondApproval { .. }, _)
                | (Mutation::RespondPlan { .. }, _)
                | (Mutation::RespondSummaryChoice { .. }, _)
                | (Mutation::Execute { .. }, _)
                | (Mutation::CreateInvite { .. }, _)
                | (Mutation::RevokeInvite { .. }, _)
                | (Mutation::RenameDevice { .. }, _)
                | (Mutation::RevokeDevice { .. }, _) => {}
            }
        }
        view
    }

    pub(crate) fn session_list_fetch(&self) -> Fetch {
        self.feed_fetch(self.catalog.fetch())
    }

    pub(crate) fn queue_remote(&self, session: SessionId) -> Remote<QueueView> {
        let Some(model) = self.queues.get(&session) else {
            return Remote::default();
        };
        let value = self.queue_view(session);
        let source = if value.as_ref().is_some_and(|queue| queue.loaded)
            && (self.phase != MasterPhase::Ready || !matches!(model.fetch(), Fetch::Idle))
        {
            RemoteSource::Cache
        } else {
            RemoteSource::Live
        };
        Remote {
            value,
            fetch: self.feed_fetch(model.fetch()),
            source,
        }
    }

    fn feed_fetch(&self, fetch: &Fetch) -> Fetch {
        let offline = match self.phase {
            MasterPhase::Revoked
            | MasterPhase::WrongMaster
            | MasterPhase::VersionMismatch { .. } => {
                return Fetch::Failed(IntentFailure::MasterUnavailable);
            }
            MasterPhase::Ready => return fetch.clone(),
            MasterPhase::Disconnected | MasterPhase::PairingRequired => {
                Fetch::Failed(IntentFailure::NotConnected)
            }
            MasterPhase::Connecting
            | MasterPhase::Handshaking
            | MasterPhase::Negotiating
            | MasterPhase::Pairing
            | MasterPhase::Backoff { .. } => Fetch::InFlight,
        };
        match fetch {
            Fetch::Failed(_) => fetch.clone(),
            Fetch::Idle | Fetch::InFlight => offline,
        }
    }

    fn fail_feed(&mut self, target: Target, failure: IntentFailure) {
        match target {
            Target::SessionList => self.catalog.fetch_failed(failure),
            Target::Queue(session) => {
                if let Some(model) = self.queues.get_mut(&session) {
                    model.fetch_failed(failure);
                }
            }
            Target::Session(_) | Target::Attention => {}
        }
    }

    pub(crate) fn queue(&self, session: SessionId) -> Option<QueueView> {
        self.queue_view(session)
    }

    pub(crate) fn attention(&self) -> AttentionView {
        self.attention.view(self.subs.is_wanted(Target::Attention))
    }

    pub(crate) fn session(&self, session: SessionId) -> Option<&SessionView> {
        self.sessions.get(&session).map(SessionModel::view)
    }

    pub(crate) fn outbox_rows(&self) -> Vec<OutboxRow> {
        self.outbox.rows()
    }

    pub(crate) fn kept_record(&self, session: SessionId, seq: u64) -> Option<&[u8]> {
        self.sessions.get(&session)?.kept_bytes(seq)
    }

    pub(crate) fn next_deadline(&self, now: Instant) -> Option<Instant> {
        let backoff = match self.phase {
            MasterPhase::Backoff { until } => Some(until),
            MasterPhase::Disconnected
            | MasterPhase::Connecting
            | MasterPhase::Handshaking
            | MasterPhase::Negotiating
            | MasterPhase::PairingRequired
            | MasterPhase::Pairing
            | MasterPhase::Ready
            | MasterPhase::Revoked
            | MasterPhase::VersionMismatch { .. }
            | MasterPhase::WrongMaster => None,
        };
        // Retries only run while connected; other phases wake for their own deadline.
        let ready = self.phase == MasterPhase::Ready;
        [
            backoff,
            self.phase_deadline,
            self.next_ping,
            self.liveness_deadline,
            self.corr.next_deadline(),
            self.outbox.next_retry(now).filter(|_| ready),
            self.subs.next_retry(now).filter(|_| ready),
        ]
        .into_iter()
        .flatten()
        .min()
    }

    fn set_phase(&mut self, ctx: &mut Ctx<'_>, phase: MasterPhase) {
        if self.phase != phase {
            self.phase = phase;
            ctx.emit(ClientEvent::Connection {
                master: self.id,
                phase,
            });
        }
    }

    /// Opens a connection unless one is under way or the phase forbids it.
    pub(crate) fn connect(&mut self, ctx: &mut Ctx<'_>) {
        if self.conn.is_some() || self.phase.is_terminal() {
            return;
        }
        let conn = ConnectionId::new(*ctx.next_conn);
        *ctx.next_conn = ctx.next_conn.saturating_add(1);
        self.conn = Some(conn);
        self.phase_deadline = Some(ctx.now + ctx.config.connect_deadline);
        self.set_phase(ctx, MasterPhase::Connecting);
        ctx.effects.push(Effect::Connect {
            master: self.id,
            conn,
            endpoints: self.endpoints.clone(),
        });
    }

    pub(crate) fn on_transport(
        &mut self,
        ctx: &mut Ctx<'_>,
        conn: ConnectionId,
        event: TransportEvent,
    ) {
        if self.conn != Some(conn) {
            return;
        }
        match event {
            TransportEvent::Connected => {
                if self.phase == MasterPhase::Connecting {
                    self.phase_deadline = Some(ctx.now + ctx.config.connect_deadline);
                    self.set_phase(ctx, MasterPhase::Handshaking);
                }
            }
            TransportEvent::Closed | TransportEvent::Failed => {
                self.connection_ended(ctx, None);
            }
        }
    }

    pub(crate) fn on_handshake(&mut self, ctx: &mut Ctx<'_>, conn: ConnectionId, peer: StaticPub) {
        if self.conn != Some(conn) || self.phase != MasterPhase::Handshaking {
            return;
        }
        if MasterId::from_static_pub(peer.as_bytes()) != self.id {
            self.enter_terminal(ctx, MasterPhase::WrongMaster);
            return;
        }
        let hello = Hello {
            protocol: ProtocolRange::V10,
            codecs: ctx
                .config
                .codecs
                .iter()
                .map(|codec| CodecName::from(*codec))
                .collect(),
            master_id: self.id,
            client: ClientInfo {
                kind: ctx.config.client_kind.clone(),
                name: ctx.config.client_name.clone(),
                build: ctx.config.client_build.clone(),
            },
            capabilities: vec![Capability::new(Capability::DELTAS)],
            idle_ms: ctx.config.idle_ms,
            ext: protocol::BootstrapExt::default(),
        };
        self.phase_deadline = Some(ctx.now + ctx.config.connect_deadline);
        self.set_phase(ctx, MasterPhase::Negotiating);
        self.send_raw(ctx, FrameHeaderParts::default(), ClientBody::Hello(hello));
    }

    /// Pushes a frame of the current connection.
    fn send_raw(&self, ctx: &mut Ctx<'_>, parts: FrameHeaderParts, body: ClientBody) {
        if let Some(conn) = self.conn {
            ctx.effects.push(Effect::Send {
                master: self.id,
                conn,
                frame: OutboundFrame { parts, body },
            });
        }
    }

    /// Sends a request and records which reply it expects.
    fn send_request(
        &mut self,
        ctx: &mut Ctx<'_>,
        purpose: Purpose,
        sub: SubId,
        deadline: Duration,
        body: ClientBody,
    ) -> Corr {
        // Every kind sent here is a request and declares its response.
        let expected = body.kind().info().and_then(|info| info.response);
        let corr = self.corr.insert(Pending {
            expected: expected.unwrap_or(protocol::Kind::ERROR),
            purpose,
            deadline: ctx.now + deadline,
            bound: crate::correlation::BoundRead::from_body(&body),
        });
        let parts = FrameHeaderParts {
            corr,
            sub,
            ..FrameHeaderParts::default()
        };
        self.send_raw(ctx, parts, body);
        corr
    }

    /// Ends the current connection from our side and retries after a backoff.
    pub(crate) fn fail_connection(&mut self, ctx: &mut Ctx<'_>, retry_after: Option<Duration>) {
        if let Some(conn) = self.conn {
            ctx.effects.push(Effect::Disconnect {
                master: self.id,
                conn,
            });
        }
        self.connection_ended(ctx, retry_after);
    }

    /// Everything tied to the connection dies; what is wanted stays wanted.
    fn connection_ended(&mut self, ctx: &mut Ctx<'_>, retry_after: Option<Duration>) {
        self.clear_connection(ctx);
        match self.phase {
            MasterPhase::Disconnected
            | MasterPhase::PairingRequired
            | MasterPhase::Revoked
            | MasterPhase::VersionMismatch { .. }
            | MasterPhase::WrongMaster => {}
            MasterPhase::Connecting
            | MasterPhase::Handshaking
            | MasterPhase::Negotiating
            | MasterPhase::Pairing
            | MasterPhase::Ready
            | MasterPhase::Backoff { .. } => self.schedule_backoff(ctx, retry_after),
        }
    }

    fn clear_connection(&mut self, ctx: &mut Ctx<'_>) {
        self.conn = None;
        self.negotiated = None;
        self.phase_deadline = None;
        self.next_ping = None;
        self.liveness_deadline = None;
        for pending in self.corr.reset() {
            if let Purpose::Read(intent) | Purpose::Direct(intent) = pending.purpose {
                ctx.intent(intent, IntentStatus::Failed(IntentFailure::ConnectionLost));
            }
        }
        for intent in self.outbox.connection_lost() {
            ctx.intent(intent, IntentStatus::Uncertain);
        }
        for model in self.sessions.values_mut() {
            model.ahead_lost();
        }
        for target in self.subs.connection_lost() {
            let already_failed = match target {
                Target::SessionList => matches!(self.catalog.fetch(), Fetch::Failed(_)),
                Target::Queue(session) => self
                    .queues
                    .get(&session)
                    .is_some_and(|model| matches!(model.fetch(), Fetch::Failed(_))),
                Target::Session(_) | Target::Attention => false,
            };
            if !already_failed {
                self.fail_feed(target, IntentFailure::ConnectionLost);
            }
            match target {
                Target::Session(session) => self.detach_session(ctx, session),
                Target::Queue(session) => self.detach_queue(ctx, session),
                Target::SessionList | Target::Attention => {}
            }
        }
    }

    /// The session's live stream ended: overlays freeze until a new snapshot.
    fn detach_session(&mut self, ctx: &mut Ctx<'_>, session: SessionId) {
        if let Some(model) = self.sessions.get_mut(&session) {
            model.set_sync(SyncState::Detached);
            model.freeze_streams();
            ctx.emit(ClientEvent::Session {
                session: Q::new(self.id, session),
                change: SessionChange::Sync,
            });
        }
    }

    /// Jittered exponential delay within `[base / 2, base]`, or the master's hint.
    fn schedule_backoff(&mut self, ctx: &mut Ctx<'_>, retry_after: Option<Duration>) {
        let shift = self.backoff_attempt.min(16);
        let base = ctx
            .config
            .backoff_min
            .saturating_mul(1_u32 << shift)
            .min(ctx.config.backoff_max);
        self.backoff_attempt = self.backoff_attempt.saturating_add(1);
        // A random id doubles as jitter; without entropy the delay is just longer.
        let jitter = ctx.entropy.idempotency_key().map_or(u16::MAX, |key| {
            let [first, second, ..] = key.into_bytes();
            u16::from_le_bytes([first, second])
        });
        let half = base / 2;
        let spread = half.mul_f64(f64::from(jitter) / f64::from(u16::MAX));
        let delay = retry_after.unwrap_or(half + spread);
        self.set_phase(
            ctx,
            MasterPhase::Backoff {
                until: ctx.now + delay,
            },
        );
    }

    /// Moves to a phase only the user can leave. Unconfirmed changes fail.
    fn enter_terminal(&mut self, ctx: &mut Ctx<'_>, phase: MasterPhase) {
        let revoked = phase == MasterPhase::Revoked && self.phase != MasterPhase::Revoked;
        self.set_phase(ctx, phase);
        self.fail_connection(ctx, None);
        self.fail_outbox(ctx);
        if revoked {
            self.purge(ctx);
        }
    }

    fn fail_outbox(&mut self, ctx: &mut Ctx<'_>) {
        for intent in self.outbox.drain() {
            ctx.intent(
                intent,
                IntentStatus::Failed(IntentFailure::MasterUnavailable),
            );
        }
    }

    /// Closes politely and stops retrying. Unconfirmed changes wait for a reconnect.
    pub(crate) fn disconnect(&mut self, ctx: &mut Ctx<'_>) {
        if self.conn.is_some() {
            self.send_goodbye(ctx);
        }
        self.backoff_attempt = 0;
        self.set_phase(ctx, MasterPhase::Disconnected);
        self.fail_connection(ctx, None);
    }

    /// The master is being forgotten: nothing it owes can arrive any more.
    pub(crate) fn shut_down(&mut self, ctx: &mut Ctx<'_>) {
        self.disconnect(ctx);
        self.fail_outbox(ctx);
    }

    fn send_goodbye(&self, ctx: &mut Ctx<'_>) {
        let goodbye = Goodbye {
            reason: GoodbyeReason::CLIENT_CLOSING,
            message: String::new(),
            retry_after_ms: None,
        };
        self.send_raw(
            ctx,
            FrameHeaderParts::default(),
            ClientBody::Goodbye(goodbye),
        );
    }

    /// Enters `Ready`, arms the heartbeat and sends whatever is due.
    fn enter_ready(&mut self, ctx: &mut Ctx<'_>, limits: &LimitsW) {
        self.backoff_attempt = 0;
        self.phase_deadline = None;
        self.next_ping = Some(ctx.now + Duration::from_millis(u64::from(limits.ping_interval_ms)));
        self.liveness_deadline = Some(ctx.now + Duration::from_millis(u64::from(limits.idle_ms)));
        self.set_phase(ctx, MasterPhase::Ready);
        ctx.persist(StoreWrite::MasterReady { master: self.id });
        self.pump(ctx);
    }

    pub(crate) fn on_tick(&mut self, ctx: &mut Ctx<'_>) {
        let now = ctx.now;
        if let MasterPhase::Backoff { until } = self.phase
            && until <= now
        {
            self.connect(ctx);
        }
        if self.phase_deadline.is_some_and(|at| at <= now) {
            self.fail_connection(ctx, None);
        }
        if self.liveness_deadline.is_some_and(|at| at <= now) {
            // Silence past the idle window: the link is gone even if no one said so.
            self.fail_connection(ctx, None);
        }
        for (_, pending) in self.corr.expire(now) {
            self.request_expired(ctx, pending);
        }
        for intent in self.outbox.take_expired(now, ctx.config.outbox_max_age) {
            ctx.intent(intent, IntentStatus::Failed(IntentFailure::Abandoned));
        }
        if self.phase == MasterPhase::Ready {
            if self.next_ping.is_some_and(|at| at <= now) {
                self.send_ping(ctx);
            }
            self.pump(ctx);
        }
    }

    fn send_ping(&mut self, ctx: &mut Ctx<'_>) {
        let Some(interval) = self
            .negotiated
            .as_ref()
            .map(|negotiated| negotiated.limits.ping_interval_ms)
        else {
            return;
        };
        self.ping_nonce = self.ping_nonce.wrapping_add(1);
        let interval = Duration::from_millis(u64::from(interval));
        self.next_ping = Some(ctx.now + interval);
        let body = ClientBody::Ping(Ping {
            nonce: self.ping_nonce,
        });
        self.send_request(ctx, Purpose::Ping, SubId(0), interval, body);
    }

    fn request_expired(&mut self, ctx: &mut Ctx<'_>, pending: Pending) {
        match pending.purpose {
            Purpose::Ping | Purpose::Unsubscribe(_) => {}
            Purpose::Ahead {
                session,
                generation,
                ..
            } => self.ahead_failed(session, generation),
            Purpose::Read(intent) | Purpose::Direct(intent) => {
                ctx.intent(intent, IntentStatus::Failed(IntentFailure::Timeout));
            }
            Purpose::Outbox(intent) if self.outbox.get(intent).is_some() => {
                let delay = self.outbox.retry_delay(intent, ctx.config.backoff_max);
                self.outbox.mark_uncertain(intent, Some(ctx.now + delay));
                ctx.intent(intent, IntentStatus::Uncertain);
            }
            Purpose::Outbox(_) => {}
            // A subscribe or pair without an answer leaves ids in an unknown state.
            Purpose::Subscribe(_) | Purpose::Pair => self.fail_connection(ctx, None),
        }
    }

    fn violation(&self, ctx: &mut Ctx<'_>, violation: ProtocolViolation) {
        ctx.emit(ClientEvent::Protocol {
            master: self.id,
            violation,
        });
    }
}
