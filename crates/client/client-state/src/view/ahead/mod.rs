//! What the master reported beyond the verified head while replay catches up.
use crate::prelude::*;

use id_base::{ApprovalId, ToolCallId, TurnId};
use time_base::Timestamp;

use super::codes::ToolEffect;
use super::script::ScriptRowView;

/// Unverified facts read from the master. Only for showing what waits: nothing here
/// offers a scope, and it is gone once the verified head reaches `tag`.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AheadView {
    /// The head these facts are superseded at.
    pub tag: u64,
    /// Waiting approvals requested past the verified head, oldest first.
    pub approvals: Vec<AheadApproval>,
    /// Whether more approvals wait than one listing holds.
    pub more: bool,
    /// The running script, when replay has not reached it.
    pub script: Option<Box<ScriptRowView>>,
    /// Its open calls past the verified head, by ordinal; waiting ones are among them.
    pub children: Vec<ScriptRowView>,
    /// Open calls the master counted but did not list.
    pub children_omitted: usize,
}

impl AheadView {
    /// The open calls that do not wait for an approval listed here.
    pub fn running(&self) -> impl Iterator<Item = &ScriptRowView> {
        let asked: std::collections::HashSet<_> =
            self.approvals.iter().map(|row| row.call).collect();
        self.children
            .iter()
            .filter(move |row| !asked.contains(&row.call_id))
    }

    /// How many open calls do not wait for an approval listed here.
    pub fn running_total(&self) -> usize {
        let listed: std::collections::HashSet<_> =
            self.children.iter().map(|row| row.call_id).collect();
        let unlisted = self.approvals.iter();
        let unlisted = unlisted.filter(|row| !listed.contains(&row.call)).count();
        self.running()
            .count()
            .saturating_add(self.children_omitted.saturating_sub(unlisted))
    }
}

/// An approval replay has not reached. It can be refused; allowing it needs the verified record.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AheadApproval {
    /// The approval.
    pub id: ApprovalId,
    /// Its turn.
    pub turn: TurnId,
    /// The open call it asks about.
    pub call: ToolCallId,
    /// Tool name.
    pub tool: String,
    /// Declared effects.
    pub effects: Vec<ToolEffect>,
    /// Argument preview.
    pub args_preview: String,
    /// Sequence of the request.
    pub requested_seq: u64,
    /// When it was requested.
    pub requested_at: Timestamp,
}
