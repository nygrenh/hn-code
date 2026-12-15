//! The quiet line at the end of a finished turn that sums up the files it changed.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::view::{TurnState, TurnView};
use iced::widget::{Space, column, row};
use iced::{Element, Fill};

use crate::app::Message;
use crate::icons::Icon;
use crate::theme::Type;
use crate::ui::{Ctx, Spacing, ToolResult, ToolRow};

use super::entries::TranscriptCtx;
use super::keys::{RowId, RowKey};

/// `Changed N files +x -y`, opening onto the files; `None` when the turn changed nothing.
pub(super) fn view<'a>(cx: TranscriptCtx<'a>, turn: &'a TurnView) -> Option<Element<'a, Message>> {
    let TurnState::Finished(finish) = &turn.state else {
        return None;
    };
    let changes = finish.changes.as_deref().filter(|c| c.files_total > 0)?;
    let l = cx.look;
    let key = RowKey {
        session: cx.session,
        row: RowId::Changes(turn.id),
    };
    let (verb, subject) = client_present::turn_changes(changes.files_total);
    let files = changes.files.iter().map(|file| {
        ToolRow::new(
            Icon::File,
            client_present::file_change_verb(file.change),
            file.path.clone(),
        )
        .result(ToolResult::Changes {
            added: file.insertions as usize,
            removed: file.deletions as usize,
        })
        .view(l)
    });
    let mut list = column(files).spacing(l.space(Spacing::Xxs)).width(Fill);
    if let Some(more) = client_present::more_changed_files(changes.files.len(), changes.files_total)
    {
        list = list.push(l.label(more, Type::Small, l.pal.muted));
    }
    Some(
        ToolRow::new(Icon::Pencil, verb, subject)
            .result(ToolResult::Changes {
                added: changes.insertions as usize,
                removed: changes.deletions as usize,
            })
            .disclosure(cx.toggled.contains(&key), Message::ToggleRow(key))
            .body(row![Space::new().width(l.space(Spacing::Xl)), list].width(Fill))
            .view(l),
    )
}
