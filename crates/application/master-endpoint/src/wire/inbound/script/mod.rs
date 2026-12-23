//! Script page cursors; the store checks their ownership and bounds again.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use event_records::EventSeq;
use protocol::{ChildCursorW, ScriptCursorW, WireError};
use session::{ChildCursor, ScriptCursor};

use super::check;

pub(crate) const fn child_cursor(cursor: ChildCursorW) -> ChildCursor {
    ChildCursor {
        session_id: cursor.session_id,
        parent: cursor.parent,
        high_water: cursor.high_water,
        next_ordinal: cursor.next_ordinal,
    }
}

pub(crate) fn script_cursor(cursor: ScriptCursorW) -> Result<ScriptCursor, WireError> {
    Ok(ScriptCursor {
        session_id: cursor.session_id,
        turn: cursor.turn,
        high_water: check("cursor", EventSeq::new(cursor.high_water))?,
        after: cursor
            .after
            .map(|after| check("cursor", EventSeq::new(after)))
            .transpose()?,
    })
}

/// The `before` bound of an approval page.
pub(crate) fn approval_before(before: Option<u64>) -> Result<Option<EventSeq>, WireError> {
    before
        .map(|before| check("before", EventSeq::new(before)))
        .transpose()
}
