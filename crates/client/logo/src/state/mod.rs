//! What the host observes. Each fact has its own type.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::question::Pending;

/// The connection the focused session depends on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Link {
    /// Connected.
    #[default]
    Up,
    /// Not connected.
    Down,
}

/// Whether edits and commands run without asking.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Trust {
    /// They ask first.
    #[default]
    Ask,
    /// Both run without asking: root mode.
    Root,
}

/// The focused session's mode.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Mode {
    /// Does the work.
    #[default]
    Agent,
    /// Plans first.
    Plan,
    /// Only answers.
    ReadOnly,
}

/// Whether a failed turn has not been looked at.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Failure {
    /// Nothing to report.
    #[default]
    Clear,
    /// A turn failed out of sight.
    Unseen,
}

/// Whether any session is working.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum Activity {
    /// Nothing runs.
    #[default]
    Idle,
    /// Something runs.
    Working,
}

/// Tells sessions apart; the host picks the value.
#[derive(Clone, Copy, Debug, Default, Eq, Ord, PartialEq, PartialOrd)]
pub struct SessionKey(pub u128);

/// Everything the logo can show, as the host knows it.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct State {
    /// The session the sign and flags belong to.
    pub session: SessionKey,
    /// Connection.
    pub link: Link,
    /// Permissions of the focused session.
    pub trust: Trust,
    /// Mode of the focused session.
    pub mode: Mode,
    /// The oldest approval waiting anywhere.
    pub pending: Option<Pending>,
    /// Unseen failures anywhere.
    pub failure: Failure,
    /// Work anywhere.
    pub activity: Activity,
}
