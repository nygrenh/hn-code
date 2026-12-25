//! A small in-test master over real transport and secure channel.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use codec_postcard::PostcardCodec;
use crypto::NoiseKeyPair;
use hn_code_client_runtime::MasterKey;
use id_base::{ApprovalId, DeviceId, InviteId, MasterId, ProjectId, SessionId};
use protocol::{
    ApprovalOutcome, ApprovalResponded, ApprovalState, AttentionChanges, AttentionCursor,
    AttentionEntryW, AttentionSnapshotPage, AttentionState, Body, Capability, ClientBody, Codec,
    CodecName, Corr, DecodeContext, Decoded, Direction, ErrorDetail, FeedCursor, FrameFlags,
    FrameHeaderParts, LimitsW, Live, MAX_BODY, PROTOCOL_VERSION, Page, Paired, PairingCode, Pong,
    PreconditionCurrent, ServerBody, SessionListSnapshotPage, SubHead, SubId, Subscribed,
    UnixMillis, Welcome, WelcomeDevice, WelcomeMaster, WireActor, WireCodec, WireError,
};
use secure_channel::{RecvHalf, SendHalf, ServerConfig, ServerHandshake};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use transport_server::{RawMessage, ServerConnection, ServerTransport};

/// The feed cursor the fake hands out with its session-list snapshot.
pub(crate) const FEED_CURSOR: u64 = 7;
const STEP: Duration = Duration::from_secs(5);

/// What the fake observed, in order.
#[derive(Debug)]
#[expect(
    clippy::large_enum_variant,
    reason = "a test observation log; frames are matched by value"
)]
pub(crate) enum Seen {
    Accepted,
    /// The client stopped before handshake message 3.
    HandshakeAborted,
    Hello,
    Frame {
        #[expect(dead_code, reason = "kept for failure output")]
        corr: u32,
        body: ClientBody,
    },
    Closed,
    Undecodable(#[expect(dead_code, reason = "kept for failure output")] String),
}

/// How the fake behaves.
#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub(crate) max_body: u32,
    pub(crate) invite: Option<(InviteId, [u8; 16])>,
    /// Answers every Hello with `Reject{unauthorized}`, as for a revoked device.
    pub(crate) revoked: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            max_body: MAX_BODY as u32,
            invite: None,
            revoked: false,
        }
    }
}

struct Shared {
    key: NoiseKeyPair,
    options: Options,
    paired: Mutex<HashSet<[u8; 32]>>,
    /// The device whose answer resolved `APPROVAL`; first writer wins.
    resolved_by: Mutex<Option<DeviceId>>,
    work: crate::fake_work::Work,
}

/// The approval the fake's attention feed reports as pending.
pub(crate) const APPROVAL: ApprovalId = ApprovalId::from_bytes([41; 16]);
pub(crate) const SESSION: SessionId = SessionId::from_bytes([1; 16]);
/// The attention cursor after the fake's one entry.
pub(crate) const ATTENTION_CURSOR: u64 = 3;

/// Aborts the listener and every connection when dropped.
pub(crate) struct FakeMaster {
    shared: Arc<Shared>,
    url: String,
    seen: mpsc::UnboundedReceiver<Seen>,
    close: watch::Sender<u64>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FakeMaster {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl FakeMaster {
    pub(crate) async fn start(options: Options) -> Self {
        let key = crypto::generate_noise_keypair().unwrap();
        // Once stopped, the address stays unanswered.
        let address = loopback_base::free_address().unwrap().to_string();
        let listener = ServerTransport::bind(&address).await.unwrap();
        let url = format!("ws://{}", listener.local_addr().unwrap());
        let shared = Arc::new(Shared {
            key,
            options,
            paired: Mutex::new(HashSet::new()),
            resolved_by: Mutex::new(None),
            work: crate::fake_work::Work::default(),
        });
        let (seen_sender, seen) = mpsc::unbounded_channel();
        let (close, close_receiver) = watch::channel(0);
        let task = tokio::spawn(serve(
            listener,
            Arc::clone(&shared),
            seen_sender,
            close_receiver,
        ));
        Self {
            shared,
            url,
            seen,
            close,
            task,
        }
    }

    /// The text of the last turn enqueued, reassembled from its upload if any.
    pub(crate) fn last_turn(&self) -> Option<String> {
        self.shared.work.last_turn.lock().unwrap().clone()
    }

    pub(crate) fn key(&self) -> MasterKey {
        MasterKey::from_bytes(*self.shared.key.public_key().as_bytes())
    }

    pub(crate) fn id(&self) -> MasterId {
        self.key().master_id()
    }

    pub(crate) fn url(&self) -> String {
        self.url.clone()
    }

    /// Treats `device` as already paired.
    pub(crate) fn pair(&self, device: [u8; 32]) {
        self.shared.paired.lock().unwrap().insert(device);
    }

    /// Closes every open connection from the master's side.
    pub(crate) fn close_all(&self) {
        self.close.send_modify(|generation| *generation += 1);
    }

    /// Stops listening and drops every connection at once.
    pub(crate) fn stop(&self) {
        self.task.abort();
    }

    /// Waits for the next observation matching `wanted`, skipping others.
    pub(crate) async fn expect<T>(&mut self, mut wanted: impl FnMut(Seen) -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + STEP;
        let mut skipped = Vec::new();
        loop {
            let Ok(seen) = tokio::time::timeout_at(deadline, self.seen.recv()).await else {
                panic!("the fake master did not see it in time; saw {skipped:?}");
            };
            let seen = seen.expect("the fake master is running");
            let description = format!("{seen:?}");
            if let Some(found) = wanted(seen) {
                return found;
            }
            skipped.push(description);
        }
    }

    /// Everything observed so far, without waiting.
    pub(crate) fn drain(&mut self) -> Vec<Seen> {
        let mut seen = Vec::new();
        while let Ok(next) = self.seen.try_recv() {
            seen.push(next);
        }
        seen
    }
}

async fn serve(
    listener: ServerTransport,
    shared: Arc<Shared>,
    seen: mpsc::UnboundedSender<Seen>,
    close: watch::Receiver<u64>,
) {
    let mut connections = JoinSet::new();
    loop {
        match listener.accept_until(Instant::now() + STEP).await {
            Ok(connection) => {
                connections.spawn(serve_connection(
                    connection,
                    Arc::clone(&shared),
                    seen.clone(),
                    close.clone(),
                ));
            }
            Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {}
            Err(_) => return,
        }
        while connections.try_join_next().is_some() {}
    }
}

async fn serve_connection(
    mut connection: ServerConnection,
    shared: Arc<Shared>,
    seen: mpsc::UnboundedSender<Seen>,
    mut close: watch::Receiver<u64>,
) {
    // Only closes requested after this connection opened apply to it.
    close.borrow_and_update();
    note(&seen, Seen::Accepted);
    let deadline = Instant::now() + STEP;
    let mut handshake = ServerHandshake::new(ServerConfig::new(shared.key.clone())).unwrap();
    let Ok(Some(first)) = connection.recv_until(deadline).await else {
        note(&seen, Seen::HandshakeAborted);
        return;
    };
    let second = handshake.receive(first.as_bytes()).unwrap().unwrap();
    connection
        .send_until(RawMessage::from_vec(second), deadline)
        .await
        .unwrap();
    let Ok(Some(third)) = connection.recv_until(deadline).await else {
        note(&seen, Seen::HandshakeAborted);
        return;
    };
    assert!(handshake.receive(third.as_bytes()).unwrap().is_none());
    let channel = handshake.finish().unwrap();
    let peer = *channel.peer_key().as_bytes();
    let (mut send, mut recv) = channel.into_halves();
    let Some(hello) = receive(&mut connection, &mut recv).await else {
        note(&seen, Seen::Closed);
        return;
    };
    codec_json::decode_hello(&hello).unwrap();
    note(&seen, Seen::Hello);
    if shared.options.revoked {
        let reject = protocol::Reject {
            code: protocol::RejectCode::new(protocol::RejectReason::Unauthorized.as_str()),
            message: String::from("revoked"),
            retry_after_ms: None,
            supported: None,
            codecs: None,
            master_id: None,
        };
        let frame = codec_json::encode_reject(&reject).unwrap().into_vec();
        transmit(&mut connection, &mut send, frame).await;
        let _closed = connection.close_until(Instant::now() + STEP).await.is_ok();
        note(&seen, Seen::Closed);
        return;
    }
    let paired = shared.paired.lock().unwrap().contains(&peer);
    let welcome = welcome(&shared, paired, peer);
    let frame = codec_json::encode_welcome(&welcome).unwrap().into_vec();
    transmit(&mut connection, &mut send, frame).await;
    loop {
        tokio::select! {
            received = receive(&mut connection, &mut recv) => {
                let Some(plaintext) = received else {
                    note(&seen, Seen::Closed);
                    return;
                };
                let context = DecodeContext {
                    direction: Direction::ClientToServer,
                    max_body: MAX_BODY,
                };
                let decoded = PostcardCodec.decode(&plaintext, context);
                let Ok(Decoded::Known { header, body: Body::Client(body) }) = decoded else {
                    note(&seen, Seen::Undecodable(format!("{decoded:?}")));
                    continue;
                };
                for (corr, sub, reply) in respond(&shared, peer, (header.corr, header.sub), &body) {
                    let parts = FrameHeaderParts { flags: FrameFlags::empty(), corr, sub };
                    let frame = PostcardCodec
                        .encode(parts, &Body::Server(reply), MAX_BODY)
                        .unwrap()
                        .into_vec();
                    transmit(&mut connection, &mut send, frame).await;
                }
                let goodbye = matches!(body, ClientBody::Goodbye(_));
                note(&seen, Seen::Frame { corr: header.corr.0, body });
                // A master closes after the client's Goodbye.
                if goodbye {
                    let _closed = connection.close_until(Instant::now() + STEP).await.is_ok();
                    note(&seen, Seen::Closed);
                    return;
                }
            }
            _ = close.changed() => {
                // Closing a link the client already dropped is fine.
                let _closed = connection.close_until(Instant::now() + STEP).await.is_ok();
                note(&seen, Seen::Closed);
                return;
            }
        }
    }
}

fn welcome(shared: &Shared, paired: bool, peer: [u8; 32]) -> Welcome {
    let codec = WireCodec::Postcard;
    let (device, capabilities, limits) = if paired {
        let mut limits = LimitsW::paired(codec, 45_000);
        limits.max_body = shared.options.max_body;
        let device = WelcomeDevice {
            id: DeviceId::from_static_pub(&peer),
            name: String::from("laptop"),
        };
        (Some(device), granted(), limits)
    } else {
        let pair = vec![Capability::new(Capability::PAIR)];
        (None, pair, LimitsW::unpaired(codec, 45_000))
    };
    Welcome {
        protocol: PROTOCOL_VERSION,
        codec: CodecName::from(codec),
        master: WelcomeMaster {
            id: MasterId::from_static_pub(shared.key.public_key().as_bytes()),
            name: String::from("fake"),
        },
        device,
        capabilities,
        limits,
        server_time_ms: UnixMillis(0),
        ext: protocol::BootstrapExt::default(),
    }
}

fn granted() -> Vec<Capability> {
    vec![
        Capability::new(Capability::CONTROL),
        Capability::new(Capability::WORK),
    ]
}

/// The replies to one client frame, as `(corr, sub, body)`.
fn respond(
    shared: &Shared,
    peer: [u8; 32],
    (corr, sub): (Corr, SubId),
    body: &ClientBody,
) -> Vec<(Corr, SubId, ServerBody)> {
    match body {
        ClientBody::Ping(ping) => vec![(
            corr,
            SubId(0),
            ServerBody::Pong(Pong {
                nonce: ping.nonce,
                server_time_ms: UnixMillis(0),
            }),
        )],
        ClientBody::Pair(pair) => {
            let valid = shared.options.invite.is_some_and(|(invite, code)| {
                pair.invite_id == invite && pair.code == PairingCode::from_bytes(code)
            });
            if !valid {
                return Vec::new();
            }
            shared.paired.lock().unwrap().insert(peer);
            let mut limits = LimitsW::paired(WireCodec::Postcard, 45_000);
            limits.max_body = shared.options.max_body;
            vec![(
                corr,
                SubId(0),
                ServerBody::Paired(Paired {
                    master_id: MasterId::from_static_pub(shared.key.public_key().as_bytes()),
                    device_id: DeviceId::from_static_pub(&peer),
                    device_name: pair.device_name.clone(),
                    capabilities: granted(),
                    limits,
                }),
            )]
        }
        ClientBody::SubscribeSessionList(_) => {
            vec![
                (
                    corr,
                    SubId(0),
                    ServerBody::Subscribed(Subscribed {
                        head: SubHead::Feed {
                            head_seq: FEED_CURSOR,
                        },
                    }),
                ),
                (
                    Corr(0),
                    sub,
                    ServerBody::SessionListSnapshotPage(SessionListSnapshotPage {
                        page: Page::Last,
                        projects: Vec::new(),
                        sessions: Vec::new(),
                        cursor: FeedCursor { seq: FEED_CURSOR },
                    }),
                ),
            ]
        }
        ClientBody::SubscribeAttention(subscribe) => {
            let pending = AttentionEntryW {
                seq: ATTENTION_CURSOR,
                session_id: SESSION,
                project_id: ProjectId::from_bytes([3; 16]),
                at_ms: UnixMillis(1),
                state: AttentionState::AwaitingApproval {
                    approval_id: APPROVAL,
                    count: 1,
                    tool: String::from("run_command"),
                    args_preview: String::from("cargo test"),
                }
                .to_open()
                .unwrap(),
                resolved: None,
            };
            // A resume replays the entry at the cursor again, as a lagging master may.
            let replay = match subscribe.from {
                None => ServerBody::AttentionSnapshotPage(AttentionSnapshotPage {
                    page: Page::Last,
                    entries: vec![pending],
                    cursor: AttentionCursor {
                        seq: ATTENTION_CURSOR,
                    },
                }),
                Some(_) => ServerBody::AttentionChanges(AttentionChanges {
                    entries: vec![pending],
                }),
            };
            vec![
                (
                    corr,
                    SubId(0),
                    ServerBody::Subscribed(Subscribed {
                        head: SubHead::Attention {
                            head_seq: ATTENTION_CURSOR,
                        },
                    }),
                ),
                (Corr(0), sub, replay),
                (
                    Corr(0),
                    sub,
                    ServerBody::Live(Live {
                        next: ATTENTION_CURSOR + 1,
                    }),
                ),
            ]
        }
        ClientBody::RespondApproval(respond) => {
            let device = DeviceId::from_static_pub(&peer);
            let mut resolved = shared.resolved_by.lock().unwrap();
            let reply = match *resolved {
                Some(winner) if winner != device => {
                    let current = PreconditionCurrent::ApprovalResolved {
                        outcome: ApprovalState::APPROVED,
                        by: Some(WireActor::Device(winner)),
                    }
                    .to_open()
                    .unwrap();
                    ServerBody::WireError(
                        WireError::new(
                            &ErrorDetail::PreconditionFailed { current },
                            "approval already resolved",
                            None,
                        )
                        .unwrap(),
                    )
                }
                _ => {
                    *resolved = Some(device);
                    ServerBody::ApprovalResponded(ApprovalResponded {
                        approval_id: respond.approval_id,
                        outcome: ApprovalOutcome::APPROVED,
                        by: WireActor::Device(device),
                        resolved_seq: 9,
                        replayed: protocol::Replayed::No,
                    })
                }
            };
            vec![(corr, SubId(0), reply)]
        }
        other => crate::fake_work::respond(&shared.work, (corr, sub), other)
            .or_else(|| crate::fake_profiles::respond(corr, other))
            .unwrap_or_default(),
    }
}

async fn receive(connection: &mut ServerConnection, recv: &mut RecvHalf) -> Option<Vec<u8>> {
    loop {
        match connection
            .recv_until(Instant::now() + Duration::from_secs(3600))
            .await
        {
            Ok(Some(message)) => return recv.decrypt(message.as_bytes()).ok(),
            Ok(None) => return None,
            Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {}
            Err(_) => return None,
        }
    }
}

async fn transmit(connection: &mut ServerConnection, send: &mut SendHalf, plaintext: Vec<u8>) {
    let frame = send.encrypt(&plaintext).unwrap();
    // A client that already left is not the fake's failure.
    let _sent = connection
        .send_until(RawMessage::from_vec(frame), Instant::now() + STEP)
        .await
        .is_ok();
}

/// Records an observation; a finished test no longer listens.
fn note(seen: &mpsc::UnboundedSender<Seen>, event: Seen) {
    match seen.send(event) {
        Ok(()) | Err(_) => {}
    }
}
