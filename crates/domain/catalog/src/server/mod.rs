//! Model servers: what all profiles with one address share.
use crate::prelude::*;

use id_base::ServerAddress;

use crate::Revision;

const HOSTED_FIRST_TOKEN: FirstTokenSecs = FirstTokenSecs::from_minutes(1);
/// A private server reads a long prompt before its first token, which takes minutes.
const PRIVATE_FIRST_TOKEN: FirstTokenSecs = FirstTokenSecs::from_minutes(30);

named_enum!(
    /// Who gets a free slot of a model server next.
    QueueOrder,
    "queue_order" {
        /// Changes hands only between turns: persons first, then groups for a stretch each.
        ToEnd => "to_end",
        /// A session joins the queue again before every step.
        TakeTurns => "take_turns",
    }
);

bounded_param!(
    /// How many requests a model server gets at the same time.
    RequestsAtOnce,
    u16,
    "requests_at_once",
    1,
    u16::MAX
);

bounded_param!(
    /// How long a started request may take to its first token, in seconds.
    FirstTokenSecs,
    u32,
    "first_token_secs",
    1,
    86_400
);

/// The settings of a model server that a person can change.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ModelServerSettings {
    /// Requests at once; `None` sets no limit.
    pub requests_at_once: Option<RequestsAtOnce>,
    /// Who goes next.
    pub order: QueueOrder,
    /// Time limit to the first token.
    pub first_token: FirstTokenSecs,
}

/// A model server. Its address is its identity; keys belong to profiles.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ModelServer {
    /// The address.
    pub address: ServerAddress,
    /// The settings.
    pub settings: ModelServerSettings,
    /// Counts the changes of the settings.
    pub revision: Revision,
}

impl FirstTokenSecs {
    const fn from_minutes(minutes: u32) -> Self {
        Self(minutes * 60)
    }
}

impl ModelServerSettings {
    /// Returns the settings a server starts with. A private server answers one request at a
    /// time; a hosted service limits its callers itself.
    #[must_use]
    pub fn for_address(address: &ServerAddress) -> Self {
        let (requests_at_once, first_token) = if address.is_private() {
            (Some(RequestsAtOnce(1)), PRIVATE_FIRST_TOKEN)
        } else {
            (None, HOSTED_FIRST_TOKEN)
        };
        Self {
            requests_at_once,
            order: QueueOrder::ToEnd,
            first_token,
        }
    }
}

impl ModelServer {
    /// Returns a server nobody has changed yet.
    #[must_use]
    pub fn with_defaults(address: ServerAddress) -> Self {
        Self {
            settings: ModelServerSettings::for_address(&address),
            address,
            revision: Revision::MIN,
        }
    }
}
