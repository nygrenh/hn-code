//! A small in-test master over real transport and secure channel, adapted
//! from the client-runtime tests. Answers come from `script`.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use client_state::re_exports::{
    DeviceId, IdempotencyKey, InviteId, ItemId, MasterId, ProjectId, TurnId,
};
use codec_postcard::PostcardCodec;
use crypto::NoiseKeyPair;
use event_records::TurnOutcome;
use protocol::{
    Body, Capability, ClientBody, Codec, CodecName, DecodeContext, Decoded, Direction, FrameFlags,
    FrameHeaderParts, LimitsW, MAX_BODY, PROTOCOL_VERSION, ServerBody, UnixMillis, Welcome,
    WelcomeDevice, WelcomeMaster, WireCodec,
};
use secure_channel::{RecvHalf, SendHalf, ServerConfig, ServerHandshake};
use tokio::task::JoinSet;
use transport_server::{RawMessage, ServerConnection, ServerTransport};

use crate::environments_script::Environment;
use crate::script;

const STEP: Duration = Duration::from_secs(5);

/// How the fake behaves.
#[derive(Clone, Debug)]
pub(crate) struct Options {
    pub(crate) invite: (InviteId, [u8; 16]),
    /// How the scripted session's turn ends.
    pub(crate) outcome: TurnOutcome,
    /// Script a running tool call and workspace action and, for a delta
    /// subscription, push live output and argument deltas after `Live`.
    pub(crate) live_tools: bool,
    /// List the approval with a preview only; its arguments are read by range.
    pub(crate) long_args: bool,
    /// List a write whose diff is stored; `false` in it leaves the diff out as too large.
    pub(crate) write: Option<bool>,
    /// Script a turn that ran scripts, with their calls and stored sources.
    pub(crate) scripts: bool,
    /// Script a turn that proposed a plan, at this stage.
    pub(crate) plan: Option<crate::plans_script::Stage>,
    /// Script a session that can be summarised, and what comes of it.
    pub(crate) summaries: Option<crate::summaries_script::Writes>,
    /// Script a request that waits for the choice of who writes a summary.
    pub(crate) choice: Option<crate::choices_script::Stage>,
    /// The project's command environment at first.
    pub(crate) environment: Environment,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            invite: (InviteId::from_bytes([0xaa; 16]), [0xc0; 16]),
            outcome: TurnOutcome::Completed,
            live_tools: false,
            long_args: false,
            write: None,
            scripts: false,
            plan: None,
            summaries: None,
            choice: None,
            environment: Environment::default(),
        }
    }
}

pub(crate) struct Shared {
    pub(crate) key: NoiseKeyPair,
    pub(crate) options: Options,
    pub(crate) paired: Mutex<HashSet<[u8; 32]>>,
    /// Every provider secret received, for the secret-path tests.
    pub(crate) secrets: Mutex<Vec<Vec<u8>>>,
    /// Every approval answer received.
    pub(crate) responses: Mutex<Vec<protocol::RespondApproval>>,
    /// Every answer to a plan received.
    pub(crate) plan_answers: Mutex<Vec<protocol::RespondPlan>>,
    /// The session that can be summarised.
    pub(crate) summaries: Mutex<crate::summaries_script::Session>,
    /// Every workspace-lane request received.
    pub(crate) workspace: Mutex<Vec<protocol::ExecuteItem>>,
    /// Every lifecycle, queue and history request received.
    pub(crate) seen: Mutex<Vec<Seen>>,
    /// Committed idempotency keys and a digest of their command.
    pub(crate) committed: Mutex<HashMap<IdempotencyKey, String>>,
    /// The key of every keyed request received, in order.
    pub(crate) keys: Mutex<Vec<IdempotencyKey>>,
    /// Devices revoked so far.
    pub(crate) revoked: Mutex<HashSet<DeviceId>>,
    /// Connections accepted so far.
    pub(crate) accepted: AtomicUsize,
    /// The saved session defaults.
    pub(crate) defaults: Mutex<protocol::SessionDefaultsW>,
    /// The server of every profile.
    pub(crate) server: Mutex<protocol::ModelServerW>,
    /// The project's command environment.
    pub(crate) environment: Mutex<Environment>,
    /// The environment of every rule added by a policy edit.
    pub(crate) bound_rules: Mutex<Vec<Option<protocol::WireDigest>>>,
}

/// A lifecycle, queue or history request as the fake received it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Seen {
    Rename(String),
    Archive,
    Unarchive,
    Delete,
    Search(String),
    Move {
        expected: u32,
    },
    Replace {
        expected: u32,
    },
    Options {
        expected: u32,
        steer: bool,
    },
    Cancel {
        expected: Option<u32>,
    },
    Regenerate(TurnId),
    EditResend(TurnId),
    Retry(ItemId),
    SetBranch(TurnId),
    SetPolicy {
        add: usize,
        remove: usize,
    },
    Title,
    RenameDevice(String),
    RevokeDevice(DeviceId),
    CreateInvite {
        label: String,
        ttl_s: u32,
    },
    RevokeInvite(InviteId),
    UpdateProject {
        expected: u32,
        name: Option<String>,
    },
    ArchiveProject(ProjectId),
    UnarchiveProject {
        project: ProjectId,
        expected: u32,
    },
    AddProfile {
        kind: protocol::ProviderKindCode,
        params: protocol::ProfileParamsW,
        openrouter: Option<protocol::OpenRouterSettingsW>,
    },
    UpdateProfile(Box<protocol::UpdateProfile>),
    SetProfileSecret(client_state::re_exports::ProfileId),
    ListModels(protocol::ListModels),
    ListLocalModels(client_state::re_exports::ProfileId),
    SetDefaults(protocol::SessionDefaultsW),
    SetServer(protocol::ModelServerW),
}

/// How a keyed request meets the idempotency table.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Commit {
    First,
    Replay,
    Conflict,
}

impl Shared {
    pub(crate) fn master_id(&self) -> MasterId {
        MasterId::from_static_pub(self.key.public_key().as_bytes())
    }

    /// Records `key` for `digest` and says how the master treats it.
    pub(crate) fn commit(&self, key: IdempotencyKey, digest: String) -> Commit {
        self.keys.lock().unwrap().push(key);
        let mut committed = self.committed.lock().unwrap();
        match committed.get(&key) {
            Some(known) if *known == digest => Commit::Replay,
            Some(_) => Commit::Conflict,
            None => {
                committed.insert(key, digest);
                Commit::First
            }
        }
    }
}

/// Aborts the listener and every connection when dropped.
pub(crate) struct FakeMaster {
    shared: Arc<Shared>,
    url: String,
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
            environment: Mutex::new(options.environment.clone()),
            bound_rules: Mutex::new(Vec::new()),
            key,
            options,
            paired: Mutex::new(HashSet::new()),
            secrets: Mutex::new(Vec::new()),
            responses: Mutex::new(Vec::new()),
            plan_answers: Mutex::new(Vec::new()),
            summaries: Mutex::default(),
            workspace: Mutex::new(Vec::new()),
            seen: Mutex::new(Vec::new()),
            committed: Mutex::new(HashMap::new()),
            keys: Mutex::new(Vec::new()),
            revoked: Mutex::new(HashSet::new()),
            accepted: AtomicUsize::new(0),
            defaults: Mutex::new(protocol::SessionDefaultsW {
                mode: protocol::Mode::AGENT,
                default_profile: None,
                edit: protocol::Permission::ALLOW,
                run_commands: protocol::Permission::ALLOW,
            }),
            server: Mutex::new(protocol::ModelServerW {
                address: crate::profiles_script::server(),
                settings: protocol::ModelServerSettingsW {
                    requests_at_once: Some(1),
                    order: protocol::QueueOrderCode::TO_END,
                    first_token_secs: 1_800,
                },
            }),
        });
        let task = tokio::spawn(serve(listener, Arc::clone(&shared)));
        Self { shared, url, task }
    }

    /// The invite URI a master would print.
    pub(crate) fn invite_uri(&self) -> String {
        let (invite, code) = self.shared.options.invite;
        format!(
            "hn-code://pair?key={}&invite={invite}&code={}&endpoint={}&label=fake",
            hex(self.shared.key.public_key().as_bytes()),
            hex(&code),
            self.url.replace(':', "%3A").replace('/', "%2F"),
        )
    }

    pub(crate) fn id(&self) -> MasterId {
        self.shared.master_id()
    }

    pub(crate) fn secrets(&self) -> Vec<Vec<u8>> {
        self.shared.secrets.lock().unwrap().clone()
    }

    pub(crate) fn responses(&self) -> Vec<protocol::RespondApproval> {
        self.shared.responses.lock().unwrap().clone()
    }

    pub(crate) fn plan_answers(&self) -> Vec<protocol::RespondPlan> {
        self.shared.plan_answers.lock().unwrap().clone()
    }

    pub(crate) fn summary_focus(&self) -> Vec<Option<String>> {
        self.shared.summaries.lock().unwrap().focus.clone()
    }

    pub(crate) fn workspace(&self) -> Vec<protocol::ExecuteItem> {
        self.shared.workspace.lock().unwrap().clone()
    }

    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap().clone()
    }

    pub(crate) fn bound_rules(&self) -> Vec<Option<protocol::WireDigest>> {
        self.shared.bound_rules.lock().unwrap().clone()
    }

    pub(crate) fn keys(&self) -> Vec<IdempotencyKey> {
        self.shared.keys.lock().unwrap().clone()
    }

    /// Connections accepted so far.
    pub(crate) fn accepted(&self) -> usize {
        self.shared.accepted.load(Ordering::SeqCst)
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

async fn serve(listener: ServerTransport, shared: Arc<Shared>) {
    let mut connections = JoinSet::new();
    loop {
        match listener.accept_until(Instant::now() + STEP).await {
            Ok(connection) => {
                shared.accepted.fetch_add(1, Ordering::SeqCst);
                connections.spawn(serve_connection(connection, Arc::clone(&shared)));
            }
            Err(error) if error.kind() == transport_server::ErrorKind::Timeout => {}
            Err(_) => return,
        }
        while connections.try_join_next().is_some() {}
    }
}

async fn serve_connection(mut connection: ServerConnection, shared: Arc<Shared>) {
    let deadline = Instant::now() + STEP;
    let mut handshake = ServerHandshake::new(ServerConfig::new(shared.key.clone())).unwrap();
    let Ok(Some(first)) = connection.recv_until(deadline).await else {
        return;
    };
    let second = handshake.receive(first.as_bytes()).unwrap().unwrap();
    connection
        .send_until(RawMessage::from_vec(second), deadline)
        .await
        .unwrap();
    let Ok(Some(third)) = connection.recv_until(deadline).await else {
        return;
    };
    assert!(handshake.receive(third.as_bytes()).unwrap().is_none());
    let channel = handshake.finish().unwrap();
    let peer = *channel.peer_key().as_bytes();
    let (mut send, mut recv) = channel.into_halves();
    let Some(hello) = receive(&mut connection, &mut recv).await else {
        return;
    };
    codec_json::decode_hello(&hello).unwrap();
    let paired = shared.paired.lock().unwrap().contains(&peer);
    let frame = codec_json::encode_welcome(&welcome(&shared, paired, peer))
        .unwrap()
        .into_vec();
    transmit(&mut connection, &mut send, frame).await;
    while let Some(plaintext) = receive(&mut connection, &mut recv).await {
        let context = DecodeContext {
            direction: Direction::ClientToServer,
            max_body: MAX_BODY,
        };
        let Ok(Decoded::Known {
            header,
            body: Body::Client(body),
        }) = PostcardCodec.decode(&plaintext, context)
        else {
            continue;
        };
        for (corr, sub, reply) in script::respond(&shared, peer, (header.corr, header.sub), &body) {
            let parts = FrameHeaderParts {
                flags: FrameFlags::empty(),
                corr,
                sub,
            };
            let frame = PostcardCodec
                .encode(parts, &Body::Server(reply), MAX_BODY)
                .unwrap()
                .into_vec();
            transmit(&mut connection, &mut send, frame).await;
        }
        if matches!(body, ClientBody::Goodbye(_)) {
            // Closing a link the client already dropped is fine.
            let _closed = connection.close_until(Instant::now() + STEP).await.is_ok();
            return;
        }
    }
}

fn welcome(shared: &Shared, paired: bool, peer: [u8; 32]) -> Welcome {
    let codec = WireCodec::Postcard;
    let (device, capabilities, limits) = if paired {
        let device = WelcomeDevice {
            id: DeviceId::from_static_pub(&peer),
            name: String::from("laptop"),
        };
        (Some(device), granted(), LimitsW::paired(codec, 45_000))
    } else {
        let pair = vec![Capability::new(Capability::PAIR)];
        (None, pair, LimitsW::unpaired(codec, 45_000))
    };
    Welcome {
        protocol: PROTOCOL_VERSION,
        codec: CodecName::from(codec),
        master: WelcomeMaster {
            id: shared.master_id(),
            name: String::from("fake"),
        },
        device,
        capabilities,
        limits,
        server_time_ms: UnixMillis(0),
        ext: protocol::BootstrapExt::default(),
    }
}

pub(crate) fn granted() -> Vec<Capability> {
    vec![
        Capability::new(Capability::CONTROL),
        Capability::new(Capability::WORK),
        Capability::new(Capability::DELTAS),
        Capability::new(Capability::TOOL_ARGS_DELTAS),
    ]
}

/// One reply: `(corr, sub, body)`.
pub(crate) type Reply = (protocol::Corr, protocol::SubId, ServerBody);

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
