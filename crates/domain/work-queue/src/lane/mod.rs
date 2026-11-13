//! Lanes: the ordered, single-concurrency tracks of a session's work.
use crate::prelude::*;

use std::fmt;

use crate::text::invalid_value;

text_enum!(
    /// The lane kinds, in the scheduler's contention priority order.
    LaneKind, "lane_kind" {
        /// Applied on receipt, never queued.
        Control = "control",
        /// User turns and the items ordered with them.
        Turn = "turn",
        /// Reserved child turns; same rules as the turn lane.
        Subagent = "subagent",
        /// Execute, commit and apply.
        Workspace = "workspace",
        /// Jobs that never block turns.
        Background = "background",
    }
);

/// Largest [`LaneKey`] length in bytes.
const MAX_LANE_KEY_BYTES: usize = 64;

/// The key of a dynamic lane: 1 to 64 bytes of `[a-z0-9_-]`.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct LaneKey(String);

impl LaneKey {
    /// Validates a lane key.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] for an empty, oversized or
    /// out-of-alphabet key.
    pub fn new(key: impl Into<String>) -> Result<Self, Error> {
        let key = key.into();
        let alphabet = key
            .bytes()
            .all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'_' | b'-'));
        if alphabet && (1..=MAX_LANE_KEY_BYTES).contains(&key.len()) {
            Ok(Self(key))
        } else {
            Err(invalid_value("lane_key"))
        }
    }

    /// Borrows the key text.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for LaneKey {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for LaneKey {
    type Error = Error;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<&str> for LaneKey {
    type Error = Error;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<LaneKey> for String {
    fn from(value: LaneKey) -> Self {
        value.0
    }
}

impl fmt::Display for LaneKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// One lane. The derived order is the contention priority (S3-1 §2.4 rule 5).
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum Lane {
    /// The control lane.
    Control,
    /// The turn lane.
    Turn,
    /// A reserved subagent lane.
    Subagent(LaneKey),
    /// The workspace lane.
    Workspace,
    /// A background lane.
    Background(LaneKey),
}

impl Lane {
    /// Rebuilds a lane from its stored columns; `key` is empty for keyless lanes.
    ///
    /// # Errors
    ///
    /// Returns [`ErrorKind::InvalidValue`] when the key does not fit the kind.
    pub fn new(kind: LaneKind, key: &str) -> Result<Self, Error> {
        match (kind, key) {
            (LaneKind::Control, "") => Ok(Self::Control),
            (LaneKind::Turn, "") => Ok(Self::Turn),
            (LaneKind::Workspace, "") => Ok(Self::Workspace),
            (LaneKind::Subagent, key) => Ok(Self::Subagent(LaneKey::new(key)?)),
            (LaneKind::Background, key) => Ok(Self::Background(LaneKey::new(key)?)),
            _ => Err(invalid_value("lane_key")),
        }
    }

    /// Returns the lane kind.
    pub fn kind(&self) -> LaneKind {
        match self {
            Self::Control => LaneKind::Control,
            Self::Turn => LaneKind::Turn,
            Self::Subagent(_) => LaneKind::Subagent,
            Self::Workspace => LaneKind::Workspace,
            Self::Background(_) => LaneKind::Background,
        }
    }

    /// Returns the stored key text, empty for keyless lanes.
    pub fn key_str(&self) -> &str {
        match self {
            Self::Subagent(key) | Self::Background(key) => key.as_str(),
            Self::Control | Self::Turn | Self::Workspace => "",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_key_converts_to_and_from_string() {
        let key = LaneKey::try_from("background").expect("valid lane key");
        assert_eq!(key.as_ref(), "background");
        let text: String = key.into();
        assert_eq!(text, "background");
    }
}
