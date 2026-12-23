//! Captured project environments over the wire: capture, activation, refusal of a changed
//! source, rules bound to one environment, and values that never leave the master.

use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
};

use event_records::EventBody;
use exec::{
    Environment, EnvironmentControl, EnvironmentFreshness, EnvironmentProblem, EnvironmentSpec,
    EnvironmentStore, KeptEnvironment, SourceReport,
};
use hn_code_master_endpoint::re_exports::BoxFuture;
use id_base::{ProjectId, SessionId};
use integrity_base::{EnvironmentIdentity, SourceIdentity};
use protocol::{
    ActivateEnvironment, ApprovalFilter, ApprovalSummaryW, CaptureEnvironment, ClearEnvironment,
    ClientBody, ConfigureEnvironment, Decision, DeltaMode, EnvironmentCaptureW,
    EnvironmentProblemW, EnvironmentSource, EnvironmentStateW, EnvironmentStatusW, ErrorDetail,
    GetProjectEnvironment, InspectEnvironment, ListApprovals, ListProjects, PreconditionCurrent,
    ProjectEnvironmentInfo, RespondApproval, ServerBody, StaleSource, SubId, WireCodec, WireDigest,
    WireError,
};
use tokio::sync::Semaphore;
use tracing_subscriber::{filter::LevelFilter, util::SubscriberInitExt};

use crate::{
    approvals::{attention, awaiting, tool_round, transition},
    client::{Client, error},
    fixture::{Master, WAIT, bounded, text_round},
    key,
    secrets::{Captured, contains},
    session_in,
    streaming::{body, events_until, subscribe, subscribed, turn_finished},
    turn,
};

const EVENTS: SubId = SubId(12);
/// The value of a captured variable; it may only reach processes.
const VALUE: &str = "value-only-commands-may-see";
/// Text of a failed step that names a credential.
const LEAK: &str = "token ghp_abcdefghijklmnop refused";

#[derive(Debug)]
struct Kept(u8);

impl KeptEnvironment for Kept {
    fn identity(&self) -> EnvironmentIdentity {
        environment_id(self.0)
    }
    fn source(&self) -> SourceIdentity {
        source_id(self.0)
    }
    fn commit(&self) -> &str {
        "0123abcd"
    }
    fn system(&self) -> &str {
        "x86_64-linux"
    }
    fn variables(&self) -> Vec<String> {
        vec!["MARK".to_owned(), "PATH".to_owned()]
    }
    fn environment(&self) -> Result<Environment, exec::Error> {
        Environment::standard().set("MARK", VALUE)
    }
}

const fn environment_id(byte: u8) -> EnvironmentIdentity {
    EnvironmentIdentity::from_bytes([byte; 32])
}

const fn source_id(byte: u8) -> SourceIdentity {
    SourceIdentity::from_bytes([byte + 100; 32])
}

/// A folder whose contents are one number: the source and the environment follow it.
#[derive(Debug)]
pub(crate) struct FakeEnvironments {
    contents: AtomicU8,
    kept: Mutex<HashMap<EnvironmentIdentity, Arc<Kept>>>,
    /// Each capture takes a permit before it ends.
    gate: Semaphore,
    /// Ends every step with this.
    failure: Mutex<Option<(EnvironmentProblem, &'static str)>>,
}

impl Default for FakeEnvironments {
    fn default() -> Self {
        Self {
            contents: AtomicU8::new(1),
            kept: Mutex::default(),
            gate: Semaphore::new(Semaphore::MAX_PERMITS),
            failure: Mutex::default(),
        }
    }
}

impl FakeEnvironments {
    fn now(&self) -> u8 {
        self.contents.load(Ordering::SeqCst)
    }

    fn fail(&self) -> Result<(), exec::Error> {
        match *self
            .failure
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
        {
            Some((problem, text)) => Err(failed(problem, text)),
            None => Ok(()),
        }
    }
}

fn failed(problem: EnvironmentProblem, text: &str) -> exec::Error {
    exec::Error::new(exec::ErrorKind::Environment { problem }, text)
}

impl EnvironmentStore for FakeEnvironments {
    fn inspect<'a>(
        &'a self,
        spec: &'a EnvironmentSpec,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<SourceReport, exec::Error>> {
        Box::pin(async move {
            self.fail()?;
            Ok(SourceReport {
                identity: source_id(self.now()),
                commit: "0123abcd".to_owned(),
                inputs: spec.inputs.clone(),
                files: vec!["flake.nix".to_owned()],
                variables: vec!["PATH".to_owned()],
            })
        })
    }

    fn capture<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<Arc<dyn KeptEnvironment>, exec::Error>> {
        Box::pin(async move {
            let byte = self.now();
            if source_id(byte) != source {
                return Err(failed(EnvironmentProblem::SourceChanged, "source changed"));
            }
            tokio::select! {
                biased;
                () = control.cancellation.cancelled() => {
                    return Err(failed(EnvironmentProblem::Cancelled, "capture cancelled"));
                }
                permit = self.gate.acquire() => permit.unwrap().forget(),
            }
            self.fail()?;
            let kept = Arc::new(Kept(byte));
            self.kept
                .lock()
                .unwrap()
                .insert(kept.identity(), Arc::clone(&kept));
            Ok(kept as Arc<dyn KeptEnvironment>)
        })
    }

    fn probe<'a>(
        &'a self,
        _spec: &'a EnvironmentSpec,
        source: SourceIdentity,
        _control: EnvironmentControl,
    ) -> BoxFuture<'a, Result<EnvironmentFreshness, exec::Error>> {
        Box::pin(async move {
            self.fail()?;
            Ok(if source_id(self.now()) == source {
                EnvironmentFreshness::Unchanged
            } else {
                EnvironmentFreshness::Changed {
                    reason: "flake.nix changed".to_owned(),
                }
            })
        })
    }

    fn get(&self, identity: EnvironmentIdentity) -> Option<Arc<dyn KeptEnvironment>> {
        let kept = self.kept.lock().unwrap().get(&identity).cloned()?;
        Some(kept)
    }

    fn identities(&self) -> Vec<EnvironmentIdentity> {
        self.kept.lock().unwrap().keys().copied().collect()
    }

    fn release(&self, identity: EnvironmentIdentity) -> BoxFuture<'_, Result<(), exec::Error>> {
        Box::pin(async move {
            let mut kept = self.kept.lock().unwrap();
            match kept.get(&identity) {
                None => Err(failed(EnvironmentProblem::NotFound, "not kept")),
                Some(held) if Arc::strong_count(held) > 1 => {
                    Err(failed(EnvironmentProblem::InUse, "in use"))
                }
                Some(_) => {
                    kept.remove(&identity);
                    Ok(())
                }
            }
        })
    }
}

fn info(body: ServerBody) -> ProjectEnvironmentInfo {
    match body {
        ServerBody::ProjectEnvironmentInfo(info) => info,
        other => panic!("expected an environment, got {other:?}"),
    }
}

fn state(info: ProjectEnvironmentInfo) -> EnvironmentStateW {
    info.environment.expect("configured")
}

fn precondition(error: &WireError) -> PreconditionCurrent {
    match error.detail().unwrap() {
        Some(ErrorDetail::PreconditionFailed { current }) => {
            PreconditionCurrent::from_open(&current).unwrap().unwrap()
        }
        other => panic!("expected precondition_failed, got {other:?}"),
    }
}

async fn read(client: &mut Client, project_id: ProjectId) -> ProjectEnvironmentInfo {
    let request = ClientBody::GetProjectEnvironment(GetProjectEnvironment { project_id });
    info(client.request(request).await)
}

async fn inspect(client: &mut Client, project_id: ProjectId) -> EnvironmentSource {
    let request = ClientBody::InspectEnvironment(InspectEnvironment { project_id });
    match client.request(request).await {
        ServerBody::EnvironmentSource(source) => source,
        other => panic!("not inspected: {other:?}"),
    }
}

/// Waits for the running capture to end.
async fn settled(client: &mut Client, project_id: ProjectId) -> EnvironmentStateW {
    tokio::time::timeout(WAIT, async {
        loop {
            let state = state(read(client, project_id).await);
            if !matches!(state.capture, EnvironmentCaptureW::Running { .. }) {
                return state;
            }
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the capture ended in time")
}

async fn configure(client: &mut Client, project_id: ProjectId) -> EnvironmentStateW {
    let request = ClientBody::ConfigureEnvironment(ConfigureEnvironment {
        project_id,
        expected_revision: None,
        shell: String::from("default"),
        inputs: vec![String::from("nix")],
    });
    state(info(client.request(request).await))
}

fn activation(project_id: ProjectId, identity: WireDigest) -> ClientBody {
    ClientBody::ActivateEnvironment(ActivateEnvironment {
        project_id,
        identity,
        stale: StaleSource::Refuse,
    })
}

/// Captures the current source and activates the result.
async fn capture_and_activate(client: &mut Client, project_id: ProjectId) -> WireDigest {
    let source = inspect(client, project_id).await.source;
    let request = ClientBody::CaptureEnvironment(CaptureEnvironment { project_id, source });
    info(client.request(request).await);
    let captured = settled(client, project_id).await.captured.unwrap();
    let active = info(
        client
            .request(activation(project_id, captured.identity))
            .await,
    );
    assert_eq!(active.status, EnvironmentStatusW::READY);
    captured.identity
}

async fn project_of(client: &mut Client) -> ProjectId {
    let request = ClientBody::ListProjects(ListProjects {
        include_archived: protocol::Archived::No,
    });
    match client.request(request).await {
        ServerBody::ProjectList(list) => list.projects.first().unwrap().project_id,
        other => panic!("not listed: {other:?}"),
    }
}

/// Runs a turn with one command until its approval waits.
async fn asks(master: &Master, client: &mut Client, session: SessionId) -> ApprovalSummaryW {
    master.factory.provider.push(tool_round("call"));
    master.factory.provider.push(text_round("done"));
    assert!(matches!(
        client.request(turn(session, "run the tests")).await,
        ServerBody::Enqueued(_)
    ));
    let entry = transition(client, session, |entry| awaiting(entry).is_some()).await;
    let approval = awaiting(&entry).unwrap();
    match client
        .request(ClientBody::ListApprovals(ListApprovals {
            session_id: Some(session),
            state: ApprovalFilter::Pending,
            before: None,
            limit: 10,
        }))
        .await
    {
        ServerBody::ApprovalList(list) => {
            let summary = list.approvals.into_iter().next().unwrap();
            assert_eq!(summary.approval_id, approval);
            summary
        }
        other => panic!("not listed: {other:?}"),
    }
}

fn approve(approval: &ApprovalSummaryW, remember: Option<protocol::AllowRuleSpecW>) -> ClientBody {
    ClientBody::RespondApproval(RespondApproval {
        session_id: approval.session_id,
        approval_id: approval.approval_id,
        decision: Decision::Approve,
        remember,
        idempotency_key: key(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_environment_is_captured_activated_and_cleared_and_a_changed_source_is_refused() {
    bounded(async {
        let master = Master::start().await;
        for codec in [WireCodec::Postcard, WireCodec::Json] {
            master.environments.contents.store(1, Ordering::SeqCst);
            let mut client = Client::paired(&master, codec).await;
            session_in(&master, &mut client, protocol::Mode::AGENT).await;
            let project = project_of(&mut client).await;
            let configured = configure(&mut client, project).await;
            assert_eq!(configured.active, None);

            let source = inspect(&mut client, project).await;
            assert_eq!(source.files, ["flake.nix"]);
            assert_eq!(source.files_total, 1);
            master.environments.contents.store(2, Ordering::SeqCst);
            // The user approved another source than the folder has now.
            let request = ClientBody::CaptureEnvironment(CaptureEnvironment {
                project_id: project,
                source: source.source,
            });
            info(client.request(request).await);
            let state = settled(&mut client, project).await;
            assert!(matches!(
                state.capture,
                EnvironmentCaptureW::Failed {
                    problem: EnvironmentProblemW::SOURCE_CHANGED,
                    ..
                }
            ));

            let identity = capture_and_activate(&mut client, project).await;
            let active = read(&mut client, project).await;
            assert_eq!(active.status, EnvironmentStatusW::READY);
            let stored = active.environment.unwrap();
            assert_eq!(stored.active.unwrap().captured.identity, identity);

            master.environments.contents.store(3, Ordering::SeqCst);
            let source = inspect(&mut client, project).await.source;
            let request = ClientBody::CaptureEnvironment(CaptureEnvironment {
                project_id: project,
                source,
            });
            info(client.request(request).await);
            let newer = settled(&mut client, project).await.captured.unwrap();
            master.environments.contents.store(4, Ordering::SeqCst);
            let stale = error(client.request(activation(project, newer.identity)).await);
            assert_eq!(
                precondition(&stale),
                PreconditionCurrent::Environment(EnvironmentProblemW::SOURCE_CHANGED)
            );

            let unknown = error(
                client
                    .request(activation(project, WireDigest::from_bytes([0xee; 32])))
                    .await,
            );
            assert_eq!(
                unknown.detail().unwrap(),
                Some(ErrorDetail::NotFound {
                    entity: protocol::NotFoundEntity::ENVIRONMENT
                })
            );

            let current = state_revision(&mut client, project).await;
            let clear = |expected_revision| {
                ClientBody::ClearEnvironment(ClearEnvironment {
                    project_id: project,
                    expected_revision,
                })
            };
            let conflict = error(client.request(clear(current + 7)).await);
            assert_eq!(
                precondition(&conflict),
                PreconditionCurrent::Revision(current)
            );
            let cleared = info(client.request(clear(current)).await);
            assert_eq!(cleared.status, EnvironmentStatusW::BASELINE);
        }
        master.stop().await;
    })
    .await;
}

async fn state_revision(client: &mut Client, project: ProjectId) -> u32 {
    state(read(client, project).await).revision
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_remembered_rule_holds_only_in_its_environment() {
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session_in(&master, &mut client, protocol::Mode::AGENT).await;
        let project = project_of(&mut client).await;
        attention(&mut client, None).await;

        // Under the baseline, everything `run_command` does is remembered.
        let baseline = asks(&master, &mut client, session).await;
        assert_eq!(baseline.environment, None);
        let any = protocol::RuleMatcher::Any.to_open().unwrap();
        let rule = baseline
            .remember_scopes
            .iter()
            .find(|scope| scope.matcher == any)
            .expect("an offer for every command")
            .clone();
        assert_eq!(rule.environment, None);
        let answer = client.request(approve(&baseline, Some(rule.clone()))).await;
        assert!(matches!(answer, ServerBody::ApprovalResponded(_)));

        configure(&mut client, project).await;
        let identity = capture_and_activate(&mut client, project).await;
        let bound = asks(&master, &mut client, session).await;
        assert_eq!(bound.environment, Some(identity));
        let offered = bound
            .remember_scopes
            .iter()
            .find(|scope| scope.matcher == any)
            .unwrap()
            .clone();
        assert_eq!(offered.environment, Some(identity));
        // The baseline's rule is not what this approval offers.
        error(client.request(approve(&bound, Some(rule))).await);
        let answer = client.request(approve(&bound, Some(offered))).await;
        assert!(matches!(answer, ServerBody::ApprovalResponded(_)));

        subscribed(
            &mut client,
            EVENTS,
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let mut events = Vec::new();
        let finished = std::cell::Cell::new(0);
        events_until(&mut client, EVENTS, &mut events, |body| {
            finished.set(finished.get() + usize::from(turn_finished(body)));
            finished.get() == 2
        })
        .await;
        let started: Vec<_> = events
            .iter()
            .filter_map(|event| match body(event) {
                EventBody::ToolCallStarted(started) => Some(started.environment),
                _ => None,
            })
            .collect();
        let identity = EnvironmentIdentity::from_bytes(identity.into_bytes());
        assert!(started.contains(&None) && started.contains(&Some(identity)));
        let get = protocol::GetSession {
            session_id: session,
        };
        let ServerBody::SessionDetail(detail) = client.request(ClientBody::GetSession(get)).await
        else {
            panic!("no detail");
        };
        let rules = detail.policy.allow_rules.iter();
        let bound: Vec<_> = rules.filter_map(|rule| rule.environment).collect();
        assert_eq!(bound.len(), 1, "one rule of two is bound");
        assert_eq!(bound[0].into_bytes(), *identity.as_bytes());
        master.stop().await;
    })
    .await;
}

#[tokio::test]
async fn values_and_failure_texts_never_reach_frames_and_values_never_reach_logs() {
    let logs = Captured::default();
    let writer = logs.clone();
    let _guard = tracing_subscriber::fmt()
        .with_max_level(LevelFilter::TRACE)
        .with_writer(move || writer.clone())
        .finish()
        .set_default();
    bounded(async {
        let master = Master::start().await;
        let mut client = Client::paired(&master, WireCodec::Json).await;
        let session = session_in(&master, &mut client, protocol::Mode::AGENT).await;
        let project = project_of(&mut client).await;
        attention(&mut client, None).await;
        configure(&mut client, project).await;
        capture_and_activate(&mut client, project).await;
        let approval = asks(&master, &mut client, session).await;
        client.request(approve(&approval, None)).await;
        subscribed(
            &mut client,
            EVENTS,
            subscribe(session, None, DeltaMode::Off),
        )
        .await;
        let mut events = Vec::new();
        events_until(&mut client, EVENTS, &mut events, turn_finished).await;

        for problem in [EnvironmentProblem::Secret, EnvironmentProblem::Io] {
            *master.environments.failure.lock().unwrap() = Some((problem, LEAK));
            let request = ClientBody::InspectEnvironment(InspectEnvironment {
                project_id: project,
            });
            let refused = error(client.request(request).await);
            assert!(!refused.message.contains("ghp_"), "{refused:?}");
        }
        for event in &events {
            assert!(!contains(event.record.as_slice(), VALUE.as_bytes()));
        }
        for frame in &client.seen {
            assert!(!contains(frame, VALUE.as_bytes()));
            assert!(!contains(frame, b"ghp_"));
        }
        master.stop().await;
        let logs = logs.0.lock().unwrap().clone();
        assert!(!logs.is_empty(), "logs were captured");
        assert!(!contains(&logs, VALUE.as_bytes()));
    })
    .await;
}
