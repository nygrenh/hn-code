//! Semantic payloads of [`ErrorKind`].
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use crate::{Revision, SessionActivity};

/// The catalog entity an error refers to.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CatalogEntity {
    /// The `master_metadata` singleton.
    Master,
    /// A registered project.
    Project,
    /// A session index row.
    Session,
    /// The captured environment of a project.
    Environment,
    /// A paired device.
    Device,
    /// A pairing invite.
    Invite,
    /// Model-profile metadata.
    Profile,
    /// A model server.
    ModelServer,
    /// A catalog tombstone.
    Tombstone,
    /// A master-scope idempotency record.
    Idempotency,
}

/// A catalog resource bound.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CatalogLimit {
    /// Open, unexpired invites.
    Invites,
}

/// A rule that refused a command in the entity's current state.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Precondition {
    /// Work is in progress; archive and delete have different blocking sets.
    SessionBusy(SessionActivity),
    /// The session is archived and refuses work commands.
    SessionArchived,
    /// The project is archived and refuses new sessions and updates.
    ProjectArchived,
    /// The project is not archived, so it cannot be unarchived.
    ProjectOpen {
        /// Its current revision.
        current: Revision,
    },
    /// The project still has this many non-archived sessions.
    ActiveSessions {
        /// Sessions that are not archived.
        count: u32,
    },
    /// The profile is referenced this many times.
    ProfileInUse {
        /// Session defaults plus master default and title selections.
        count: u32,
    },
    /// An environment capture of the project runs.
    CaptureRunning,
    /// Only the local master CLI may revoke the last active device.
    LastDevice,
}
