//! Wording and preview fallbacks for queued actions.
use crate::prelude::*;

use client_state::view::{Delivery, ItemKind, LaneKind, OutboxState, QueueEntry};

/// The action represented by a work item.
pub const fn item_kind(kind: ItemKind) -> Wording {
    Wording::label(match kind {
        ItemKind::Turn => "Message",
        ItemKind::Regenerate => "Regenerate response",
        ItemKind::EditAndResend => "Edit and resend message",
        ItemKind::SetPolicy => "Change session settings",
        ItemKind::SetActiveBranch => "Switch conversation path",
        ItemKind::Execute => "Run command",
        ItemKind::Commit => "Commit",
        ItemKind::Apply => "Apply changes",
        ItemKind::GenerateTitle => "Generate title",
        ItemKind::Stop => "Stop work",
        ItemKind::SetTitle => "Rename session",
        ItemKind::Unknown(_) => "Queued action",
    })
}

/// The heading for a group of queue items.
pub const fn lane_kind(kind: LaneKind) -> Wording {
    Wording::label(match kind {
        LaneKind::Control => "Session changes",
        LaneKind::Turn => "Messages",
        LaneKind::Workspace => "Workspace actions",
        LaneKind::Background => "Background work",
        LaneKind::Subagent => "Assistant tasks",
        LaneKind::Unknown(_) => "Other actions",
    })
}

/// When a queued message should be delivered.
pub const fn delivery(delivery: Delivery) -> Wording {
    Wording::label(match delivery {
        Delivery::NextTurn => "After the current response",
        Delivery::Steer => "During the current response",
    })
}

/// Whether the master has confirmed a local change.
pub const fn outbox_state(state: OutboxState) -> Wording {
    Wording::label(match state {
        OutboxState::Pending => "Waiting to send",
        OutboxState::Sent => "Sending",
        OutboxState::Uncertain => "Waiting for confirmation",
        OutboxState::Conflict => "Conflicts with a newer change",
    })
}

/// A one-line preview, falling back to the action name for empty previews.
pub fn queue_row_text(entry: &QueueEntry) -> String {
    let (preview, kind) = match entry {
        QueueEntry::Item(row) => (row.item.preview.as_str(), Some(row.item.kind)),
        QueueEntry::Provisional(row) => (row.preview.as_str(), row.kind),
    };
    queue_preview(preview, kind)
}

/// Normalizes a short queue preview, with the action as a fallback.
pub fn queue_preview(preview: &str, kind: Option<ItemKind>) -> String {
    let preview = preview.split_whitespace().collect::<Vec<_>>().join(" ");
    if preview.is_empty() {
        kind.map_or_else(
            || String::from("Queued action"),
            |kind| item_kind(kind).headline.into_owned(),
        )
    } else {
        preview
    }
}
