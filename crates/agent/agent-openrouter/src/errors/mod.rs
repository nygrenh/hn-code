//! Error translation to and from neighbouring crates; sources are kept.
use crate::prelude::*;

use agent_http_base::ErrorKind as HttpKind;

impl From<agent_http_base::Error> for Error {
    fn from(error: agent_http_base::Error) -> Self {
        let kind = match error.kind() {
            HttpKind::EventTooLarge | HttpKind::InvalidUtf8 | HttpKind::BodyTooLarge => {
                ErrorKind::InvalidResponse
            }
            HttpKind::InvalidRequest => ErrorKind::Internal,
            HttpKind::Timeout => ErrorKind::Timeout,
            HttpKind::Transport => ErrorKind::Transport,
            HttpKind::Cancelled => ErrorKind::Cancelled,
        };
        let message = error.message().to_owned();
        error_base::translate(error, kind, message)
    }
}

/// Maps an adapter error into the port's error kinds.
pub(crate) fn to_agent_error(error: Error) -> agent::Error {
    let kind = match error.kind() {
        ErrorKind::InvalidRequest => agent::ErrorKind::InvalidRequest,
        ErrorKind::ModelUnavailable => agent::ErrorKind::ModelUnavailable,
        ErrorKind::ContextTooLarge => agent::ErrorKind::ContextTooLarge,
        ErrorKind::InvalidResponse => agent::ErrorKind::InvalidResponse,
        ErrorKind::Timeout => agent::ErrorKind::Timeout,
        ErrorKind::Transport => agent::ErrorKind::Transport,
        ErrorKind::Authentication => agent::ErrorKind::Authentication,
        ErrorKind::Billing => agent::ErrorKind::Billing,
        ErrorKind::RateLimited { retry_after } => agent::ErrorKind::RateLimited { retry_after },
        ErrorKind::Unavailable => agent::ErrorKind::Unavailable,
        ErrorKind::Cancelled => agent::ErrorKind::Cancelled,
        ErrorKind::InvalidConfig | ErrorKind::ClientBuild | ErrorKind::Internal => {
            agent::ErrorKind::Internal
        }
    };
    let message = error.message().to_owned();
    error_base::translate(error, kind, message)
}
