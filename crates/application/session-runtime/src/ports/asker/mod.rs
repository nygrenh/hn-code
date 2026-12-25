//! Who asks for something that all sessions share.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use session::re_exports::SessionId;

/// Agents that share one place in every queue; a session without others is a group of one.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WorkGroup(SessionId);

/// One conversation of a group.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WorkAgent(SessionId);

/// Where work comes from; it decides who goes first.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum WorkOrigin {
    /// A person's own message or command, which goes first.
    Person,
    /// Work for another agent; its group waits in line.
    Agent,
    /// Nobody waits for it, as for a title; it goes last, but not never.
    Nobody,
}

/// Who asks, and for whom.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct Asker {
    /// Whose place in line it uses.
    pub group: WorkGroup,
    /// The conversation that works.
    pub agent: WorkAgent,
    /// Where the work comes from.
    pub origin: WorkOrigin,
}

impl Asker {
    /// A session that is its own group.
    #[must_use]
    pub fn of_session(session: SessionId, origin: WorkOrigin) -> Self {
        Self {
            group: session.into(),
            agent: session.into(),
            origin,
        }
    }
}

impl From<SessionId> for WorkGroup {
    fn from(session: SessionId) -> Self {
        Self(session)
    }
}

impl From<SessionId> for WorkAgent {
    fn from(session: SessionId) -> Self {
        Self(session)
    }
}
