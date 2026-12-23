//! A project's command environment between DTOs and views.
use crate::prelude::*;

use id_base::MasterId;
use integrity_base::{EnvironmentIdentity, SourceIdentity};
use protocol::{ClientBody, WireDigest};

use super::inbound::actor;
use crate::error::timestamp;
use crate::view::{
    ActiveEnvironmentView, CapturePhase, CaptureStateView, CapturedEnvironmentView,
    EnvironmentChange, EnvironmentProblem, EnvironmentSourceView, EnvironmentStateView,
    EnvironmentStatus, EnvironmentSummaryView, ProjectEnvironmentView, StaleSource,
};

pub(super) const fn identity(digest: WireDigest) -> EnvironmentIdentity {
    EnvironmentIdentity::from_bytes(digest.into_bytes())
}

const fn source(digest: WireDigest) -> SourceIdentity {
    SourceIdentity::from_bytes(digest.into_bytes())
}

pub(super) fn info(
    master: MasterId,
    info: protocol::ProjectEnvironmentInfo,
) -> Result<ProjectEnvironmentView, Error> {
    Ok(ProjectEnvironmentView {
        project: Q::new(master, info.project_id),
        status: EnvironmentStatus::from_code(info.status.get()),
        state: info.environment.map(state).transpose()?,
    })
}

fn state(state: protocol::EnvironmentStateW) -> Result<EnvironmentStateView, Error> {
    Ok(EnvironmentStateView {
        revision: state.revision,
        shell: state.shell,
        inputs: state.inputs,
        captured: state.captured.map(captured).transpose()?,
        active: state.active.map(|value| active(*value)).transpose()?,
        capture: capture(state.capture)?,
        updated_at: timestamp("environment.updated_at_ms", state.updated_at_ms)?,
    })
}

fn captured(value: protocol::CapturedEnvironmentW) -> Result<CapturedEnvironmentView, Error> {
    Ok(CapturedEnvironmentView {
        identity: identity(value.identity),
        source: source(value.source),
        shell: value.shell,
        inputs: value.inputs,
        commit: value.commit,
        system: value.system,
        variables: value.variables,
        captured_at: timestamp("environment.captured_at_ms", value.captured_at_ms)?,
    })
}

fn active(value: protocol::ActiveEnvironmentW) -> Result<ActiveEnvironmentView, Error> {
    Ok(ActiveEnvironmentView {
        captured: captured(value.captured)?,
        stale: match value.stale {
            protocol::StaleSource::Refuse => StaleSource::Refuse,
            protocol::StaleSource::Accept => StaleSource::Accept,
        },
        activated_at: timestamp("environment.activated_at_ms", value.activated_at_ms)?,
        activated_by: actor(value.activated_by),
    })
}

fn capture(value: protocol::EnvironmentCaptureW) -> Result<CaptureStateView, Error> {
    Ok(match value {
        protocol::EnvironmentCaptureW::Idle => CaptureStateView::Idle,
        protocol::EnvironmentCaptureW::Running {
            source: approved,
            at_ms,
            by,
        } => CaptureStateView::Running {
            source: source(approved),
            at: timestamp("environment.capture.at_ms", at_ms)?,
            by: actor(by),
        },
        protocol::EnvironmentCaptureW::Failed {
            problem,
            message,
            at_ms,
        } => CaptureStateView::Failed {
            problem: EnvironmentProblem::from_code(problem.get()),
            message,
            at: timestamp("environment.capture.at_ms", at_ms)?,
        },
    })
}

pub(super) fn source_view(
    master: MasterId,
    value: protocol::EnvironmentSource,
) -> EnvironmentSourceView {
    EnvironmentSourceView {
        project: Q::new(master, value.project_id),
        source: source(value.source),
        commit: value.commit,
        inputs: value.inputs,
        files: value.files,
        files_total: value.files_total,
        variables: value.variables,
    }
}

pub(super) const fn summary(value: protocol::EnvironmentSummaryW) -> EnvironmentSummaryView {
    let captured = match value.captured {
        Some(digest) => Some(identity(digest)),
        None => None,
    };
    let active = match value.active {
        Some(digest) => Some(identity(digest)),
        None => None,
    };
    EnvironmentSummaryView {
        revision: value.revision,
        captured,
        active,
        capture: CapturePhase::from_code(value.capture.get()),
    }
}

pub(crate) fn change_body(project_id: id_base::ProjectId, change: EnvironmentChange) -> ClientBody {
    match change {
        EnvironmentChange::Configure {
            expected_revision,
            shell,
            inputs,
        } => ClientBody::ConfigureEnvironment(protocol::ConfigureEnvironment {
            project_id,
            expected_revision,
            shell,
            inputs,
        }),
        EnvironmentChange::Capture { source } => {
            ClientBody::CaptureEnvironment(protocol::CaptureEnvironment {
                project_id,
                source: WireDigest::from_bytes(source.into_bytes()),
            })
        }
        EnvironmentChange::CancelCapture => {
            ClientBody::CancelEnvironmentCapture(protocol::CancelEnvironmentCapture { project_id })
        }
        EnvironmentChange::Activate { identity, stale } => {
            ClientBody::ActivateEnvironment(protocol::ActivateEnvironment {
                project_id,
                identity: WireDigest::from_bytes(identity.into_bytes()),
                stale: match stale {
                    StaleSource::Refuse => protocol::StaleSource::Refuse,
                    StaleSource::Accept => protocol::StaleSource::Accept,
                },
            })
        }
        EnvironmentChange::Clear { expected_revision } => {
            ClientBody::ClearEnvironment(protocol::ClearEnvironment {
                project_id,
                expected_revision,
            })
        }
    }
}
