//! The fake master's command environment: one project whose capture ends after two reads.

use protocol::{
    ActiveEnvironmentW, CapturedEnvironmentW, ClientBody, EnvironmentCaptureW, EnvironmentProblemW,
    EnvironmentSource, EnvironmentStateW, EnvironmentStatusW, ErrorDetail, PreconditionCurrent,
    ProjectEnvironmentInfo, ServerBody, StaleSource, UnixMillis, WireActor, WireDigest, WireError,
};

use crate::fake::Shared;
use crate::script::PROJECT;

/// What `inspect` finds.
pub(crate) const SOURCE: WireDigest = WireDigest::from_bytes([0x5a; 32]);
/// What a capture of it gets.
pub(crate) const IDENTITY: WireDigest = WireDigest::from_bytes([0xe1; 32]);

/// How the project's environment behaves.
#[derive(Clone, Debug, Default)]
pub(crate) struct Environment {
    pub(crate) state: Option<EnvironmentStateW>,
    /// Every capture ends with this.
    pub(crate) fails: Option<EnvironmentProblemW>,
    /// The project's files no longer match any capture.
    pub(crate) changed: bool,
    /// Reads of a running capture so far.
    pub(crate) reads: usize,
}

impl Environment {
    /// Commands use the capture already.
    pub(crate) fn active() -> Self {
        let mut state = configured("default", Vec::new(), 1);
        state.captured = Some(captured(&state));
        state.active = Some(active(&state, StaleSource::Refuse));
        Self {
            state: Some(state),
            ..Self::default()
        }
    }
}

fn configured(shell: &str, inputs: Vec<String>, revision: u32) -> EnvironmentStateW {
    EnvironmentStateW {
        revision,
        shell: shell.to_owned(),
        inputs,
        captured: None,
        active: None,
        capture: EnvironmentCaptureW::Idle,
        updated_at_ms: UnixMillis(1_000),
    }
}

fn captured(state: &EnvironmentStateW) -> CapturedEnvironmentW {
    CapturedEnvironmentW {
        identity: IDENTITY,
        source: SOURCE,
        shell: state.shell.clone(),
        inputs: state.inputs.clone(),
        commit: String::from("0123456789abcdef"),
        system: String::from("x86_64-linux"),
        variables: vec![String::from("CC"), String::from("PATH")],
        captured_at_ms: UnixMillis(2_000),
    }
}

fn active(state: &EnvironmentStateW, stale: StaleSource) -> Box<ActiveEnvironmentW> {
    Box::new(ActiveEnvironmentW {
        captured: captured(state),
        stale,
        activated_at_ms: UnixMillis(3_000),
        activated_by: WireActor::Master,
    })
}

fn refused(current: &PreconditionCurrent) -> ServerBody {
    let detail = ErrorDetail::PreconditionFailed {
        current: current.to_open().unwrap(),
    };
    ServerBody::WireError(WireError::new(&detail, "refused", None).unwrap())
}

fn info(environment: &Environment) -> ServerBody {
    let ready = environment
        .state
        .as_ref()
        .is_some_and(|state| state.active.is_some());
    ServerBody::ProjectEnvironmentInfo(ProjectEnvironmentInfo {
        project_id: PROJECT,
        status: if ready {
            EnvironmentStatusW::READY
        } else {
            EnvironmentStatusW::BASELINE
        },
        environment: environment.state.clone(),
    })
}

pub(crate) fn respond(shared: &Shared, body: &ClientBody) -> Option<ServerBody> {
    let mut environment = shared.environment.lock().unwrap();
    let environment = &mut *environment;
    let state = &mut environment.state;
    match body {
        ClientBody::GetProjectEnvironment(_) => {
            if let Some(state) = state
                && matches!(state.capture, EnvironmentCaptureW::Running { .. })
            {
                environment.reads += 1;
                if environment.reads == 2 {
                    state.capture = match environment.fails {
                        Some(problem) => EnvironmentCaptureW::Failed {
                            problem,
                            message: String::from("attribute 'cowsay' missing"),
                            at_ms: UnixMillis(2_000),
                        },
                        None => EnvironmentCaptureW::Idle,
                    };
                    state.captured = environment.fails.is_none().then(|| captured(state));
                }
            }
        }
        ClientBody::ConfigureEnvironment(configure) => {
            let revision = state.as_ref().map(|state| state.revision);
            if revision != configure.expected_revision {
                return Some(refused(&PreconditionCurrent::Revision(
                    revision.unwrap_or_default(),
                )));
            }
            *state = Some(configured(
                &configure.shell,
                configure.inputs.clone(),
                revision.unwrap_or_default() + 1,
            ));
        }
        ClientBody::InspectEnvironment(_) => {
            let state = state.as_ref()?;
            let flake = ["flake.nix", "flake.lock"].map(String::from);
            let inputs: Vec<_> = flake.into_iter().chain(state.inputs.clone()).collect();
            return Some(ServerBody::EnvironmentSource(EnvironmentSource {
                project_id: PROJECT,
                source: if environment.changed {
                    WireDigest::from_bytes([0x5b; 32])
                } else {
                    SOURCE
                },
                commit: String::from("0123456789abcdef"),
                files: inputs.clone(),
                files_total: 9,
                inputs,
                variables: vec![String::from("CC"), String::from("PATH")],
            }));
        }
        ClientBody::CaptureEnvironment(capture) => {
            assert_eq!(capture.source, SOURCE, "the source that was inspected");
            state.as_mut()?.capture = EnvironmentCaptureW::Running {
                source: capture.source,
                at_ms: UnixMillis(1_500),
                by: WireActor::Master,
            };
        }
        ClientBody::ActivateEnvironment(activate) => {
            assert_eq!(activate.identity, IDENTITY, "the capture that was shown");
            if environment.changed && activate.stale == StaleSource::Refuse {
                let problem = EnvironmentProblemW::SOURCE_CHANGED;
                return Some(refused(&PreconditionCurrent::Environment(problem)));
            }
            let state = state.as_mut()?;
            state.active = Some(active(state, activate.stale));
        }
        ClientBody::ClearEnvironment(clear) => {
            assert_eq!(clear.expected_revision, state.as_ref()?.revision);
            *state = None;
        }
        _ => return None,
    }
    Some(info(environment))
}
