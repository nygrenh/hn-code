//! Constructors for the errors a port implementation returns.
use crate::prelude::*;

impl Error {
    /// The actor could not commit or read; `source` keeps the cause.
    pub fn port(
        message: impl Into<String>,
        source: impl std::error::Error + Send + Sync + 'static,
    ) -> Self {
        turn_engine_err!(Port, message.into(), source)
    }

    /// The project folder stayed busy past `resource_wait_max`.
    pub fn workspace_busy() -> Self {
        turn_engine_err!(WorkspaceBusy, "project folder stayed busy")
    }

    /// A model or process slot stayed busy past `resource_wait_max`.
    pub fn resource_busy() -> Self {
        turn_engine_err!(ResourceBusy, "resource stayed busy")
    }

    /// The project got another command environment before a call started.
    pub fn environment_changed() -> Self {
        turn_engine_err!(
            EnvironmentChanged,
            "the project's command environment changed"
        )
    }

    /// Wraps a provider or tool port error, keeping its kind and safe message.
    pub(crate) fn from_agent(source: agent::Error) -> Self {
        let kind = source.kind();
        let message = source.message().to_owned();
        turn_engine_err!(Agent { kind }, message, source)
    }
}
