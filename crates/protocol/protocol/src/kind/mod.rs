//! Message kind codes and their registry metadata (S3-2 §3).
#![expect(
    unused_imports,
    reason = "convention prelude import; this module defines `Kind` itself"
)]
use crate::prelude::*;

use std::fmt;

use serde::{Deserialize, Serialize};

pub(crate) mod registry;

/// A u16 message kind. Codes are append-only and never reused; `0x0000` and
/// `0xFFFF` are invalid.
#[derive(Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
pub struct Kind(u16);

impl Kind {
    /// Wraps a raw code.
    pub const fn new(code: u16) -> Self {
        Self(code)
    }

    /// Returns the raw code.
    pub const fn get(self) -> u16 {
        self.0
    }

    /// Registry metadata, or `None` for an unknown or reserved code.
    pub fn info(self) -> Option<&'static KindInfo> {
        registry::KINDS.iter().find(|info| info.kind == self)
    }

    /// Whether a frame of this kind may be sent in `direction`.
    pub fn allows(self, direction: Direction) -> bool {
        self.info()
            .is_some_and(|info| info.direction.allows(direction))
    }
}

impl From<u16> for Kind {
    fn from(code: u16) -> Self {
        Self(code)
    }
}

impl From<Kind> for u16 {
    fn from(kind: Kind) -> Self {
        kind.0
    }
}

impl fmt::Debug for Kind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.info() {
            Some(info) => write!(formatter, "Kind({:#06x} {})", self.0, info.name),
            None => write!(formatter, "Kind({:#06x})", self.0),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.info() {
            Some(info) => formatter.write_str(info.name),
            None => write!(formatter, "unknown ({:#06x})", self.0),
        }
    }
}

/// Which peer sends a frame.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum Direction {
    /// Client to master.
    ClientToServer,
    /// Master to client.
    ServerToClient,
}

/// Which directions a kind is defined for.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KindDirection {
    /// Client to master only.
    ClientToServer,
    /// Master to client only.
    ServerToClient,
    /// Either peer (`Goodbye`).
    Both,
}

impl KindDirection {
    /// Whether `direction` is allowed.
    pub const fn allows(self, direction: Direction) -> bool {
        matches!(
            (self, direction),
            (Self::Both, _)
                | (Self::ClientToServer, Direction::ClientToServer)
                | (Self::ServerToClient, Direction::ServerToClient)
        )
    }
}

/// Writer priority class of a push (S3-2 §5.4).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PushClass {
    /// Cursor-ordered and never dropped silently.
    Durable,
    /// Latest value per key replaces older ones.
    State,
    /// May be dropped under pressure, followed by `DeltaGap`.
    Ephemeral,
    /// Ends or resets a subscription.
    Control,
}

/// What role a kind plays.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KindClass {
    /// `Hello`, `Welcome`, `Reject`: always JSON.
    Bootstrap,
    /// Expects exactly one response kind or `Error` with the same `corr`.
    Request,
    /// Answers one request.
    Response,
    /// One-way frame with no reply (`Goodbye`, `CancelRequest`).
    Notice,
    /// `Error` (0x00FF).
    Error,
    /// Subscription push (`corr = 0`, `sub != 0`).
    Push(PushClass),
}

/// Whether the declared bounds alone keep a body within [`crate::MAX_BODY`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FrameFit {
    /// A maximal instance fits under postcard.
    Bounded,
    /// The sender packs lists or checks the encoded size (S4 R-14).
    Encoded,
}

/// Registry metadata of one kind.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KindInfo {
    /// The code.
    pub kind: Kind,
    /// The catalogue name.
    pub name: &'static str,
    /// Allowed directions.
    pub direction: KindDirection,
    /// Role.
    pub class: KindClass,
    /// The success response of a request, `None` otherwise.
    pub response: Option<Kind>,
    /// Whether bounds alone guarantee frame fit.
    pub fit: FrameFit,
}
