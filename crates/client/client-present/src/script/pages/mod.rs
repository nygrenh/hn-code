//! Which part of a script's calls is on screen, and when its page is read again.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use std::ops::Range;
use std::time::{Duration, Instant};

use client_state::re_exports::{SessionId, ToolCallId};
use client_state::view::{
    ChildCursor, ChildSummaryView, Fetch, IntentReply, Q, ReadRequest, Remote, ScriptPageView,
    ToolCallState, ToolCallView,
};

/// The largest page there is; a single long call may need it.
const PAGE_BYTES: u32 = client_state::view::MAX_SCRIPT_PAGE_BYTES;
/// The shortest time between two reads of a running script's page.
const REFRESH: Duration = Duration::from_secs(1);

/// The window over one script's calls; it holds cursors, never rows.
#[derive(Clone, Debug)]
pub struct ScriptPages {
    session: Q<SessionId>,
    script: ToolCallId,
    /// Rows on screen at once.
    window: usize,
    /// Cursors of the pages passed, then of this one.
    cursors: Vec<Option<ChildCursor>>,
    offset: usize,
    read: Option<Read>,
}

/// What the last read covered.
#[derive(Clone, Copy, Debug)]
struct Read {
    at: Instant,
    seen: (u32, u32),
}

const fn seen(summary: &ChildSummaryView) -> (u32, u32) {
    (summary.admitted, summary.completed)
}

impl ScriptPages {
    /// The first calls of `script`, `window` rows at a time.
    pub fn new(session: Q<SessionId>, script: ToolCallId, window: usize) -> Self {
        Self {
            session,
            script,
            window: window.max(1),
            cursors: vec![None],
            offset: 0,
            read: None,
        }
    }

    /// The script whose calls these are.
    pub const fn script(&self) -> ToolCallId {
        self.script
    }

    /// The read that answers with the current page.
    pub fn request(&self) -> ReadRequest {
        ReadRequest::ReadChildren {
            session: self.session,
            parent: self.script,
            cursor: self.cursors.last().copied().flatten(),
            byte_limit: PAGE_BYTES,
        }
    }

    /// The rows on screen among the page's `rows`.
    pub fn rows(&self, rows: usize) -> Range<usize> {
        let start = self.offset.min(rows);
        start..rows.min(start.saturating_add(self.window))
    }

    /// Whether nothing comes before the rows on screen.
    pub fn first(&self) -> bool {
        self.offset == 0 && self.cursors.len() == 1
    }

    /// Whether nothing follows the rows on screen.
    pub fn last(&self, page: &ScriptPageView<ChildCursor>) -> bool {
        page.next.is_none() && self.rows(page.rows.len()).end == page.rows.len()
    }

    /// Moves to the rows after those on screen.
    pub fn forward(&mut self, page: &ScriptPageView<ChildCursor>) {
        let end = self.rows(page.rows.len()).end;
        if end < page.rows.len() {
            self.offset = end;
        } else if let Some(next) = page.next {
            self.cursors.push(Some(next));
            self.offset = 0;
            self.read = None;
        }
    }

    /// Moves to the rows before those on screen, or to the start of the page before.
    pub fn back(&mut self) {
        if self.offset > 0 {
            self.offset = self.offset.saturating_sub(self.window);
        } else if self.cursors.len() > 1 {
            self.cursors.pop();
            self.read = None;
        }
    }

    /// Reads the page again, for example after a failure.
    pub const fn retry(&mut self) {
        self.read = None;
    }

    /// The read to send now for `call`, given what is held; it counts as sent.
    pub fn due(
        &mut self,
        call: &ToolCallView,
        held: &Remote<std::sync::Arc<IntentReply>>,
        now: Instant,
    ) -> Option<ReadRequest> {
        let done = matches!(call.state, ToolCallState::Completed(_));
        let seen = seen(&call.child_summary);
        let waited = |read: &Read| now.saturating_duration_since(read.at) >= REFRESH;
        let stale = self
            .read
            .as_ref()
            .is_none_or(|read| read.seen != seen && (done || waited(read)));
        // An evicted page is read again; a failed one waits for the user.
        let gone = held.value.is_none()
            && matches!(held.fetch, Fetch::Idle)
            && self.read.as_ref().is_some_and(waited);
        if matches!(held.fetch, Fetch::InFlight) || !(stale || gone) {
            return None;
        }
        self.read = Some(Read { at: now, seen });
        Some(self.request())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use client_state::re_exports::{EventHash, MasterId};

    fn page(rows: usize, next: Option<u32>) -> ScriptPageView<ChildCursor> {
        // Rows are counted, never read, so clones of one do.
        let row = client_state::view::ScriptRowView {
            call_id: ToolCallId::from_bytes([1; 16]),
            turn_id: client_state::re_exports::TurnId::from_bytes([2; 16]),
            round: 1,
            origin: client_state::re_exports::ToolOrigin::Script {
                parent: ToolCallId::from_bytes([3; 16]),
                ordinal: 0,
                line_hint: None,
            },
            tool: String::new(),
            subject: client_state::re_exports::ToolSubject::Refusal,
            args_digest: client_state::re_exports::BlobDigest::of(b""),
            args_size: 0,
            args_preview: String::new(),
            args: None,
            started: true,
            status: None,
            exit_code: None,
            duration_ms: None,
            partial_effects: client_state::view::Effects::None,
            capture: None,
            output: None,
            diff: None,
            summary: None,
            child_digest: None,
            requested_seq: 1,
        };
        ScriptPageView {
            head_seq: 1,
            head_hash: EventHash::from_bytes([0; 32]),
            total: 9,
            rows: vec![row; rows],
            next: next.map(|next_ordinal| ChildCursor {
                high_water: 9,
                next_ordinal,
            }),
        }
    }

    #[test]
    fn the_window_walks_rows_then_pages_and_back() {
        let master = MasterId::from_static_pub(&[7; 32]);
        let session = Q::new(master, SessionId::from_bytes([4; 16]));
        let mut pages = ScriptPages::new(session, ToolCallId::from_bytes([3; 16]), 2);
        let (first, second) = (page(3, Some(3)), page(1, None));
        assert!(pages.first() && !pages.last(&first));
        assert_eq!(pages.rows(3), 0..2);
        pages.forward(&first);
        assert_eq!(pages.rows(3), 2..3);
        let start = pages.request();
        pages.forward(&first);
        assert_ne!(pages.request(), start);
        assert!(pages.last(&second) && !pages.first());
        pages.forward(&second);
        assert_eq!(pages.rows(1), 0..1);
        pages.back();
        assert_eq!(pages.request(), start);
        assert!(pages.first());
        pages.back();
        assert!(pages.first());
    }
}
