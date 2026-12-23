//! The command environment page: its requests, approvals and polling.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use std::time::{Duration, Instant};

use client_state::re_exports::{EnvironmentIdentity, SourceIdentity, Timestamp};
use client_state::view::{
    Actor, CaptureStateView, EnvironmentChange, EnvironmentProblem, IntentFailure,
    PreconditionView, ProjectEnvironmentView, ReadRequest, RpcFailure, RpcFailureDetail,
    SourceState, StaleSource,
};

use super::*;
use crate::demo::environment::{environment, source};
use crate::environment::{EnvironmentMsg, Step};

fn at() -> Timestamp {
    Timestamp::from_unix_millis(1_000).unwrap()
}

fn env(app: &mut App, message: EnvironmentMsg) {
    drop(app.update(Message::Environment(message)));
}

fn state(app: &App) -> &crate::environment::EnvironmentPage {
    app.layers.environment().unwrap()
}

fn answer(app: &mut App, id: IntentId, view: ProjectEnvironmentView) {
    reply(app, id, IntentReply::ProjectEnvironment(Box::new(view)));
}

/// The single request sent since the last take.
fn sent(recorder: &Recorder) -> (IntentId, Intent) {
    let mut sent = recorder.take();
    assert_eq!(sent.len(), 1, "{sent:?}");
    sent.remove(0)
}

/// An open page showing `view`, with `n` as the source in the project's files.
fn opened(view: impl Fn(Q<ProjectId>) -> ProjectEnvironmentView, n: u8) -> (App, Arc<Recorder>) {
    let (mut app, recorder) = demo();
    let project = app.model.list.projects[0].id;
    env(&mut app, EnvironmentMsg::Open(project));
    let (id, asked) = sent(&recorder);
    assert_eq!(
        asked,
        Intent::Read(ReadRequest::GetProjectEnvironment(project))
    );
    answer(&mut app, id, view(project));
    let (id, asked) = sent(&recorder);
    assert_eq!(
        asked,
        Intent::Read(ReadRequest::InspectEnvironment(project))
    );
    let source = Box::new(source(project, n));
    reply(&mut app, id, IntentReply::EnvironmentSource(source));
    (app, recorder)
}

fn idle(project: Q<ProjectId>) -> ProjectEnvironmentView {
    environment(project, at(), CaptureStateView::Idle, false)
}

fn running(project: Q<ProjectId>) -> ProjectEnvironmentView {
    let capture = CaptureStateView::Running {
        source: SourceIdentity::from_bytes([1; 32]),
        at: at(),
        by: Actor::Master,
    };
    environment(project, at(), capture, false)
}

#[test]
fn a_capture_sends_exactly_the_reviewed_source() {
    let (mut app, recorder) = opened(idle, 1);
    assert_eq!(state(&app).source_state(), SourceState::Current);
    env(&mut app, EnvironmentMsg::Capture);
    assert!(recorder.take().is_empty(), "nothing was reviewed yet");

    env(&mut app, EnvironmentMsg::ReviewSource);
    let (id, _) = sent(&recorder);
    env(&mut app, EnvironmentMsg::Capture);
    assert!(recorder.take().is_empty(), "the review is still being read");
    let project = state(&app).project;
    let reviewed = Box::new(source(project, 7));
    reply(&mut app, id, IntentReply::EnvironmentSource(reviewed));
    env(&mut app, EnvironmentMsg::Capture);
    let (id, asked) = sent(&recorder);
    let source = SourceIdentity::from_bytes([7; 32]);
    let change = EnvironmentChange::Capture { source };
    assert_eq!(asked, Intent::ChangeEnvironment { project, change });

    env(&mut app, EnvironmentMsg::Capture);
    assert!(recorder.take().is_empty(), "one change at a time");
    answer(&mut app, id, running(project));
    assert_eq!(state(&app).step, Step::Overview);
}

#[test]
fn a_waiting_capture_is_used_only_after_its_own_review() {
    let waiting = |project| environment(project, at(), CaptureStateView::Idle, true);
    let (mut app, recorder) = opened(waiting, 2);
    env(&mut app, EnvironmentMsg::Activate);
    assert!(recorder.take().is_empty());
    let identity = EnvironmentIdentity::from_bytes([2; 32]);
    env(
        &mut app,
        EnvironmentMsg::ReviewCapture(identity, StaleSource::Refuse),
    );
    env(&mut app, EnvironmentMsg::Activate);
    let (_, asked) = sent(&recorder);
    let project = state(&app).project;
    let change = EnvironmentChange::Activate {
        identity,
        stale: StaleSource::Refuse,
    };
    assert_eq!(asked, Intent::ChangeEnvironment { project, change });
}

#[test]
fn a_changed_source_shows_as_stale_and_a_refusal_stays_visible() {
    let (mut app, recorder) = opened(idle, 9);
    assert_eq!(state(&app).source_state(), SourceState::Changed);
    let identity = EnvironmentIdentity::from_bytes([1; 32]);
    env(
        &mut app,
        EnvironmentMsg::ReviewCapture(identity, StaleSource::Accept),
    );
    env(&mut app, EnvironmentMsg::Activate);
    let (id, _) = sent(&recorder);
    let problem = PreconditionView::Environment(EnvironmentProblem::NotKept);
    let failure = IntentFailure::Conflict(RpcFailure {
        code: client_state::view::RpcCode::PreconditionFailed,
        message: "the environment is not kept".into(),
        retry_after_ms: None,
        detail: RpcFailureDetail::Precondition(problem),
    });
    let status = IntentStatus::Failed(failure.clone());
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    assert_eq!(state(&app).failure, Some(failure.clone()));
    let (id, asked) = sent(&recorder);
    let project = state(&app).project;
    assert_eq!(
        asked,
        Intent::Read(ReadRequest::GetProjectEnvironment(project))
    );
    answer(&mut app, id, idle(project));
    assert_eq!(state(&app).failure, Some(failure));
}

#[test]
fn a_clear_is_confirmed_and_names_the_revision_shown() {
    let (mut app, recorder) = opened(idle, 1);
    env(&mut app, EnvironmentMsg::Clear);
    assert!(recorder.take().is_empty());
    env(&mut app, EnvironmentMsg::AskClear);
    env(&mut app, EnvironmentMsg::Clear);
    let (_, asked) = sent(&recorder);
    let project = state(&app).project;
    let change = EnvironmentChange::Clear {
        expected_revision: 4,
    };
    assert_eq!(asked, Intent::ChangeEnvironment { project, change });
}

#[test]
fn settings_send_the_paths_typed() {
    let (mut app, recorder) = opened(idle, 1);
    env(&mut app, EnvironmentMsg::Configure);
    env(&mut app, EnvironmentMsg::Shell(" ".into()));
    env(&mut app, EnvironmentMsg::SaveSettings);
    assert!(recorder.take().is_empty(), "a dev shell is needed");
    env(&mut app, EnvironmentMsg::Shell("ci".into()));
    env(&mut app, EnvironmentMsg::Inputs("nix, , a b/c ".into()));
    env(&mut app, EnvironmentMsg::SaveSettings);
    let (_, asked) = sent(&recorder);
    let project = state(&app).project;
    let change = EnvironmentChange::Configure {
        expected_revision: Some(4),
        shell: "ci".into(),
        inputs: vec!["nix".into(), "a b/c".into()],
    };
    assert_eq!(asked, Intent::ChangeEnvironment { project, change });
}

#[test]
fn only_a_running_capture_is_read_again_and_not_after_a_disconnect_or_close() {
    let (mut app, recorder) = opened(idle, 1);
    let later = |seconds| Instant::now() + Duration::from_secs(seconds);
    assert!(!app.environment_watching());
    env(&mut app, EnvironmentMsg::Tick(later(60)));
    assert!(recorder.take().is_empty());
    drop(app);

    let (mut app, recorder) = opened(running, 1);
    assert!(app.environment_watching());
    env(&mut app, EnvironmentMsg::Tick(Instant::now()));
    assert!(recorder.take().is_empty(), "the next read is not due");
    env(&mut app, EnvironmentMsg::Tick(later(2)));
    env(&mut app, EnvironmentMsg::Tick(later(4)));
    let (id, _) = sent(&recorder);
    let status = IntentStatus::Failed(IntentFailure::Timeout);
    drop(app.update(Message::Client(ClientEvent::Intent {
        id,
        status,
        action: None,
    })));
    env(&mut app, EnvironmentMsg::Tick(later(5)));
    assert!(
        recorder.take().is_empty(),
        "a failed read is not repeated at once"
    );
    env(&mut app, EnvironmentMsg::Tick(later(8)));
    let (id, _) = sent(&recorder);

    let mut model = (*app.model).clone();
    model.masters[0].phase = MasterPhase::Disconnected;
    let connected = Arc::clone(&app.model);
    drop(app.update(Message::Snapshot(Arc::new(model))));
    assert!(!app.environment_watching());
    drop(app.update(Message::Snapshot(connected)));
    assert!(app.environment_watching());

    let project = state(&app).project;
    answer(&mut app, id, idle(project));
    assert!(!app.environment_watching(), "the capture ended");
    answer_running(&mut app, &recorder);
    assert!(app.environment_watching());
    drop(app.update(Message::DismissLayer));
    assert!(!app.environment_watching());
}

/// Reads the page again, with a capture that runs.
fn answer_running(app: &mut App, recorder: &Recorder) {
    let _ = recorder.take();
    env(app, EnvironmentMsg::Refresh);
    let (id, _) = recorder.take()[0];
    let project = state(app).project;
    answer(app, id, running(project));
}
