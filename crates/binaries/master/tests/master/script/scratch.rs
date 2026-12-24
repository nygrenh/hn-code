//! Scratch files over the protocol, and a plan drafted there, with a real client.
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};

use client_runtime::{
    ClientHandle, ClientRuntime, EventStream, Invite, MasterKey, MemoryRegistry, RuntimeConfig,
    RuntimeEvent, RuntimeStores,
    re_exports::{
        KeyStore, SessionId,
        view::{
            ClientEvent, DeltaPreference, DeviceKind, FollowMode, Intent, IntentFailure,
            IntentReply, IntentStatus, InviteParts, MAX_SCRATCH_ENTRIES, MasterPhase, Q,
            ReadRequest, RpcFailureDetail, ScratchEntryView, ScratchFile, ScratchFileStep,
            ScratchProblem,
        },
    },
};
use key_store::FileKeyStore;
use tokio::time::timeout_at;

use super::world::{Defaults, World};

const BOUND: Duration = Duration::from_secs(60);
/// Small, so that a plan takes several parts.
const CHUNK: u32 = 1000;

/// A client of its own, paired with the running master.
struct Client {
    runtime: ClientRuntime,
    handle: ClientHandle,
    events: EventStream,
    session: Q<SessionId>,
}

impl Client {
    async fn pair(world: &World, session: &str) -> Self {
        let invited = world.dirs.master(&["invite", "--label", "files"]).await;
        assert_eq!(invited.code, 0, "{invited:?}");
        let invite: InviteParts = invited.stdout.trim().parse().unwrap();
        let keys = world.dirs.path().join("client-keys");
        let keys: Arc<dyn KeyStore> = Arc::new(FileKeyStore::open(keys).unwrap());
        let stores = RuntimeStores {
            registry: Some(Arc::new(MemoryRegistry::new())),
            ..RuntimeStores::default()
        };
        let (runtime, events) = ClientRuntime::start(RuntimeConfig::default(), keys, stores)
            .await
            .unwrap();
        let mut handle = runtime.handle();
        let master = handle
            .add_master(Invite {
                master_key: MasterKey::from_bytes(*invite.master_key()),
                label: "files".to_owned(),
                endpoints: invite.endpoints().to_vec(),
                ticket: invite.ticket("files".to_owned(), DeviceKind::Cli),
            })
            .await
            .unwrap();
        let until = tokio::time::Instant::now() + BOUND;
        while handle
            .snapshot()
            .connection(master)
            .is_none_or(|connection| connection.phase != MasterPhase::Ready)
        {
            timeout_at(until, handle.changed())
                .await
                .expect("ready in time")
                .unwrap();
        }
        Self {
            runtime,
            handle,
            events,
            session: Q::new(master, session.parse().unwrap()),
        }
    }

    async fn ask(&mut self, read: ReadRequest) -> Result<IntentReply, IntentFailure> {
        let asked = self.handle.intent(Intent::Read(read)).unwrap();
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let event = timeout_at(until, self.events.next())
                .await
                .expect("answered in time")
                .unwrap();
            if let RuntimeEvent::Client(ClientEvent::Intent { id, status, .. }) = event
                && id == asked
            {
                match status {
                    IntentStatus::Completed(reply) => return Ok(reply),
                    IntentStatus::Failed(failure) => return Err(failure),
                    _ => {}
                }
            }
        }
    }

    async fn list(&mut self, path: &str) -> Vec<ScratchEntryView> {
        let read = ReadRequest::ListScratch {
            session: self.session,
            path: path.to_owned(),
            after: None,
            limit: u16::try_from(MAX_SCRATCH_ENTRIES).unwrap(),
        };
        match self.ask(read).await {
            Ok(IntentReply::ScratchPage(page)) => {
                assert_eq!(page.next, None);
                page.entries
            }
            other => panic!("not listed: {other:?}"),
        }
    }

    async fn read(&mut self, path: &str) -> Result<String, IntentFailure> {
        let mut file = ScratchFile::new(self.session, path.to_owned(), CHUNK, 1024 * 1024).unwrap();
        let mut step = file.start();
        loop {
            let read = match step {
                ScratchFileStep::Read(read) => read,
                ScratchFileStep::Done(contents) => {
                    return Ok(contents.text().unwrap().to_owned());
                }
            };
            step = match self.ask(read).await {
                Ok(IntentReply::ScratchChunk(chunk)) => file.push(chunk).unwrap(),
                Ok(other) => panic!("not a part: {other:?}"),
                Err(failure) => file.failed(failure)?,
            };
        }
    }

    /// Where the master says the scratch folder is.
    async fn root(&mut self) -> String {
        match self.ask(ReadRequest::GetSession(self.session)).await {
            Ok(IntentReply::SessionDetail(detail)) => {
                detail.scratch_root.as_deref().expect("known").to_owned()
            }
            other => panic!("no detail: {other:?}"),
        }
    }

    /// The titles and texts of the session's plans, once there are any.
    async fn plans(&mut self) -> Vec<(String, String)> {
        let open = Intent::OpenSession {
            session: self.session,
            deltas: DeltaPreference::Off,
            follow: FollowMode::Live,
        };
        self.handle.intent(open).unwrap();
        let until = tokio::time::Instant::now() + BOUND;
        loop {
            let plans: Vec<_> = self
                .handle
                .snapshot()
                .session(self.session)
                .into_iter()
                .flat_map(|view| view.plans.all.clone())
                .map(|plan| (plan.title.clone(), plan.body.clone()))
                .collect();
            if !plans.is_empty() {
                return plans;
            }
            timeout_at(until, self.handle.changed())
                .await
                .expect("a plan in time")
                .unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scripts_and_commands_use_the_folder_that_clients_are_told() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("agent").await;
    let mut client = Client::pair(&world, &session).await;
    let root = client.root().await;
    assert!(!Path::new(&root).exists(), "asking makes no folder");
    let told = world
        .script(
            &session,
            r##"
(SCRATCH / "plan.md").write_text("x")
shell = (await tools.run_command(command='printf %s "$HN_CODE_SCRATCH"'))["output"].strip()
print(f"{SCRATCH}/plan.md and {shell}/plan.md")
"##,
        )
        .await;
    let named = format!("{root}/plan.md and {root}/plan.md");
    assert!(told.contains(&named), "{named} in {told}");
    assert!(Path::new(&root).join("plan.md").exists());
    client
        .runtime
        .shutdown(Instant::now() + BOUND)
        .await
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_plan_drafted_in_scratch_is_kept_as_proposed_and_its_files_are_readable() {
    let world = World::new(Defaults::Allow).await;
    let session = world.session("plan").await;
    let mut client = Client::pair(&world, &session).await;
    assert_eq!(client.list("").await, [], "no scratch folder yet");

    let told = world
        .script(
            &session,
            r##"
(SCRATCH / "notes").mkdir()
(SCRATCH / "notes/api.md").write_text("é" * 3000)
plan = SCRATCH / "plan.md"
plan.write_text("# Goal\n")
with open(plan, "a") as file:
    file.write("See notes/api.md\n" * 200)
propose_plan("Add retry", plan)
plan.write_text("edited later")
"##,
        )
        .await;
    assert!(!told.contains("Error"), "{told}");

    let proposed = format!("# Goal\n{}", "See notes/api.md\n".repeat(200));
    let plans = client.plans().await;
    assert_eq!(plans, [("Add retry".to_owned(), proposed)]);

    let names = |entries: &[ScratchEntryView]| -> Vec<String> {
        entries
            .iter()
            .map(|entry| entry.name.as_str().to_owned())
            .collect()
    };
    assert_eq!(names(&client.list("").await), ["notes", "plan.md"]);
    let notes = client.list("notes").await;
    assert_eq!(names(&notes), ["api.md"]);
    assert_eq!(notes[0].size, 6000);
    let path = notes[0].name.path_in("notes").unwrap();
    assert_eq!(client.read(&path).await.unwrap(), "é".repeat(3000));
    assert_eq!(client.read("plan.md").await.unwrap(), "edited later");

    let outside = client.read("../session.db").await.unwrap_err();
    assert!(
        matches!(&outside, IntentFailure::Rejected(rpc)
            if rpc.detail == RpcFailureDetail::Scratch(ScratchProblem::Outside)),
        "{outside:?}"
    );
    client
        .runtime
        .shutdown(Instant::now() + BOUND)
        .await
        .unwrap();
}
