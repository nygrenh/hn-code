//! A scripted master: drives the state machine and builds real chained records.

use std::time::{Duration, Instant};

use event_records::{
    Actor, AutoHold, BlockKind as RecordBlockKind, BlockStarted, ChainLink, Content, EncodedRecord,
    EventBody, EventFlags, EventKind, EventRecord, ExtList, Mode as RecordMode, RecordMeta,
    SessionCreated, TurnOrigin, TurnStarted, UserMessage,
    re_exports::{EventId, Timestamp},
};
use hn_code_client_state::view::{
    ClientEvent, DeltaPreference, FollowMode, Intent, IntentId, IntentStatus, MasterSpec, Q,
    SessionChange,
};
use hn_code_client_state::{
    ClientConfig, ClientState, ConnectionId, Effect, Entropy, Error, Input, OutboundFrame,
    TransportEvent,
};
use id_base::{
    BlockId, DeviceId, IdempotencyKey, MasterId, MessageId, ProjectId, SessionId, TurnId,
};
use protocol::{
    Archived, Availability, Body, Capability, ClientBody, CodecName, Corr, Decoded, FrameFlags,
    FrameHeader, Kind, LimitsW, PROTOCOL_VERSION, ServerBody, SessionFlags, SessionStatus,
    SessionSummary, StaticPub, SubHead, SubId, Subscribed, TitleSource, UnixMillis, Welcome,
    WelcomeDevice, WelcomeMaster, WireActor, WireBytes, WireCodec, WireEvent, WireEventHash,
};

pub(crate) const MASTER_KEY: [u8; 32] = [7; 32];
pub(crate) const SESSION: SessionId = SessionId::from_bytes([1; 16]);
pub(crate) const OTHER_SESSION: SessionId = SessionId::from_bytes([2; 16]);
pub(crate) const PROJECT: ProjectId = ProjectId::from_bytes([3; 16]);
pub(crate) const FEED_SUB: SubId = SubId(1);

pub(crate) fn master() -> MasterId {
    MasterId::from_static_pub(&MASTER_KEY)
}

pub(crate) fn qsession() -> Q<SessionId> {
    Q::new(master(), SESSION)
}

/// Counting keys, so a test can tell a resend from a new key.
pub(crate) struct CountingEntropy(u8);

impl Entropy for CountingEntropy {
    fn idempotency_key(&mut self) -> Result<IdempotencyKey, Error> {
        self.0 = self.0.wrapping_add(1);
        Ok(IdempotencyKey::from_bytes([self.0; 16]))
    }
}

pub(crate) struct Harness {
    pub(crate) state: ClientState,
    pub(crate) now: Instant,
    pub(crate) conn: Option<ConnectionId>,
    next_intent: u64,
}

pub(crate) fn sends(effects: &[Effect]) -> Vec<&OutboundFrame> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Send { frame, .. } => Some(frame),
            _ => None,
        })
        .collect()
}

pub(crate) fn events(effects: &[Effect]) -> Vec<&ClientEvent> {
    effects
        .iter()
        .filter_map(|effect| match effect {
            Effect::Emit(event) => Some(event),
            _ => None,
        })
        .collect()
}

pub(crate) fn statuses(effects: &[Effect], id: IntentId) -> Vec<&IntentStatus> {
    events(effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Intent {
                id: found, status, ..
            } if *found == id => Some(status),
            _ => None,
        })
        .collect()
}

pub(crate) fn session_changes(effects: &[Effect]) -> Vec<&SessionChange> {
    events(effects)
        .into_iter()
        .filter_map(|event| match event {
            ClientEvent::Session { change, .. } => Some(change),
            _ => None,
        })
        .collect()
}

pub(crate) fn disconnected(effects: &[Effect]) -> bool {
    effects
        .iter()
        .any(|effect| matches!(effect, Effect::Disconnect { .. }))
}

pub(crate) fn welcome(device: Option<WelcomeDevice>) -> ServerBody {
    ServerBody::Welcome(Welcome {
        protocol: PROTOCOL_VERSION,
        codec: CodecName::from(WireCodec::Postcard),
        master: WelcomeMaster {
            id: master(),
            name: String::from("test master"),
        },
        device,
        capabilities: vec![
            Capability::new(Capability::CONTROL),
            Capability::new(Capability::WORK),
            Capability::new(Capability::DELTAS),
        ],
        limits: LimitsW::paired(WireCodec::Postcard, 45_000),
        server_time_ms: UnixMillis(0),
        ext: protocol::BootstrapExt::default(),
    })
}

pub(crate) fn paired_device() -> WelcomeDevice {
    WelcomeDevice {
        id: DeviceId::from_bytes([9; 32]),
        name: String::from("laptop"),
    }
}

pub(crate) fn decoded(corr: u32, sub: u32, flags: FrameFlags, body: ServerBody) -> Decoded {
    Decoded::Known {
        header: FrameHeader {
            flags,
            kind: body.kind(),
            corr: Corr(corr),
            sub: SubId(sub),
            len: 0,
        },
        body: Body::Server(body),
    }
}

pub(crate) fn unknown_frame(kind: u16, corr: u32, sub: u32, flags: FrameFlags) -> Decoded {
    Decoded::Unknown {
        header: FrameHeader {
            flags,
            kind: Kind::new(kind),
            corr: Corr(corr),
            sub: SubId(sub),
            len: 0,
        },
        bytes: WireBytes::new(vec![1, 2, 3]),
    }
}

impl Harness {
    pub(crate) fn new() -> Self {
        Self::with_config(ClientConfig::default())
    }

    pub(crate) fn with_config(config: ClientConfig) -> Self {
        Self {
            state: ClientState::new(config, Box::new(CountingEntropy(0))),
            now: Instant::now(),
            conn: None,
            next_intent: 0,
        }
    }

    pub(crate) fn input(&mut self, input: Input) -> Vec<Effect> {
        let effects = self.state.handle(self.now, input);
        for effect in &effects {
            if let Effect::Connect { conn, .. } = effect {
                self.conn = Some(*conn);
            }
        }
        effects
    }

    pub(crate) fn add_master(
        &mut self,
        ticket: Option<hn_code_client_state::view::PairingTicket>,
    ) -> Vec<Effect> {
        self.input(Input::AddMaster(MasterSpec {
            id: master(),
            label: String::from("local"),
            endpoints: vec![String::from("ws://127.0.0.1:1")],
            auto_connect: true,
            ticket,
            state: hn_code_client_state::MasterState::Active,
        }))
    }

    pub(crate) fn conn(&self) -> ConnectionId {
        self.conn.expect("a connection was opened")
    }

    pub(crate) fn transport(&mut self, event: TransportEvent) -> Vec<Effect> {
        let conn = self.conn();
        self.input(Input::Transport {
            master: master(),
            conn,
            event,
        })
    }

    pub(crate) fn handshake(&mut self, key: [u8; 32]) -> Vec<Effect> {
        let conn = self.conn();
        self.input(Input::Handshake {
            master: master(),
            conn,
            peer: StaticPub::from_bytes(key),
        })
    }

    pub(crate) fn frame(&mut self, frame: Decoded) -> Vec<Effect> {
        let conn = self.conn();
        self.input(Input::Frame {
            master: master(),
            conn,
            frame: Box::new(frame),
        })
    }

    pub(crate) fn notice(&mut self, body: ServerBody) -> Vec<Effect> {
        self.frame(decoded(0, 0, FrameFlags::empty(), body))
    }

    pub(crate) fn reply(&mut self, corr: Corr, body: ServerBody) -> Vec<Effect> {
        self.frame(decoded(corr.0, 0, FrameFlags::empty(), body))
    }

    pub(crate) fn push(&mut self, sub: SubId, body: ServerBody) -> Vec<Effect> {
        self.frame(decoded(0, sub.0, FrameFlags::empty(), body))
    }

    pub(crate) fn intent(&mut self, intent: Intent) -> (IntentId, Vec<Effect>) {
        self.next_intent += 1;
        let id = IntentId::new(self.next_intent);
        let effects = self.input(Input::Intent(id, intent));
        (id, effects)
    }

    pub(crate) fn advance(&mut self, by: Duration) -> Vec<Effect> {
        self.now += by;
        self.input(Input::Tick)
    }

    /// Connects through `Welcome` and answers the automatic session-list subscribe.
    pub(crate) fn connect_ready(&mut self) -> Vec<Effect> {
        self.transport(TransportEvent::Connected);
        self.handshake(MASTER_KEY);
        let effects = self.notice(welcome(Some(paired_device())));
        for frame in sends(&effects) {
            if matches!(frame.body, ClientBody::SubscribeSessionList(_)) {
                self.reply(
                    frame.parts.corr,
                    ServerBody::Subscribed(Subscribed {
                        head: SubHead::Feed { head_seq: 0 },
                    }),
                );
            }
        }
        effects
    }

    pub(crate) fn ready() -> Self {
        let mut harness = Self::new();
        harness.add_master(None);
        harness.connect_ready();
        harness
    }

    /// Opens `SESSION`, answers its subscribe and returns the subscription id.
    pub(crate) fn open_session(&mut self) -> SubId {
        self.open(qsession())
    }

    pub(crate) fn open(&mut self, session: Q<SessionId>) -> SubId {
        let (_, effects) = self.intent(Intent::OpenSession {
            session,
            deltas: DeltaPreference::On,
            follow: FollowMode::Live,
        });
        self.answer_session_subscribe(&effects)
    }

    /// Answers the `SubscribeSession` among `effects`.
    pub(crate) fn answer_session_subscribe(&mut self, effects: &[Effect]) -> SubId {
        let frame = sends(effects)
            .into_iter()
            .find(|frame| matches!(frame.body, ClientBody::SubscribeSession(_)))
            .expect("a session subscribe was sent");
        let (corr, sub) = (frame.parts.corr, frame.parts.sub);
        self.reply(
            corr,
            ServerBody::Subscribed(Subscribed {
                head: SubHead::Session {
                    head_seq: 0,
                    head_hash: None,
                    status: SessionStatus::IDLE,
                },
            }),
        );
        sub
    }

    pub(crate) fn session_view(&self) -> hn_code_client_state::view::SessionView {
        self.state.session(qsession()).expect("session is open")
    }
}

pub(crate) fn summary(session: SessionId, title: &str, last_activity_ms: i64) -> SessionSummary {
    SessionSummary {
        session_id: session,
        project_id: PROJECT,
        title: title.to_owned(),
        title_source: TitleSource::USER,
        status: SessionStatus::new(4242),
        flags: SessionFlags {
            archived: Archived::No,
            unavailable: Availability::Ok,
        },
        last_activity_ms: UnixMillis(last_activity_ms),
        head_seq: 0,
        queued: 0,
        pending_approvals: 0,
        oldest_approval: None,
        created_by: WireActor::Master,
        created_at_ms: UnixMillis(1),
        ext: Vec::new(),
    }
}

/// Writes a real hash chain the way a master does.
pub(crate) struct Chain {
    session: SessionId,
    link: ChainLink,
    next_event: u8,
}

pub(crate) fn wire(record: &EncodedRecord) -> WireEvent {
    WireEvent {
        seq: record.record().seq().get(),
        hash: WireEventHash::from_bytes(record.hash().into_bytes()),
        record: WireBytes::new(record.as_bytes().to_vec()),
    }
}

impl Chain {
    pub(crate) fn new(session: SessionId) -> Self {
        Self {
            session,
            link: ChainLink::genesis(session),
            next_event: 0,
        }
    }

    fn meta(&mut self) -> RecordMeta {
        self.next_event = self.next_event.wrapping_add(1);
        RecordMeta {
            event_id: EventId::from_bytes([self.next_event; 16]),
            occurred_at: Timestamp::UNIX_EPOCH,
            actor: Actor::Master,
        }
    }

    fn advance(&mut self, record: &EncodedRecord) {
        self.link = ChainLink::after(self.session, record.record().seq(), record.hash())
            .expect("sequence fits");
    }

    pub(crate) fn record(&mut self, body: EventBody) -> EncodedRecord {
        let record = EventRecord::new(self.link, self.meta(), &body).expect("valid body");
        let encoded = EncodedRecord::encode(record).expect("record fits");
        self.advance(&encoded);
        encoded
    }

    pub(crate) fn event(&mut self, body: EventBody) -> WireEvent {
        wire(&self.record(body))
    }

    /// An event attributed to `actor` instead of the master.
    pub(crate) fn event_by(&mut self, body: EventBody, actor: Actor) -> WireEvent {
        let meta = RecordMeta {
            actor,
            ..self.meta()
        };
        let record = EventRecord::new(self.link, meta, &body).expect("valid body");
        let encoded = EncodedRecord::encode(record).expect("record fits");
        self.advance(&encoded);
        wire(&encoded)
    }

    /// Chains already encoded record bytes, which tests may have patched.
    pub(crate) fn raw(&mut self, bytes: Vec<u8>) -> WireEvent {
        let encoded = EncodedRecord::decode_strict(bytes).expect("patched record decodes");
        self.advance(&encoded);
        wire(&encoded)
    }

    /// Encodes `body` at the next position without advancing, for patching.
    pub(crate) fn peek_bytes(&mut self, body: EventBody) -> Vec<u8> {
        let record = EventRecord::new(self.link, self.meta(), &body).expect("valid body");
        EncodedRecord::encode(record)
            .expect("record fits")
            .into_bytes()
    }

    pub(crate) fn test_kind(&mut self, kind: u16, flags: EventFlags) -> EncodedRecord {
        let record = EventRecord::new_test_kind(
            self.link,
            self.meta(),
            EventKind::from_code(kind),
            flags,
            vec![1, 2, 3],
        )
        .expect("test kind");
        let encoded = EncodedRecord::encode(record).expect("record fits");
        self.advance(&encoded);
        encoded
    }

    pub(crate) fn genesis(&mut self, master: MasterId) -> WireEvent {
        self.event(
            SessionCreated {
                master_id: master,
                project_id: PROJECT,
                mode: RecordMode::Agent,
                default_profile_id: None,
                ext: ExtList::empty(),
            }
            .into(),
        )
    }
}

pub(crate) const TURN: TurnId = TurnId::from_bytes([20; 16]);
pub(crate) const TEXT_BLOCK: BlockId = BlockId::from_bytes([30; 16]);
pub(crate) const THINKING_BLOCK: BlockId = BlockId::from_bytes([31; 16]);

pub(crate) fn turn_started(
    turn: TurnId,
    parent: Option<TurnId>,
    supersedes: Option<TurnId>,
) -> EventBody {
    TurnStarted {
        turn_id: turn,
        item_id: id_base::ItemId::from_bytes([21; 16]),
        parent_turn_id: parent,
        supersedes_turn_id: supersedes,
        origin: if supersedes.is_some() {
            TurnOrigin::Regenerate
        } else {
            TurnOrigin::New
        },
        retry_of_item: None,
        profile_id: None,
        provider_kind: "openai".try_into().expect("fits"),
        model: "gpt".try_into().expect("fits"),
        mode: RecordMode::Agent,
        context_root_id: None,
        auto_hold: AutoHold::None,
        plan_id: None,
        ext: ExtList::empty(),
    }
    .into()
}

pub(crate) fn user_message(turn: TurnId, text: &str) -> EventBody {
    UserMessage {
        turn_id: turn,
        message_id: MessageId::from_bytes([22; 16]),
        content: Content::Inline(text.try_into().expect("fits")),
        attachments: event_records::BoundedVec::default(),
        ext: ExtList::empty(),
    }
    .into()
}

pub(crate) fn block_started(block: BlockId, kind: RecordBlockKind, ordinal: u32) -> EventBody {
    BlockStarted {
        turn_id: TURN,
        block_id: block,
        round: 1,
        ordinal,
        kind,
        ext: ExtList::empty(),
    }
    .into()
}

/// `SessionCreated`, a running turn and an open text block.
pub(crate) fn open_block_events(chain: &mut Chain) -> Vec<WireEvent> {
    vec![
        chain.genesis(master()),
        chain.event(turn_started(TURN, None, None)),
        chain.event(user_message(TURN, "hello")),
        chain.event(block_started(TEXT_BLOCK, RecordBlockKind::Text, 0)),
    ]
}
