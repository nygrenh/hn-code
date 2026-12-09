//! The open item's detail under its row: the editor, its attempts and retries.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use client_state::re_exports::ItemId;
use client_state::view::AttemptView;
use iced::widget::{Space, column, row, text_editor};
use iced::{Center, Element, Fill};

use crate::app::Message;
use crate::ui::Look;

use super::edit::EDITOR_ID;
use super::view::text_btn;
use super::{Editing, QueueMsg};

fn msg(m: QueueMsg) -> Message {
    Message::Queue(m)
}

/// One attempt: number, start, finish and state.
pub(crate) fn attempt_line(a: &AttemptView) -> String {
    let finished = a
        .finished_at
        .map_or_else(|| "running".to_owned(), |at| format!("finished {at}"));
    format!(
        "Attempt {} · started {} · {finished} · {}",
        a.attempt,
        a.started_at,
        client_present::attempt_state(a.state).headline(client_present::Case::Lower)
    )
}

/// The retries of an item, by short id; `None` without any.
pub(crate) fn linked_line(linked: &[ItemId]) -> Option<String> {
    if linked.is_empty() {
        return None;
    }
    let ids: Vec<String> = linked
        .iter()
        .map(|id| id.to_string().chars().take(8).collect())
        .collect();
    Some(format!("Retried as {}", ids.join(", ")))
}

/// The editor with its hint, actions and the read's attempts and retries.
pub(super) fn editor<'a>(l: Look, editing: &'a Editing) -> Element<'a, Message> {
    let p = l.pal;
    let mut input = text_editor(&editing.content).id(EDITOR_ID);
    if editing.ready() {
        input = input.on_action(|a| msg(QueueMsg::EditAction(a)));
    }
    let input = input
        .size(l.ui(13.0))
        .padding([6, 6])
        .min_height(60)
        .max_height(200)
        .style(crate::theme::editor(p));
    let (hint, color) = if let Some(why) = &editing.issue {
        (why.text(), p.red)
    } else if editing.saving.is_some() {
        ("Waiting for the update to finish…".into(), p.faint)
    } else if editing.ready() {
        ("Saving replaces the whole queued message.".into(), p.faint)
    } else {
        ("Loading the whole message…".into(), p.faint)
    };
    let save = editing.ready().then(|| msg(QueueMsg::SaveEdit));
    let mut out = column![
        input,
        row![
            l.label(hint, 11.0, color),
            Space::new().width(Fill),
            text_btn(l, "Discard", p.muted, Some(msg(QueueMsg::DiscardEdit))),
            text_btn(l, "Save", p.text, save),
        ]
        .spacing(6)
        .align_y(Center),
    ]
    .spacing(6)
    .padding([0, 8]);
    for attempt in &editing.attempts {
        out = out.push(l.mono(attempt_line(attempt), 11.0, p.muted));
    }
    if let Some(linked) = linked_line(&editing.linked) {
        out = out.push(l.label(linked, 11.0, p.muted));
    }
    out.into()
}
