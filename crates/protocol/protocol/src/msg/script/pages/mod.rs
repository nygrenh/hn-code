use crate::prelude::*;

use super::{ScriptCallW, ToolOriginW};
use crate::types::WireEventHash;
use crate::validate::{BoundReason, bound, list, range};
use id_base::{SessionId, ToolCallId, TurnId};
use serde::{Deserialize, Serialize};

/// Largest requested encoded page size.
pub const MAX_SCRIPT_PAGE_BYTES: u32 = crate::MAX_BODY as u32;

/// Keyset continuation for a parent's admitted children.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildCursorW {
    pub session_id: SessionId,
    pub parent: ToolCallId,
    pub high_water: u32,
    pub next_ordinal: u32,
}

/// Keyset continuation for a turn's model-origin scripts.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptCursorW {
    pub session_id: SessionId,
    pub turn: TurnId,
    pub high_water: u64,
    pub after: Option<u64>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadChildren {
    pub session_id: SessionId,
    pub parent: ToolCallId,
    pub cursor: Option<ChildCursorW>,
    pub byte_limit: u32,
}

impl Validate for ReadChildren {
    fn validate(&self) -> Result<(), Error> {
        range("byte_limit", self.byte_limit, 1, MAX_SCRIPT_PAGE_BYTES)?;
        if self.cursor.is_some_and(|cursor| {
            cursor.session_id != self.session_id
                || cursor.parent != self.parent
                || cursor.next_ordinal > cursor.high_water
        }) {
            return Err(bound("cursor", BoundReason::Malformed));
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadScripts {
    pub session_id: SessionId,
    pub turn: TurnId,
    pub cursor: Option<ScriptCursorW>,
    pub byte_limit: u32,
}

impl Validate for ReadScripts {
    fn validate(&self) -> Result<(), Error> {
        range("byte_limit", self.byte_limit, 1, MAX_SCRIPT_PAGE_BYTES)?;
        if self.cursor.is_some_and(|cursor| {
            cursor.session_id != self.session_id
                || cursor.turn != self.turn
                || cursor.high_water == 0
                || cursor
                    .after
                    .is_some_and(|after| after == 0 || after > cursor.high_water)
        }) {
            return Err(bound("cursor", BoundReason::Malformed));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildrenPage {
    pub head_seq: u64,
    pub head_hash: WireEventHash,
    pub total: u32,
    pub rows: Vec<ScriptCallW>,
    pub next: Option<ChildCursorW>,
}

impl Validate for ChildrenPage {
    fn validate(&self) -> Result<(), Error> {
        list("rows", &self.rows, 0, self.total as usize)?;
        let mut previous: Option<(ToolCallId, u32)> = None;
        for row in &self.rows {
            let ToolOriginW::Script {
                parent, ordinal, ..
            } = row.origin
            else {
                return Err(bound("page", BoundReason::Malformed));
            };
            if ordinal >= self.total
                || row.requested_seq > self.head_seq
                || previous.is_some_and(|(prior_parent, prior)| {
                    prior_parent != parent || prior.checked_add(1) != Some(ordinal)
                })
            {
                return Err(bound("page", BoundReason::Malformed));
            }
            previous = Some((parent, ordinal));
        }
        if self.head_seq == 0
            || self.next.is_some_and(|cursor| {
                cursor.next_ordinal >= cursor.high_water
                    || cursor.high_water != self.total
                    || previous.is_none_or(|(parent, ordinal)| {
                        parent != cursor.parent
                            || ordinal.checked_add(1) != Some(cursor.next_ordinal)
                    })
            })
        {
            return Err(bound("page", BoundReason::Malformed));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScriptsPage {
    pub head_seq: u64,
    pub head_hash: WireEventHash,
    pub total: u32,
    pub rows: Vec<ScriptCallW>,
    pub next: Option<ScriptCursorW>,
}

impl Validate for ScriptsPage {
    fn validate(&self) -> Result<(), Error> {
        list("rows", &self.rows, 0, self.total as usize)?;
        let mut previous: Option<(TurnId, u64)> = None;
        for row in &self.rows {
            if !matches!(row.origin, ToolOriginW::Model { .. })
                || row.tool != "run_script"
                || row.requested_seq > self.head_seq
                || previous.is_some_and(|(turn, sequence)| {
                    row.turn_id != turn || row.requested_seq <= sequence
                })
            {
                return Err(bound("page", BoundReason::Malformed));
            }
            previous = Some((row.turn_id, row.requested_seq));
        }
        if self.head_seq == 0
            || self.next.is_some_and(|cursor| {
                cursor.high_water > self.head_seq
                    || previous.is_none_or(|(turn, sequence)| {
                        cursor.turn != turn
                            || cursor.after != Some(sequence)
                            || sequence >= cursor.high_water
                    })
            })
        {
            return Err(bound("page", BoundReason::Malformed));
        }
        Ok(())
    }
}
