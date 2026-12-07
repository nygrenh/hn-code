//! What the history keys act on: the newest fork of the active branch and the
//! last turn.
#![expect(
    unused_imports,
    reason = "convention prelude import; this module uses no prelude item"
)]
use crate::prelude::*;

use client_state::re_exports::TurnId;
use client_state::view::{ContentView, MessageOrigin, SessionView, TranscriptEntry, TurnState};

/// The leaf to make active when the newest fork on the active path moves to
/// its earlier (`later == false`) or later sibling; `None` at either end or
/// without a fork.
pub(crate) fn branch_target(view: &SessionView, later: bool) -> Option<TurnId> {
    let fork = view.active_path.iter().rev().find_map(|turn| {
        view.branch_position(*turn)
            .filter(|position| position.count > 1)
            .map(|position| (*turn, position))
    })?;
    let (turn, position) = fork;
    let index = if later {
        position
            .index
            .checked_add(1)
            .filter(|next| *next < position.count)?
    } else {
        position.index.checked_sub(1)?
    };
    let sibling = view.siblings(turn).get(index).map(|sibling| sibling.id)?;
    view.newest_leaf_from(sibling)
}

/// The last turn of the active branch, once it finished.
pub(crate) fn regenerate_target(view: &SessionView) -> Option<TurnId> {
    view.active_turns()
        .last()
        .filter(|turn| matches!(turn.state, TurnState::Finished(_)))
        .map(|turn| turn.id)
}

/// The last turn of the active branch and its opening message, for
/// edit-and-resend. A message stored as a blob offers its preview.
pub(crate) fn last_message(view: &SessionView) -> Option<(TurnId, String)> {
    let turn = view.active_turns().last()?;
    let text = turn.entries.iter().find_map(|entry| match entry {
        TranscriptEntry::User(message) if message.origin == MessageOrigin::TurnStart => {
            Some(match &message.content {
                ContentView::Inline(text) => text.clone(),
                ContentView::Blob { preview, .. } => preview.clone(),
            })
        }
        TranscriptEntry::User(_) | TranscriptEntry::Block(_) | TranscriptEntry::Tool(_) => None,
    })?;
    Some((turn.id, text))
}
