//! Environment commands from the wire.
use crate::prelude::*;

use catalog::{EnvironmentConfig, EnvironmentInput, ShellName, StalePolicy};
use integrity_base::{EnvironmentIdentity, SourceIdentity};
use master_runtime::{ActivateEnvironment, CaptureEnvironment, ConfigureEnvironment};
use protocol::{StaleSource, WireError};

use super::{check, revision};

pub(crate) fn configure_environment(
    body: &protocol::ConfigureEnvironment,
) -> Result<ConfigureEnvironment, WireError> {
    let shell = check("shell", ShellName::try_from(body.shell.as_str()))?;
    let inputs = body
        .inputs
        .iter()
        .map(|input| check("inputs", EnvironmentInput::try_from(input.as_str())))
        .collect::<Result<_, _>>()?;
    Ok(ConfigureEnvironment {
        project_id: body.project_id,
        expected_revision: body.expected_revision.map(revision).transpose()?,
        config: check("inputs", EnvironmentConfig::new(shell, inputs))?,
    })
}

pub(crate) fn capture_environment(body: &protocol::CaptureEnvironment) -> CaptureEnvironment {
    CaptureEnvironment {
        project_id: body.project_id,
        source: SourceIdentity::from_bytes(body.source.into_bytes()),
    }
}

pub(crate) fn activate_environment(body: &protocol::ActivateEnvironment) -> ActivateEnvironment {
    ActivateEnvironment {
        project_id: body.project_id,
        identity: EnvironmentIdentity::from_bytes(body.identity.into_bytes()),
        stale: match body.stale {
            StaleSource::Refuse => StalePolicy::Refuse,
            StaleSource::Accept => StalePolicy::Accept,
        },
    }
}
