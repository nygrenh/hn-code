//! A project's command environment: reads, one-shot changes, refusals and re-reading.

use std::time::Duration;

use hn_code_client_state::re_exports::{EnvironmentIdentity, ProjectId, SourceIdentity};
use hn_code_client_state::view::{
    CaptureStateView, EnvironmentChange, EnvironmentProblem, EnvironmentStatus, Intent,
    IntentFailure, IntentReply, IntentStatus, PreconditionView, ProjectEnvironmentView, Q,
    ReadRequest, RpcFailureDetail, SourceState, StaleSource,
};
use protocol::{
    ActiveEnvironmentW, CapturedEnvironmentW, ClientBody, EnvironmentCaptureW, EnvironmentProblemW,
    EnvironmentSource, EnvironmentStateW, EnvironmentStatusW, PreconditionCurrent,
    ProjectEnvironmentInfo, ServerBody, UnixMillis, WireDigest,
};

use crate::common::{Harness, master, statuses};
use crate::fixtures::request;

fn project() -> Q<ProjectId> {
    Q::new(master(), ProjectId::from_bytes([3; 16]))
}

fn digest(byte: u8) -> WireDigest {
    WireDigest::from_bytes([byte; 32])
}

fn captured(identity: u8, source: u8) -> CapturedEnvironmentW {
    CapturedEnvironmentW {
        identity: digest(identity),
        source: digest(source),
        shell: "default".into(),
        inputs: vec!["nix".into()],
        commit: "0a1b".into(),
        system: "x86_64-linux".into(),
        variables: vec!["PATH".into()],
        captured_at_ms: UnixMillis(5),
    }
}

fn info(capture: EnvironmentCaptureW) -> ProjectEnvironmentInfo {
    ProjectEnvironmentInfo {
        project_id: *project().id(),
        status: EnvironmentStatusW::READY,
        environment: Some(EnvironmentStateW {
            revision: 7,
            shell: "default".into(),
            inputs: vec!["nix".into()],
            captured: Some(captured(2, 12)),
            active: Some(Box::new(ActiveEnvironmentW {
                captured: captured(1, 11),
                stale: protocol::StaleSource::Accept,
                activated_at_ms: UnixMillis(6),
                activated_by: protocol::WireActor::Master,
            })),
            capture,
            updated_at_ms: UnixMillis(8),
        }),
    }
}

/// Sends `intent`, answers it with `reply` and returns its only status.
fn answer(
    harness: &mut Harness,
    intent: Intent,
    matches: impl Fn(&ClientBody) -> bool,
    reply: ServerBody,
) -> IntentStatus {
    let (id, effects) = harness.intent(intent);
    let (corr, _) = request(&effects, matches);
    let effects = harness.reply(corr, reply);
    let mut found = statuses(&effects, id);
    assert_eq!(found.len(), 1);
    found.remove(0).clone()
}

fn read(capture: EnvironmentCaptureW) -> ProjectEnvironmentView {
    let status = answer(
        &mut Harness::ready(),
        Intent::Read(ReadRequest::GetProjectEnvironment(project())),
        |body| matches!(body, ClientBody::GetProjectEnvironment(_)),
        ServerBody::ProjectEnvironmentInfo(info(capture)),
    );
    let IntentStatus::Completed(IntentReply::ProjectEnvironment(view)) = status else {
        panic!("not an environment: {status:?}");
    };
    *view
}

#[test]
fn a_read_shows_what_is_active_and_what_waits() {
    let view = read(EnvironmentCaptureW::Failed {
        problem: EnvironmentProblemW::EVALUATION,
        message: "attribute missing".into(),
        at_ms: UnixMillis(9),
    });
    assert_eq!(view.status, EnvironmentStatus::Ready);
    let active = view.active().unwrap();
    assert_eq!(active.stale, StaleSource::Accept);
    assert_eq!(
        active.captured.identity,
        EnvironmentIdentity::from_bytes([1; 32])
    );
    let waiting = view.waiting().unwrap();
    assert_eq!(waiting.source, SourceIdentity::from_bytes([12; 32]));
    assert_eq!(view.capture_of(waiting.identity), Some(waiting));
    assert_eq!(
        view.capture_of(EnvironmentIdentity::from_bytes([9; 32])),
        None
    );
    assert!(matches!(
        &view.state.as_ref().unwrap().capture,
        CaptureStateView::Failed { problem: EnvironmentProblem::Evaluation, message, .. }
            if message == "attribute missing"
    ));
}

#[test]
fn only_a_running_capture_is_read_again_and_less_often_with_time() {
    let idle = read(EnvironmentCaptureW::Idle);
    assert_eq!(idle.next_read(Duration::ZERO), None);
    let running = read(EnvironmentCaptureW::Running {
        source: digest(12),
        at_ms: UnixMillis(9),
        by: protocol::WireActor::Master,
    });
    let soon = running.next_read(Duration::ZERO).unwrap();
    let later = running.next_read(Duration::from_secs(600)).unwrap();
    assert!(soon >= Duration::from_secs(1) && soon < later);
}

#[test]
fn an_inspection_tells_whether_a_capture_is_stale() {
    let status = answer(
        &mut Harness::ready(),
        Intent::Read(ReadRequest::InspectEnvironment(project())),
        |body| matches!(body, ClientBody::InspectEnvironment(_)),
        ServerBody::EnvironmentSource(EnvironmentSource {
            project_id: *project().id(),
            source: digest(12),
            commit: "0a1b".into(),
            inputs: vec!["flake.nix".into(), "flake.lock".into()],
            files: vec!["flake.nix".into()],
            files_total: 4,
            variables: vec!["PATH".into()],
        }),
    );
    let IntentStatus::Completed(IntentReply::EnvironmentSource(source)) = status else {
        panic!("not a source: {status:?}");
    };
    assert_eq!(source.files_omitted(), 3);
    let view = read(EnvironmentCaptureW::Idle);
    assert_eq!(view.source_state(Ok(&source)), SourceState::Changed);
    let mut same = (*source).clone();
    same.source = view.active().unwrap().captured.source;
    assert_eq!(view.source_state(Ok(&same)), SourceState::Current);
    for (problem, expected) in [
        (EnvironmentProblem::DirtySource, SourceState::Changed),
        (EnvironmentProblem::Unavailable, SourceState::Unknown),
    ] {
        assert_eq!(view.source_state(Err(problem)), expected);
    }
    let mut other = view;
    other
        .state
        .as_mut()
        .unwrap()
        .inputs
        .push("shell.nix".into());
    assert_eq!(
        other.source_state(Ok(&source)),
        SourceState::Unknown,
        "the inspection read other inputs than the capture"
    );
}

#[test]
fn every_change_sends_exactly_what_was_approved() {
    let source = SourceIdentity::from_bytes([12; 32]);
    let identity = EnvironmentIdentity::from_bytes([2; 32]);
    let project_id = *project().id();
    let cases = [
        (
            EnvironmentChange::Configure {
                expected_revision: Some(7),
                shell: "ci".into(),
                inputs: vec!["nix".into()],
            },
            ClientBody::ConfigureEnvironment(protocol::ConfigureEnvironment {
                project_id,
                expected_revision: Some(7),
                shell: "ci".into(),
                inputs: vec!["nix".into()],
            }),
        ),
        (
            EnvironmentChange::Capture { source },
            ClientBody::CaptureEnvironment(protocol::CaptureEnvironment {
                project_id,
                source: digest(12),
            }),
        ),
        (
            EnvironmentChange::CancelCapture,
            ClientBody::CancelEnvironmentCapture(protocol::CancelEnvironmentCapture { project_id }),
        ),
        (
            EnvironmentChange::Activate {
                identity,
                stale: StaleSource::Accept,
            },
            ClientBody::ActivateEnvironment(protocol::ActivateEnvironment {
                project_id,
                identity: digest(2),
                stale: protocol::StaleSource::Accept,
            }),
        ),
        (
            EnvironmentChange::Clear {
                expected_revision: 7,
            },
            ClientBody::ClearEnvironment(protocol::ClearEnvironment {
                project_id,
                expected_revision: 7,
            }),
        ),
    ];
    for (change, expected) in cases {
        let status = answer(
            &mut Harness::ready(),
            Intent::ChangeEnvironment {
                project: project(),
                change,
            },
            |body| *body == expected,
            ServerBody::ProjectEnvironmentInfo(info(EnvironmentCaptureW::Idle)),
        );
        assert!(matches!(
            status,
            IntentStatus::Completed(IntentReply::ProjectEnvironment(_))
        ));
    }
}

#[test]
fn a_refused_change_names_the_problem() {
    let cases = [
        (
            PreconditionCurrent::CaptureRunning,
            PreconditionView::CaptureRunning,
        ),
        (
            PreconditionCurrent::Environment(EnvironmentProblemW::SOURCE_CHANGED),
            PreconditionView::Environment(EnvironmentProblem::SourceChanged),
        ),
    ];
    for (current, expected) in cases {
        let error = crate::fixtures::precondition(&current);
        let status = answer(
            &mut Harness::ready(),
            Intent::ChangeEnvironment {
                project: project(),
                change: EnvironmentChange::CancelCapture,
            },
            |body| matches!(body, ClientBody::CancelEnvironmentCapture(_)),
            error,
        );
        let IntentStatus::Failed(
            IntentFailure::Rejected(failure) | IntentFailure::Conflict(failure),
        ) = status
        else {
            panic!("not refused: {status:?}");
        };
        assert_eq!(failure.detail, RpcFailureDetail::Precondition(expected));
    }
}

#[test]
fn a_change_while_disconnected_fails_and_queues_nothing() {
    let mut harness = Harness::new();
    let (id, effects) = harness.intent(Intent::ChangeEnvironment {
        project: project(),
        change: EnvironmentChange::CancelCapture,
    });
    assert!(matches!(
        statuses(&effects, id).as_slice(),
        [IntentStatus::Failed(_)]
    ));
    assert!(harness.state.outbox(master()).is_empty());
}
