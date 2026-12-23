//! Captured environments over their life: capture, activation, restart, staleness, release.
use crate::prelude::*;

use std::{
    future::{Future, poll_fn},
    sync::{Arc, atomic::Ordering},
    task::Poll,
    time::Duration,
};

use catalog::{
    CaptureFailure, CapturePhase, CaptureState, EnvironmentConfig, EnvironmentInput, Precondition,
    Project, Revision, ShellName, StalePolicy,
};
use exec::{CommandEnvironment, EnvironmentProblem, EnvironmentStore as _};
use session_runtime::re_exports::EnvironmentAnswer;
use tokio::{sync::Semaphore, time::timeout};

use super::fixtures::{
    Env, WAIT, device, environment_id, key, register, shutdown, source_id, wait_for,
};
use crate::{
    ActivateEnvironment, CaptureEnvironment, ConfigureEnvironment, EnvironmentStatus,
    EnvironmentView, MasterRuntime,
};

fn shell(inputs: &[&str]) -> EnvironmentConfig {
    let inputs = inputs
        .iter()
        .map(|input| EnvironmentInput::try_from(*input).expect("input"))
        .collect();
    EnvironmentConfig::new(ShellName::try_from("default").expect("shell"), inputs).expect("config")
}

async fn configured(runtime: &MasterRuntime, project: &Project) -> EnvironmentView {
    let command = ConfigureEnvironment {
        project_id: project.project_id,
        expected_revision: None,
        config: shell(&["rust-toolchain.toml"]),
    };
    timeout(WAIT, runtime.configure_environment(command))
        .await
        .expect("in time")
        .expect("configure")
}

async fn view(runtime: &MasterRuntime, project: &Project) -> EnvironmentView {
    timeout(WAIT, runtime.project_environment(project.project_id))
        .await
        .expect("in time")
        .expect("read")
}

async fn start_capture(
    runtime: &MasterRuntime,
    project: &Project,
    contents: u8,
) -> Result<EnvironmentView, Error> {
    let command = CaptureEnvironment {
        project_id: project.project_id,
        source: source_id(contents),
    };
    timeout(WAIT, runtime.capture_environment(command, device()))
        .await
        .expect("in time")
}

/// Waits for the end of a capture.
async fn settled(runtime: &MasterRuntime, project: &Project) -> EnvironmentView {
    wait_for("the capture to end", || async {
        let view = view(runtime, project).await;
        let running = matches!(
            view.environment.as_ref()?.capture,
            CaptureState::Running { .. }
        );
        (!running).then_some(view)
    })
    .await
}

async fn activate(
    runtime: &MasterRuntime,
    project: &Project,
    contents: u8,
    stale: StalePolicy,
) -> Result<EnvironmentView, Error> {
    let command = ActivateEnvironment {
        project_id: project.project_id,
        identity: environment_id(contents),
        stale,
    };
    timeout(WAIT, runtime.activate_environment(command, device()))
        .await
        .expect("in time")
}

/// A project whose environment `contents` is captured and active.
async fn active(env: &Env, contents: u8) -> (MasterRuntime, Project) {
    env.environments.set_contents(contents);
    let runtime = env.start().await;
    let project = register(&runtime, env).await;
    configured(&runtime, &project).await;
    start_capture(&runtime, &project, contents)
        .await
        .expect("capture");
    settled(&runtime, &project).await;
    activate(&runtime, &project, contents, StalePolicy::Refuse)
        .await
        .expect("activate");
    (runtime, project)
}

async fn acquire(runtime: &MasterRuntime, project: &Project) -> EnvironmentAnswer {
    let commands = runtime.commands_of(project.project_id);
    timeout(WAIT, commands.acquire()).await.expect("in time")
}

async fn ready(runtime: &MasterRuntime, project: &Project) -> CommandEnvironment {
    match acquire(runtime, project).await {
        EnvironmentAnswer::Ready(environment) => environment,
        EnvironmentAnswer::Refused(text) => panic!("refused: {text}"),
    }
}

async fn refusal(runtime: &MasterRuntime, project: &Project) -> String {
    match acquire(runtime, project).await {
        EnvironmentAnswer::Ready(environment) => panic!("ready: {environment:?}"),
        EnvironmentAnswer::Refused(text) => text,
    }
}

fn failure(view: &EnvironmentView) -> Option<CaptureFailure> {
    match view.environment.as_ref()?.capture {
        CaptureState::Failed { failure, .. } => Some(failure),
        _ => None,
    }
}

const fn problem(problem: EnvironmentProblem) -> ErrorKind {
    ErrorKind::Environment { problem }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_is_used_only_after_its_activation() {
    let env = Env::new(Vec::new());
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    assert_eq!(view(&runtime, &project).await.environment, None);
    let waiting = ready(&runtime, &project).await;
    assert_eq!(waiting.identity(), None);
    configured(&runtime, &project).await;
    let report = runtime
        .inspect_environment(project.project_id)
        .await
        .expect("inspect");
    assert_eq!(report.identity, source_id(1));
    let specs = env.environments.specs.lock().expect("lock").clone();
    let spec = specs.first().expect("one request");
    assert_eq!(spec.inputs, ["rust-toolchain.toml"]);
    assert_eq!(spec.root.as_os_str(), project.repo_path.as_str());

    let started = start_capture(&runtime, &project, 1).await.expect("capture");
    assert!(matches!(
        started.environment.expect("stored").capture,
        CaptureState::Running { .. }
    ));
    let captured = settled(&runtime, &project).await;
    assert_eq!(captured.status, EnvironmentStatus::Baseline);
    assert_eq!(ready(&runtime, &project).await.identity(), None);
    assert!(waiting.is_active());

    let active = activate(&runtime, &project, 1, StalePolicy::Refuse)
        .await
        .expect("activate");
    assert_eq!(active.status, EnvironmentStatus::Ready);
    // The first activation refuses calls that waited with the baseline.
    assert!(!waiting.is_active());
    let environment = ready(&runtime, &project).await;
    assert_eq!(environment.identity(), Some(environment_id(1)));
    assert!(environment.is_active());
    let revision = active.environment.expect("stored").revision;

    let again = activate(&runtime, &project, 1, StalePolicy::Refuse)
        .await
        .expect("repeat");
    assert_eq!(again.environment.expect("stored").revision, revision);
    let cleared = runtime
        .clear_environment(project.project_id, revision)
        .await
        .expect("clear");
    assert_eq!(cleared.status, EnvironmentStatus::Baseline);
    assert!(!environment.is_active());
    assert_eq!(ready(&runtime, &project).await.identity(), None);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_keeps_the_active_environment() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    shutdown(runtime).await;
    let runtime = env.start().await;
    let environment = ready(&runtime, &project).await;
    assert_eq!(environment.identity(), Some(environment_id(1)));
    assert_eq!(env.environments.captures.load(Ordering::SeqCst), 1);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_environment_refuses_commands_and_never_falls_back() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    shutdown(runtime).await;
    env.environments.lose();
    let runtime = env.start().await;
    assert_eq!(
        view(&runtime, &project).await.status,
        EnvironmentStatus::Unavailable
    );
    let text = refusal(&runtime, &project).await;
    assert!(text.contains("not available on this machine"), "{text}");
    let error = activate(&runtime, &project, 1, StalePolicy::Accept)
        .await
        .expect_err("not kept");
    assert_eq!(error.kind(), problem(EnvironmentProblem::NotFound));
    shutdown(runtime).await;
}

/// A client's request can time out at any point of a change.
#[tokio::test(flavor = "multi_thread")]
async fn a_change_dropped_at_any_point_never_leaves_the_old_environment_in_use() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    for polls in 1..200 {
        let stored = view(&runtime, &project).await.environment;
        let revision = stored.expect("configured").revision;
        {
            let mut clear = std::pin::pin!(runtime.clear_environment(project.project_id, revision));
            for _poll in 0..polls {
                let ended =
                    poll_fn(|context| Poll::Ready(clear.as_mut().poll(context).is_ready())).await;
                assert!(!ended, "dropping it after the commit was never tried");
                // The database works on without the future.
                tokio::time::sleep(Duration::from_millis(polls % 4)).await;
            }
        }
        let used = match acquire(&runtime, &project).await {
            EnvironmentAnswer::Ready(environment) => environment.identity(),
            EnvironmentAnswer::Refused(text) => panic!("the state is known again: {text}"),
        };
        // Whatever the dropped change still does, it happened before that answer.
        tokio::time::sleep(Duration::from_millis(20)).await;
        let after = view(&runtime, &project).await;
        assert_eq!(after.environment.is_none(), used.is_none());
        if used.is_none() {
            assert_eq!(after.status, EnvironmentStatus::Baseline);
            break;
        }
        assert_eq!(after.status, EnvironmentStatus::Ready);
    }
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_environment_is_refused_until_exactly_it_is_accepted() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    let held = ready(&runtime, &project).await;
    env.environments.set_contents(2);
    let text = refusal(&runtime, &project).await;
    assert!(text.contains("flake.nix changed"), "{text}");
    let error = activate(&runtime, &project, 1, StalePolicy::Refuse)
        .await
        .expect_err("stale");
    assert_eq!(error.kind(), problem(EnvironmentProblem::SourceChanged));

    activate(&runtime, &project, 1, StalePolicy::Accept)
        .await
        .expect("accept");
    let probes = env.environments.probes.load(Ordering::SeqCst);
    let environment = ready(&runtime, &project).await;
    assert_eq!(environment.identity(), Some(environment_id(1)));
    assert_eq!(env.environments.probes.load(Ordering::SeqCst), probes);
    // Accepting changes who decides about the source, not the environment.
    assert!(held.is_active());

    // The acceptance does not pass on to the next capture.
    start_capture(&runtime, &project, 2).await.expect("capture");
    settled(&runtime, &project).await;
    activate(&runtime, &project, 2, StalePolicy::Refuse)
        .await
        .expect("activate");
    assert!(!held.is_active());
    env.environments.set_contents(3);
    refusal(&runtime, &project).await;
    // Unknown freshness refuses too.
    let failure = (EnvironmentProblem::Io, "git did not answer");
    *env.environments.failure.lock().expect("lock") = Some(failure);
    let text = refusal(&runtime, &project).await;
    assert!(text.contains("git did not answer"), "{text}");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn returning_to_an_identity_makes_its_calls_valid_again() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    let first = ready(&runtime, &project).await;
    for contents in [2, 1] {
        env.environments.set_contents(contents);
        start_capture(&runtime, &project, contents)
            .await
            .expect("capture");
        settled(&runtime, &project).await;
        activate(&runtime, &project, contents, StalePolicy::Refuse)
            .await
            .expect("activate");
        assert_eq!(first.is_active(), contents == 1);
    }
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unused_environment_is_released_once_no_call_holds_it() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    let held = ready(&runtime, &project).await;
    for contents in [2, 3] {
        env.environments.set_contents(contents);
        start_capture(&runtime, &project, contents)
            .await
            .expect("capture");
        settled(&runtime, &project).await;
        activate(&runtime, &project, contents, StalePolicy::Refuse)
            .await
            .expect("activate");
    }
    let mut kept = env.environments.identities();
    kept.sort_unstable();
    assert_eq!(kept, [environment_id(1), environment_id(3)]);
    drop(held);
    shutdown(runtime).await;
    let runtime = env.start().await;
    assert_eq!(env.environments.identities(), [environment_id(3)]);
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_capture_cut_off_by_a_stop_or_a_crash_ends_as_interrupted() {
    let mut env = Env::new(Vec::new());
    Arc::get_mut(&mut env.environments).expect("unshared").gate = Semaphore::new(0);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    configured(&runtime, &project).await;
    start_capture(&runtime, &project, 1).await.expect("capture");
    shutdown(runtime).await;
    let runtime = env.start().await;
    let stopped = view(&runtime, &project).await;
    assert_eq!(failure(&stopped), Some(CaptureFailure::Interrupted));

    start_capture(&runtime, &project, 1).await.expect("capture");
    // Dropped without a shutdown, so the task records nothing.
    drop(runtime);
    let runtime = wait_for("the data directory lock", || async {
        env.try_start(super::fixtures::config(|_| {})).await.ok()
    })
    .await;
    let crashed = view(&runtime, &project).await;
    assert_eq!(failure(&crashed), Some(CaptureFailure::Interrupted));
    env.environments.gate.add_permits(1);
    start_capture(&runtime, &project, 1).await.expect("retry");
    let done = settled(&runtime, &project).await;
    assert_eq!(
        done.environment.expect("stored").summary().capture,
        CapturePhase::Idle
    );
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn one_capture_runs_at_a_time_and_can_be_cancelled_or_cleared() {
    let mut env = Env::new(Vec::new());
    Arc::get_mut(&mut env.environments).expect("unshared").gate = Semaphore::new(0);
    let runtime = env.start().await;
    let project = register(&runtime, &env).await;
    let missing = start_capture(&runtime, &project, 1)
        .await
        .expect_err("not configured");
    assert!(matches!(
        missing.kind(),
        ErrorKind::Catalog {
            kind: catalog::ErrorKind::NotFound { .. }
        }
    ));
    configured(&runtime, &project).await;
    start_capture(&runtime, &project, 1).await.expect("capture");
    // The same request again is a retry, another source is a second capture.
    start_capture(&runtime, &project, 1).await.expect("retry");
    let second = start_capture(&runtime, &project, 2)
        .await
        .expect_err("second");
    let busy = ErrorKind::Catalog {
        kind: catalog::ErrorKind::PreconditionFailed {
            reason: Precondition::CaptureRunning,
        },
    };
    assert_eq!(second.kind(), busy);
    runtime
        .cancel_environment_capture(project.project_id)
        .await
        .expect("cancel");
    let cancelled = settled(&runtime, &project).await;
    assert_eq!(failure(&cancelled), Some(CaptureFailure::Cancelled));

    start_capture(&runtime, &project, 1).await.expect("capture");
    let revision = view(&runtime, &project)
        .await
        .environment
        .expect("stored")
        .revision;
    let stale = runtime
        .clear_environment(project.project_id, Revision::MIN)
        .await
        .expect_err("stale");
    assert_eq!(stale.kind(), ErrorKind::StaleRevision { current: revision });
    runtime
        .clear_environment(project.project_id, revision)
        .await
        .expect("clear");
    // The cancelled capture must not write into the next configuration.
    configured(&runtime, &project).await;
    env.environments.gate.add_permits(1);
    wait_for("a new capture", || async {
        start_capture(&runtime, &project, 1).await.ok()
    })
    .await;
    let done = settled(&runtime, &project).await;
    assert_eq!(failure(&done), None);
    assert!(done.environment.expect("stored").captured.is_some());
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_capture_keeps_the_active_environment_and_says_why() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    let changed = start_capture(&runtime, &project, 2).await.expect("capture");
    assert!(changed.environment.is_some());
    let view = settled(&runtime, &project).await;
    assert_eq!(failure(&view), Some(CaptureFailure::SourceChanged));
    assert_eq!(view.status, EnvironmentStatus::Ready);
    assert_eq!(
        ready(&runtime, &project).await.identity(),
        Some(environment_id(1))
    );
    let failure = (EnvironmentProblem::Unavailable, "nix is not installed");
    *env.environments.failure.lock().expect("lock") = Some(failure);
    let error = runtime
        .inspect_environment(project.project_id)
        .await
        .expect_err("no nix");
    assert_eq!(error.kind(), problem(EnvironmentProblem::Unavailable));
    assert_eq!(error.to_string(), "nix is not installed");
    shutdown(runtime).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_project_refuses_changes() {
    let env = Env::new(Vec::new());
    let (runtime, project) = active(&env, 1).await;
    runtime
        .archive_project(project.project_id, device(), key())
        .await
        .expect("archive");
    let archived = ErrorKind::Catalog {
        kind: catalog::ErrorKind::PreconditionFailed {
            reason: Precondition::ProjectArchived,
        },
    };
    let error = start_capture(&runtime, &project, 1)
        .await
        .expect_err("archived");
    assert_eq!(error.kind(), archived);
    let error = activate(&runtime, &project, 1, StalePolicy::Accept)
        .await
        .expect_err("archived");
    assert_eq!(error.kind(), archived);
    shutdown(runtime).await;
}
