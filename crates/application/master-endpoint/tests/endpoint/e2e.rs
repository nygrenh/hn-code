//! `hn-code-client-runtime`, unchanged, against this endpoint: pairing through an admin-socket
//! invite, a project, a session, a streamed turn, the attention feed and Stop.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use client_runtime::{
    ClientHandle, ClientRuntime, EventStream, Invite, KeyStoreCredentials, MasterKey,
    MemoryRegistry, RuntimeConfig, RuntimeEvent, RuntimeStores,
    re_exports::{
        ClientConfig, ClientRegistry, KeyStore,
        view::{
            AttentionState, BlockState, ClientEvent, ContentView, Delivery, DeltaPreference,
            DeviceKind, FollowMode, Intent, IntentId, IntentReply, IntentStatus, MasterPhase, Mode,
            Mutation, PairingSecret, PairingTicket, ProfileParams, ProviderView, Q,
            SessionPolicyChoice, SessionView, StopRequest, TranscriptEntry, TurnOverrides,
            TurnState,
        },
    },
};
use hn_code_master_endpoint::{AdminSocket, request_invite};
use key_store::FileKeyStore;

use crate::fixture::{Master, Step, bounded, start_block, text, text_round};

pub(crate) const BOUND: Duration = Duration::from_secs(20);

fn param<'a>(uri: &'a str, name: &str) -> Option<&'a str> {
    uri.strip_prefix("hn-code://pair?")?
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
}

fn unhex<const N: usize>(text: &str) -> [u8; N] {
    let mut bytes = [0_u8; N];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2).unwrap(), 16).unwrap();
    }
    bytes
}

fn decode(text: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let high = char::from(rest.next().unwrap()).to_digit(16).unwrap();
            let low = char::from(rest.next().unwrap()).to_digit(16).unwrap();
            bytes.push(u8::try_from(high * 16 + low).unwrap());
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).unwrap()
}

/// Waits until `intent` finishes and returns its reply.
pub(crate) async fn completed(events: &mut EventStream, intent: IntentId) -> IntentReply {
    let until = tokio::time::Instant::now() + BOUND;
    loop {
        let event = tokio::time::timeout_at(until, events.next())
            .await
            .expect("the intent finished in time")
            .expect("the runtime is running");
        if let RuntimeEvent::Client(ClientEvent::Intent { id, status, .. }) = event
            && id == intent
        {
            match status {
                IntentStatus::Completed(reply) => return reply,
                IntentStatus::Failed(failure) => panic!("intent failed: {failure:?}"),
                _ => {}
            }
        }
    }
}

async fn session_view(
    handle: &mut ClientHandle,
    session: Q<id_base::SessionId>,
    wanted: impl Fn(&SessionView) -> bool,
) {
    let until = tokio::time::Instant::now() + BOUND;
    loop {
        if handle
            .snapshot()
            .session(session)
            .is_some_and(|view| wanted(view))
        {
            return;
        }
        tokio::time::timeout_at(until, handle.changed())
            .await
            .expect("the session view changed in time")
            .unwrap();
    }
}

fn completed_texts(view: &SessionView) -> Vec<String> {
    view.turns
        .iter()
        .flat_map(|turn| turn.entries.iter())
        .filter_map(|entry| match entry {
            TranscriptEntry::Block(block) => match &block.state {
                BlockState::Completed {
                    content: ContentView::Inline(text),
                    ..
                } => Some(text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

fn open_texts(view: &SessionView) -> Vec<String> {
    view.turns
        .iter()
        .flat_map(|turn| turn.entries.iter())
        .filter_map(|entry| match entry {
            TranscriptEntry::Block(block) => match &block.state {
                BlockState::Open(open) => Some(open.text.clone()),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// A real client runtime paired with `master` through an admin-socket invite.
pub(crate) struct Connected {
    pub(crate) runtime: ClientRuntime,
    pub(crate) events: EventStream,
    pub(crate) handle: ClientHandle,
    pub(crate) master_id: id_base::MasterId,
    pub(crate) admin: AdminSocket,
    pub(crate) keys: Arc<dyn KeyStore>,
    _dir: tempfile::TempDir,
}

impl Connected {
    pub(crate) async fn start(master: &Master, client: ClientConfig) -> Self {
        let admin = AdminSocket::start(
            &master.data,
            Arc::clone(&master.runtime),
            master.connections(),
            vec![master.url.clone()],
        )
        .unwrap();
        let link = request_invite(
            admin.path(),
            "laptop",
            Duration::from_secs(600),
            Instant::now() + BOUND,
        )
        .await
        .unwrap();
        let uri = link.as_uri();
        let invite = Invite {
            master_key: MasterKey::from_bytes(unhex::<32>(param(uri, "key").unwrap())),
            label: decode(param(uri, "label").unwrap()),
            endpoints: vec![decode(param(uri, "endpoint").unwrap())],
            ticket: PairingTicket {
                invite_id: param(uri, "invite").unwrap().parse().unwrap(),
                code: PairingSecret::from_bytes(unhex::<16>(param(uri, "code").unwrap())),
                device_name: String::from("laptop"),
                device_kind: DeviceKind::Cli,
            },
        };
        let dir = tempfile::tempdir().unwrap();
        let keys: Arc<dyn KeyStore> =
            Arc::new(FileKeyStore::open(dir.path().join("keys")).unwrap());
        let registry: Arc<dyn ClientRegistry> = Arc::new(MemoryRegistry::new());
        let config = RuntimeConfig {
            client,
            ..RuntimeConfig::default()
        };
        let stores = RuntimeStores {
            registry: Some(registry),
            ..RuntimeStores::default()
        };
        let (runtime, events) = ClientRuntime::start(config, Arc::clone(&keys), stores)
            .await
            .unwrap();
        let mut handle = runtime.handle();
        let master_id = handle.add_master(invite).await.unwrap();
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let ready = handle
                .snapshot()
                .connection(master_id)
                .is_some_and(|connection| connection.phase == MasterPhase::Ready);
            if ready {
                break;
            }
            tokio::time::timeout_at(until, handle.changed())
                .await
                .expect("ready in time")
                .unwrap();
        }
        Self {
            runtime,
            events,
            handle,
            master_id,
            admin,
            keys,
            _dir: dir,
        }
    }

    /// A fake profile, the fixture project and a session on them.
    pub(crate) async fn session(&mut self, master: &Master) -> Q<id_base::SessionId> {
        let intent = self
            .handle
            .intent(Intent::Mutate(Mutation::AddProfile {
                master: self.master_id,
                name: String::from("fake"),
                provider: ProviderView::OpenAi,
                model: String::from("fake-model"),
                base_url: None,
                params: ProfileParams::default(),
                secret: None,
            }))
            .unwrap();
        let IntentReply::Profile(profile, _) = completed(&mut self.events, intent).await else {
            panic!("expected a profile");
        };
        let intent = self
            .handle
            .intent(Intent::Mutate(Mutation::RegisterProject {
                master: self.master_id,
                name: String::from("repo"),
                repo_path: master.repo.to_string_lossy().into_owned(),
                default_branch: None,
            }))
            .unwrap();
        let IntentReply::Project(project, _) = completed(&mut self.events, intent).await else {
            panic!("expected a project");
        };
        let intent = self
            .handle
            .intent(Intent::Mutate(Mutation::CreateSession {
                project: project.id,
                title: Some(String::from("e2e")),
                policy: Some(SessionPolicyChoice {
                    mode: Mode::Ask,
                    default_profile: Some(*profile.id.id()),
                }),
            }))
            .unwrap();
        let IntentReply::Session(row, _) = completed(&mut self.events, intent).await else {
            panic!("expected a session");
        };
        row.id
    }

    pub(crate) async fn stop(self) {
        self.runtime.shutdown(Instant::now() + BOUND).await.unwrap();
        self.admin.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_client_runtime_pairs_creates_a_session_streams_a_turn_and_stops_one() {
    bounded(async {
        let master = Master::start().await;
        master
            .factory
            .provider
            .push(text_round("hello from the fake model"));
        master
            .factory
            .provider
            .push(vec![start_block(), text("still thinking"), Step::Hang]);
        let mut connected = Connected::start(
            &master,
            ClientConfig {
                client_kind: String::from("cli"),
                backoff_min: Duration::from_millis(50),
                backoff_max: Duration::from_millis(200),
                ..ClientConfig::default()
            },
        )
        .await;
        let master_id = connected.master_id;
        assert_eq!(master_id, master.runtime.master_id());
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let event = tokio::time::timeout_at(until, connected.events.next())
                .await
                .expect("saved in time")
                .unwrap();
            if matches!(event, RuntimeEvent::CredentialSaved { master } if master == master_id) {
                break;
            }
        }
        connected
            .keys
            .get_device_credential(&KeyStoreCredentials::alias(master_id))
            .unwrap();
        let session = connected.session(&master).await;
        let Connected {
            ref mut events,
            ref mut handle,
            ..
        } = connected;
        handle
            .intent(Intent::OpenSession {
                session,
                deltas: DeltaPreference::On,
                follow: FollowMode::Live,
            })
            .unwrap();
        let send = |markdown: &str| {
            Intent::Mutate(Mutation::SendTurn {
                session,
                markdown: markdown.to_owned(),
                overrides: TurnOverrides::default(),
                delivery: Delivery::NextTurn,
            })
        };
        let intent = handle.intent(send("say hello")).unwrap();
        assert!(matches!(
            completed(events, intent).await,
            IntentReply::Enqueued(..)
        ));
        session_view(handle, session, |view| {
            completed_texts(view)
                .iter()
                .any(|text| text == "hello from the fake model")
        })
        .await;

        // The attention feed is followed by default; the finished turn shows up in it.
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let snapshot = handle.snapshot();
            let attention = snapshot
                .master(master_id)
                .map(|master| Arc::clone(master.attention()));
            if attention.is_some_and(|attention| {
                attention.loaded
                    && attention.entries.iter().any(|entry| {
                        entry.session == session
                            && matches!(entry.state, AttentionState::TurnFinished { .. })
                    })
            }) {
                break;
            }
            tokio::time::timeout_at(until, handle.changed())
                .await
                .expect("attention in time")
                .unwrap();
        }

        let intent = handle.intent(send("think forever")).unwrap();
        assert!(matches!(
            completed(events, intent).await,
            IntentReply::Enqueued(..)
        ));
        session_view(handle, session, |view| {
            open_texts(view)
                .iter()
                .any(|text| text.contains("still thinking"))
        })
        .await;
        let intent = handle
            .intent(Intent::Mutate(Mutation::Stop {
                session,
                request: StopRequest::RunningTurn,
            }))
            .unwrap();
        assert!(matches!(
            completed(events, intent).await,
            IntentReply::StopAccepted(..)
        ));
        session_view(handle, session, |view| {
            view.turns.len() == 2
                && view
                    .turns
                    .iter()
                    .all(|turn| matches!(turn.state, TurnState::Finished(_)))
        })
        .await;

        connected.stop().await;
        master.stop().await;
    })
    .await;
}
