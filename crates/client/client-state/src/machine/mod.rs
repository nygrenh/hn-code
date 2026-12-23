//! The state machine root: inputs in, effects out, one owner.
use crate::prelude::*;

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;
use std::time::Instant;

use id_base::{MasterId, SessionId};
use protocol::{ClientBody, Corr, Decoded, FrameHeaderParts, StaticPub, WireCodec};

use crate::config::{ClientConfig, OutboxDurability};
use crate::master::{Ctx, MasterState};
use crate::ports::{CachedMaster, Clock, Entropy, SystemClock};
use crate::store::{ClaimedIntent, StoreWrite};
use crate::view::{
    AttentionView, ClientEvent, ConnectionView, Fetch, Intent, IntentFailure, IntentId,
    IntentReply, IntentStatus, MasterSpec, OutboxRow, QueueView, Remote, RequestViews,
    SessionListView, SessionView,
};

/// One transport attempt. Runtime inputs echo it, so frames of an old connection
/// cannot touch the state of a new one.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct ConnectionId(u64);

impl ConnectionId {
    pub(crate) const fn new(id: u64) -> Self {
        Self(id)
    }
}

/// What the runtime observed on a connection.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransportEvent {
    /// The transport is up; the secure handshake starts.
    Connected,
    /// The connection ended.
    Closed,
    /// The attempt failed before it was usable.
    Failed,
}

/// A frame to encode and send. Hello goes as JSON, everything else with the codec
/// of the latest [`Effect::UseCodec`].
#[derive(Debug, Eq, PartialEq)]
pub struct OutboundFrame {
    /// Header fields.
    pub parts: FrameHeaderParts,
    /// The body.
    pub body: ClientBody,
}

/// One thing that happened. Inputs of a connection name its [`ConnectionId`];
/// inputs of a replaced connection are ignored.
#[derive(Debug)]
#[non_exhaustive]
pub enum Input {
    /// Registers a master.
    AddMaster(MasterSpec),
    /// Forgets a master and everything projected from it.
    RemoveMaster(MasterId),
    /// A transport event.
    Transport {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// What happened.
        event: TransportEvent,
    },
    /// The secure channel is up, with this peer key.
    Handshake {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// The authenticated responder key.
        peer: StaticPub,
    },
    /// A decoded frame.
    Frame {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// The frame.
        frame: Box<Decoded>,
    },
    /// A frame from [`Effect::Send`] did not fit its codec's limits; it was not sent.
    EncodeFailed {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// The frame's `corr`.
        corr: Corr,
    },
    /// A UI request.
    Intent(IntentId, Intent),
    /// What the cache holds for a master, read once before it connects. Catalog
    /// rows and cursors seed the projections; sessions open from their records.
    CacheLoaded {
        /// The master.
        master: MasterId,
        /// The cached data.
        cached: Box<CachedMaster>,
    },
    /// Outbox entries this runtime now owns: queued again and resent with their keys.
    IntentsClaimed {
        /// The master.
        master: MasterId,
        /// The entries, in intent order.
        intents: Vec<ClaimedIntent>,
    },
    /// The time from the latest [`Effect::Wake`] arrived.
    Tick,
}

/// One thing for the runtime to do, in order.
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
#[expect(
    clippy::large_enum_variant,
    reason = "outbound frames stay inline to avoid a per-send allocation"
)]
pub enum Effect {
    /// Opens a connection; answer with [`Input::Transport`].
    Connect {
        /// The master.
        master: MasterId,
        /// The new connection's id.
        conn: ConnectionId,
        /// Endpoints to try.
        endpoints: Vec<String>,
    },
    /// Closes a connection after flushing. No further inputs are needed for it.
    Disconnect {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
    },
    /// Encodes and sends one frame.
    Send {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// The frame.
        frame: OutboundFrame,
    },
    /// Selects the codec and body limit for later frames of a connection.
    UseCodec {
        /// The master.
        master: MasterId,
        /// The connection.
        conn: ConnectionId,
        /// The negotiated codec.
        codec: WireCodec,
        /// Largest body the master accepts.
        max_body: usize,
    },
    /// Sends [`Input::Tick`] at this time. Replaces any earlier wake.
    Wake(Instant),
    /// Delivers an event to UIs.
    Emit(ClientEvent),
    /// Writes to the device store, in order and off the state owner. A failed
    /// write loses only durability; the master stays the source of truth.
    Persist(StoreWrite),
}

/// The client core. One owner calls [`ClientState::handle`]; reads are snapshots.
pub struct ClientState {
    config: ClientConfig,
    entropy: Box<dyn Entropy>,
    clock: Box<dyn Clock>,
    masters: BTreeMap<MasterId, MasterState>,
    next_conn: u64,
    requests: Arc<RequestViews>,
    last_wake: Option<Instant>,
}

impl fmt::Debug for ClientState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ClientState")
            .field("masters", &self.masters.keys().collect::<Vec<_>>())
            .field("next_conn", &self.next_conn)
            .field("last_wake", &self.last_wake)
            .finish_non_exhaustive()
    }
}

impl ClientState {
    /// A core with no masters. `entropy` provides idempotency keys and jitter;
    /// stored outbox entries take their time from [`SystemClock`].
    pub fn new(config: ClientConfig, entropy: Box<dyn Entropy>) -> Self {
        Self {
            config,
            entropy,
            clock: Box::new(SystemClock),
            masters: BTreeMap::new(),
            next_conn: 1,
            requests: Arc::default(),
            last_wake: None,
        }
    }

    /// Replaces the wall clock used for outbox timestamps and live progress observations.
    #[must_use]
    pub fn with_clock(mut self, clock: Box<dyn Clock>) -> Self {
        self.clock = clock;
        self
    }

    /// Applies one input at time `now` and returns the effects to run, in order.
    ///
    /// Never blocks and never fails: every malformed frame, refusal or lost
    /// connection becomes state plus [`Effect::Emit`]. `now` must not go backwards.
    pub fn handle(&mut self, now: Instant, input: Input) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut ctx = Ctx {
            now,
            config: &self.config,
            entropy: self.entropy.as_mut(),
            clock: self.clock.as_mut(),
            next_conn: &mut self.next_conn,
            requests: &mut self.requests,
            effects: &mut effects,
        };
        match input {
            Input::AddMaster(spec) => {
                let id = spec.id;
                let auto_connect = spec.auto_connect;
                let master = self
                    .masters
                    .entry(id)
                    .or_insert_with(|| MasterState::new(spec, ctx.config));
                if ctx.config.outbox == OutboxDurability::Volatile {
                    ctx.emit(ClientEvent::OutboxVolatile { master: id });
                }
                if auto_connect {
                    master.connect(&mut ctx);
                }
            }
            Input::RemoveMaster(id) => {
                if let Some(mut master) = self.masters.remove(&id) {
                    master.shut_down(&mut ctx);
                }
                Arc::make_mut(ctx.requests).forget_reads(id);
            }
            Input::Transport {
                master,
                conn,
                event,
            } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_transport(&mut ctx, conn, event);
                }
            }
            Input::Handshake { master, conn, peer } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_handshake(&mut ctx, conn, peer);
                }
            }
            Input::Frame {
                master,
                conn,
                frame,
            } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_frame(&mut ctx, conn, *frame);
                }
            }
            Input::EncodeFailed { master, conn, corr } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_encode_failed(&mut ctx, conn, corr);
                }
            }
            Input::Intent(id, intent) => {
                if let Intent::DiscardFailedDraft { session, draft } = intent {
                    Arc::make_mut(ctx.requests).discard_draft(session, draft);
                    ctx.intent(id, IntentStatus::Completed(IntentReply::Done));
                } else {
                    Arc::make_mut(ctx.requests).begin(id, &intent);
                    match self.masters.get_mut(&intent.master()) {
                        Some(master) => master.on_intent(&mut ctx, id, intent),
                        None => ctx.intent(id, IntentStatus::Failed(IntentFailure::UnknownMaster)),
                    }
                }
            }
            Input::CacheLoaded { master, cached } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_cache_loaded(&mut ctx, *cached);
                }
            }
            Input::IntentsClaimed { master, intents } => {
                if let Some(master) = self.masters.get_mut(&master) {
                    master.on_intents_claimed(&mut ctx, intents);
                }
            }
            Input::Tick => {
                // The armed wake just fired, so the next one must be asked for anew.
                self.last_wake = None;
                for master in self.masters.values_mut() {
                    master.on_tick(&mut ctx);
                }
            }
        }
        for master in self.masters.values_mut() {
            master.flush_outbox(&mut Ctx {
                now,
                config: &self.config,
                entropy: self.entropy.as_mut(),
                clock: self.clock.as_mut(),
                next_conn: &mut self.next_conn,
                requests: &mut self.requests,
                effects: &mut effects,
            });
        }
        self.schedule_wake(now, &mut effects);
        effects
    }

    /// Asks for one tick at the next deadline, when that differs from the last ask.
    fn schedule_wake(&mut self, now: Instant, effects: &mut Vec<Effect>) {
        let next = self
            .masters
            .values()
            .filter_map(|master| master.next_deadline(now))
            .min();
        if next != self.last_wake {
            self.last_wake = next;
            if let Some(at) = next {
                effects.push(Effect::Wake(at));
            }
        }
    }

    /// Resource and action facts at the latest applied input.
    pub fn requests(&self) -> &Arc<RequestViews> {
        &self.requests
    }

    /// The registered masters.
    pub fn masters(&self) -> impl Iterator<Item = MasterId> + '_ {
        self.masters.keys().copied()
    }

    /// One master's connection state.
    pub fn connection(&self, master: MasterId) -> Option<ConnectionView> {
        self.masters.get(&master).map(MasterState::connection_view)
    }

    /// One master's projects and session rows, with this client's unconfirmed
    /// archive, unarchive, rename and delete already applied.
    pub fn session_list(&self, master: MasterId) -> Option<SessionListView> {
        self.masters.get(&master).map(MasterState::session_list)
    }

    /// Fetch status of the master's session list.
    pub fn session_list_fetch(&self, master: MasterId) -> Option<Fetch> {
        self.masters
            .get(&master)
            .map(MasterState::session_list_fetch)
    }

    /// One master's attention feed.
    pub fn attention(&self, master: MasterId) -> Option<AttentionView> {
        self.masters.get(&master).map(MasterState::attention)
    }

    /// A snapshot of an opened session. Cheap: finished turns are shared.
    pub fn session(&self, session: Q<SessionId>) -> Option<SessionView> {
        self.masters
            .get(&session.master())?
            .session(*session.id())
            .cloned()
    }

    /// A followed queue ([`Intent::OpenQueue`]): feed rows with this client's
    /// unconfirmed changes laid over them.
    pub fn queue(&self, session: Q<SessionId>) -> Option<QueueView> {
        self.masters.get(&session.master())?.queue(*session.id())
    }

    /// A followed queue with its fetch state and provenance.
    pub fn queue_remote(&self, session: Q<SessionId>) -> Remote<QueueView> {
        self.masters
            .get(&session.master())
            .map_or_else(Remote::default, |master| master.queue_remote(*session.id()))
    }

    /// One master's unconfirmed changes, oldest first.
    pub fn outbox(&self, master: MasterId) -> Vec<OutboxRow> {
        self.masters
            .get(&master)
            .map_or_else(Vec::new, MasterState::outbox_rows)
    }

    /// The exact bytes of a record kept but not projected.
    pub fn kept_record(&self, session: Q<SessionId>, seq: u64) -> Option<&[u8]> {
        self.masters
            .get(&session.master())?
            .kept_record(*session.id(), seq)
    }
}

const _: () = {
    const fn assert_send<T: Send>() {}
    assert_send::<ClientState>();
    assert_send::<Input>();
    assert_send::<Effect>();
};
