//! The open item's detail under its row: the editor, its attempts and retries.
#![expect(unused_imports, reason = "convention prelude import")]
use crate::prelude::*;

use crate::theme::Type;

use crate::ui::Spacing;

use client_state::re_exports::ItemId;
use client_state::view::AttemptView;
use iced::Element;
use iced::widget::column;

use crate::app::Message;
use crate::ui::{
    Action, ActionBar, ActionKind, ActionState, Ctx, Editor, EditorHeight, EditorState, Line,
    Submit,
};

use super::edit::EDITOR_ID;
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
pub(super) fn editor<'a>(l: Ctx, editing: &'a Editing) -> Element<'a, Message> {
    let p = l.pal;
    let (hint, state, save) = if let Some(why) = &editing.issue {
        let detail = why.text();
        let reason = client_present::Wording::label("The message cannot be edited")
            .with_detail(detail.clone());
        (
            detail,
            EditorState::Disabled(reason.clone()),
            ActionState::Disabled(reason),
        )
    } else if editing.saving.is_some() {
        let reason = client_present::Wording::label("Waiting for the update to finish");
        (
            reason.headline.to_string(),
            EditorState::Disabled(reason),
            ActionState::Pending,
        )
    } else if editing.ready() {
        (
            if editing.empty {
                "The message is empty".into()
            } else {
                "Saving replaces the whole queued message.".into()
            },
            EditorState::Editable(Box::new(|action| msg(QueueMsg::EditAction(action)))),
            ActionState::Enabled(msg(QueueMsg::SaveEdit)),
        )
    } else {
        let reason = client_present::Wording::label("Loading the whole message");
        (
            reason.headline.to_string(),
            EditorState::Disabled(reason.clone()),
            ActionState::Disabled(reason),
        )
    };
    let input = Editor::new(l, &editing.content, state)
        .id(EDITOR_ID)
        .height(EditorHeight::Panel)
        .submit(Submit::CtrlEnter, msg(QueueMsg::SaveEdit));
    let mut out = column![
        input,
        ActionBar::new(
            l,
            Line::new(l, hint),
            [
                Action::new("Save", ActionKind::Primary, save),
                Action::new(
                    "Discard",
                    ActionKind::Secondary,
                    ActionState::Enabled(msg(QueueMsg::DiscardEdit))
                ),
            ]
        ),
    ]
    .spacing(l.space(Spacing::Sm));
    for attempt in &editing.attempts {
        out = out.push(l.mono(attempt_line(attempt), Type::Caption, p.muted));
    }
    if let Some(linked) = linked_line(&editing.linked) {
        out = out.push(l.label(linked, Type::Caption, p.muted));
    }
    out.into()
}
