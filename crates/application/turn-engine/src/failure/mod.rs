//! The one mapping from `agent::ErrorKind` to a durable outcome (S3-1 §6).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::time::Duration;

use agent::ErrorKind as AgentKind;
use session::re_exports::FailureClass;

/// What a provider or tool port error means for the turn.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Disposition {
    /// The caller's token fired: the stop path, not a failure.
    Stop,
    /// The turn fails.
    Failed {
        /// The durable class.
        class: FailureClass,
        /// The provider's retry hint.
        retry_after: Option<Duration>,
    },
}

/// Maps an error kind to its disposition.
pub fn disposition(kind: &AgentKind) -> Disposition {
    let failed = |class| Disposition::Failed {
        class,
        retry_after: None,
    };
    match kind {
        AgentKind::Authentication => failed(FailureClass::ProviderAuth),
        AgentKind::Billing => failed(FailureClass::ProviderBilling),
        AgentKind::RateLimited { retry_after } => Disposition::Failed {
            class: FailureClass::ProviderRateLimited,
            retry_after: *retry_after,
        },
        AgentKind::InvalidRequest => failed(FailureClass::ProviderInvalidRequest),
        AgentKind::ModelUnavailable => failed(FailureClass::ProviderModelUnavailable),
        AgentKind::ContextTooLarge => failed(FailureClass::ContextTooLarge),
        AgentKind::Timeout => failed(FailureClass::ProviderTimeout),
        AgentKind::Transport | AgentKind::Unavailable => failed(FailureClass::ProviderUnavailable),
        AgentKind::InvalidResponse => failed(FailureClass::ProviderInvalidResponse),
        AgentKind::Cancelled => Disposition::Stop,
        AgentKind::Workspace => failed(FailureClass::WorkspaceError),
        // A process port failure (spawn, spool, cleanup) is the host's, not the model's.
        AgentKind::Process | AgentKind::Blobs | AgentKind::Internal => {
            failed(FailureClass::Internal)
        }
    }
}
