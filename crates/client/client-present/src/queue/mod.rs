//! Wording and preview fallbacks for queued actions.
use crate::prelude::*;

use client_state::view::{Delivery, ItemKind, ItemState, LaneKind, OutboxState, QueueEntry};

/// The action represented by a work item.
pub const fn item_kind(kind: ItemKind) -> Wording {
    Wording::label(match kind {
        ItemKind::Turn => "Message",
        ItemKind::Regenerate => "Regenerate response",
        ItemKind::EditAndResend => "Edit and resend message",
        ItemKind::SetPolicy => "Change session settings",
        ItemKind::SetActiveBranch => "Switch conversation path",
        ItemKind::Summarise => "Summarise conversation",
        ItemKind::SelectContextRoot => "Undo or restore summary",
        ItemKind::Execute => "Run command",
        ItemKind::GenerateTitle => "Generate title",
        ItemKind::Stop => "Stop work",
        ItemKind::SetTitle => "Rename session",
        ItemKind::CarryOutPlan => "Carry out plan",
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

/// The heading for a group of queue items by progress.
pub const fn queue_phase(phase: QueuePhase) -> Wording {
    Wording::label(match phase {
        QueuePhase::Now => "Now",
        QueuePhase::Next => "Next",
        QueuePhase::Done => "Done",
    })
}

/// Where a queue item is in its life: running, waiting or finished.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum QueuePhase {
    /// Being worked on.
    Now,
    /// Waiting, or not yet confirmed by the master.
    Next,
    /// Finished, failed or stopped.
    Done,
}

/// The phase of an item in `state`.
pub const fn item_phase(state: ItemState) -> QueuePhase {
    match state {
        ItemState::Running | ItemState::Stopping => QueuePhase::Now,
        ItemState::Queued => QueuePhase::Next,
        _ => QueuePhase::Done,
    }
}

/// When a queued message should be delivered.
pub const fn delivery(delivery: Delivery) -> Wording {
    Wording::label(match delivery {
        Delivery::NextTurn => "After the current response",
        Delivery::Steer => "During the current response",
    })
}

/// Where a follow-up the master holds stands, under the composer.
pub const fn follow_up_waiting(delivery: Option<Delivery>) -> Wording {
    Wording::label(match delivery {
        Some(Delivery::Steer) => "Will be added during the current response",
        Some(Delivery::NextTurn) | None => "Sends after the current response",
    })
}

/// A follow-up not yet confirmed by the master.
pub const fn follow_up_sending(state: OutboxState) -> Wording {
    Wording::label(match state {
        OutboxState::Pending | OutboxState::Sent => "Sending…",
        OutboxState::Uncertain => "Waiting for confirmation",
        OutboxState::Conflict => "Conflicts with a newer change",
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
