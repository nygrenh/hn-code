//! Project environments on the wire: names and identities, never variable values.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use catalog::{
    CaptureFailure, CapturePhase, CaptureState, CapturedFacts, EnvironmentConfig,
    EnvironmentSummary, ProjectEnvironment, Revision, StalePolicy,
};
use id_base::ProjectId;
use integrity_base::EnvironmentIdentity;
use master_runtime::{EnvironmentStatus, EnvironmentView, re_exports::SourceReport};
use protocol::{
    ActiveEnvironmentW, CapturePhaseW, CapturedEnvironmentW, EnvironmentCaptureW,
    EnvironmentProblemW, EnvironmentSource, EnvironmentStateW, EnvironmentStatusW,
    EnvironmentSummaryW, MAX_ENVIRONMENT_FILES, MAX_ENVIRONMENT_TEXT, ProjectEnvironmentInfo,
    StaleSource, WireDigest,
};

use super::{actor, millis};

pub(crate) fn environment_id(identity: EnvironmentIdentity) -> WireDigest {
    WireDigest::from_bytes(identity.into_bytes())
}

pub(crate) fn environment_summary(summary: &EnvironmentSummary) -> EnvironmentSummaryW {
    EnvironmentSummaryW {
        revision: revision(summary.revision),
        captured: summary.captured.map(environment_id),
        active: summary.active.map(environment_id),
        capture: match summary.capture {
            CapturePhase::Idle => CapturePhaseW::IDLE,
            CapturePhase::Running => CapturePhaseW::RUNNING,
            CapturePhase::Failed => CapturePhaseW::FAILED,
        },
    }
}

pub(crate) fn project_environment(
    project_id: ProjectId,
    view: &EnvironmentView,
) -> ProjectEnvironmentInfo {
    ProjectEnvironmentInfo {
        project_id,
        status: match view.status {
            EnvironmentStatus::Baseline => EnvironmentStatusW::BASELINE,
            EnvironmentStatus::Ready => EnvironmentStatusW::READY,
            EnvironmentStatus::Unavailable => EnvironmentStatusW::UNAVAILABLE,
        },
        environment: view.environment.as_ref().map(state),
    }
}

/// Lists as many files as the body may hold; the total counts all of them.
pub(crate) fn environment_source(
    project_id: ProjectId,
    report: &SourceReport,
) -> EnvironmentSource {
    let mut room = MAX_ENVIRONMENT_TEXT;
    let files = report
        .files
        .iter()
        // Control characters would grow past the frame when JSON escapes them.
        .filter(|file| !file.chars().any(char::is_control))
        .take(MAX_ENVIRONMENT_FILES)
        .map_while(|file| {
            room = room.checked_sub(file.len())?;
            Some(file.clone())
        })
        .collect();
    EnvironmentSource {
        project_id,
        source: WireDigest::from_bytes(report.identity.into_bytes()),
        commit: report.commit.clone(),
        inputs: report.inputs.clone(),
        files,
        files_total: u32::try_from(report.files.len()).unwrap_or(u32::MAX),
        variables: report.variables.clone(),
    }
}

fn state(environment: &ProjectEnvironment) -> EnvironmentStateW {
    EnvironmentStateW {
        revision: revision(environment.revision),
        shell: environment.config.shell().as_str().to_owned(),
        inputs: inputs(&environment.config),
        captured: environment.captured.as_ref().map(captured),
        active: environment.active.as_ref().map(|active| {
            Box::new(ActiveEnvironmentW {
                captured: captured(&active.facts),
                stale: match active.stale {
                    StalePolicy::Refuse => StaleSource::Refuse,
                    StalePolicy::Accept => StaleSource::Accept,
                },
                activated_at_ms: millis(active.at),
                activated_by: actor(active.by),
            })
        }),
        capture: match &environment.capture {
            CaptureState::Idle => EnvironmentCaptureW::Idle,
            CaptureState::Running { source, at, by } => EnvironmentCaptureW::Running {
                source: WireDigest::from_bytes(source.into_bytes()),
                at_ms: millis(*at),
                by: actor(*by),
            },
            CaptureState::Failed {
                failure,
                message,
                at,
            } => EnvironmentCaptureW::Failed {
                problem: problem(*failure),
                message: message.as_str().to_owned(),
                at_ms: millis(*at),
            },
        },
        updated_at_ms: millis(environment.updated_at),
    }
}

fn inputs(config: &EnvironmentConfig) -> Vec<String> {
    config
        .inputs()
        .iter()
        .map(|input| input.as_str().to_owned())
        .collect()
}

fn captured(facts: &CapturedFacts) -> CapturedEnvironmentW {
    CapturedEnvironmentW {
        identity: environment_id(facts.identity),
        source: WireDigest::from_bytes(facts.source.into_bytes()),
        shell: facts.config.shell().as_str().to_owned(),
        inputs: inputs(&facts.config),
        commit: facts.commit.as_str().to_owned(),
        system: facts.system.as_str().to_owned(),
        variables: facts
            .variables
            .iter()
            .map(|name| name.as_str().to_owned())
            .collect(),
        captured_at_ms: millis(facts.at),
    }
}

const fn problem(failure: CaptureFailure) -> EnvironmentProblemW {
    match failure {
        CaptureFailure::InvalidRequest => EnvironmentProblemW::INVALID_REQUEST,
        CaptureFailure::Unavailable => EnvironmentProblemW::UNAVAILABLE,
        CaptureFailure::UnsupportedPlatform => EnvironmentProblemW::UNSUPPORTED_PLATFORM,
        CaptureFailure::UnsupportedVersion => EnvironmentProblemW::UNSUPPORTED_VERSION,
        CaptureFailure::DirtySource => EnvironmentProblemW::DIRTY_SOURCE,
        CaptureFailure::UnpinnedSource => EnvironmentProblemW::UNPINNED_SOURCE,
        CaptureFailure::SourceChanged => EnvironmentProblemW::SOURCE_CHANGED,
        CaptureFailure::TooLarge => EnvironmentProblemW::TOO_LARGE,
        CaptureFailure::Evaluation => EnvironmentProblemW::EVALUATION,
        CaptureFailure::Secret => EnvironmentProblemW::SECRET,
        CaptureFailure::TimedOut => EnvironmentProblemW::TIMED_OUT,
        CaptureFailure::Cancelled => EnvironmentProblemW::CANCELLED,
        CaptureFailure::Interrupted => EnvironmentProblemW::INTERRUPTED,
        CaptureFailure::Internal => EnvironmentProblemW::INTERNAL,
    }
}

fn revision(revision: Revision) -> u32 {
    u32::try_from(revision.get()).unwrap_or(u32::MAX)
}
