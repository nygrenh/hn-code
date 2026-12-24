//! The change a waiting `write` would make: its diff, or why there is none.
use crate::prelude::*;

use client_present::{ToolKind, change_missing, change_unreadable, new_text_instead};
use client_state::view::{ContentView, DiffSummaryView, ToolCallView};
use iced::widget::{column, row};
use iced::{Center, Element};

use crate::app::Message;
use crate::conversation::keys::RowKey;
use crate::conversation::tool::PREVIEW_ROWS;
use crate::theme::Type;
use crate::ui::{Action, ActionKind, ActionState, DiffView, Spacing};

use super::super::{ApprovalMsg, Exact, Key};
use super::{CardCx, cut_note, msg};

/// A change on a card.
pub(super) struct Shown<'a> {
    /// The path the diff itself names, once it is read.
    pub(super) path: Option<String>,
    pub(super) body: Element<'a, Message>,
}

/// The diff, or that it is being read; `None` when it cannot be shown.
pub(super) fn view<'a>(
    cx: CardCx<'a>,
    key: Key,
    summary: &DiffSummaryView,
    expand: RowKey,
) -> Option<Shown<'a>> {
    let l = cx.look;
    let p = l.pal;
    let line = |text: String, color| crate::ui::para(l, text, Type::Small, color);
    let exact = match cx.approvals.exact(key) {
        Some(Exact::Ready(exact)) => exact,
        Some(exact) if !exact.awaits_diff() => return None,
        Some(_) | None => {
            let body = column![
                line(client_present::change_headline(summary), p.text),
                line(client_present::reading_change().to_owned(), p.muted),
            ];
            return Some(Shown {
                path: None,
                body: body.spacing(l.space(Spacing::Xxs)).into(),
            });
        }
    };
    let change = exact.proposed.as_ref()?;
    let open = cx.toggled.contains(&expand);
    let mut body =
        column![line(change.headline().to_owned(), p.text)].spacing(l.space(Spacing::Xs));
    if !change.lines().is_empty() {
        let view = DiffView::of_change(change.lines());
        body = body.push(if open {
            view.view(l)
        } else {
            view.limit(PREVIEW_ROWS, Message::ToggleRow(expand)).view(l)
        });
    }
    if let Some(cut) = client_present::change_cut(change).filter(|_| open) {
        body = body.push(cut_note(l, cut, &exact.whole));
    }
    Some(Shown {
        path: Some(exact.subject.clone()),
        body: body.into(),
    })
}

/// Above the new text of a `write` without a diff: why, and another try when reading it failed.
pub(super) fn missing<'a>(
    cx: CardCx<'a>,
    key: Key,
    call: &ToolCallView,
    proposed: bool,
) -> Option<Element<'a, Message>> {
    let l = cx.look;
    let why = if proposed {
        change_unreadable()
    } else {
        change_missing(&call.tool, None)?
    };
    let caption = |text: String| crate::ui::para(l, text, Type::Small, l.pal.amber);
    let empty = match (&call.args, cx.approvals.exact(key)) {
        (ContentView::Inline(_), _) => call.arg_str("content").is_some_and(|text| text.is_empty()),
        (ContentView::Blob { .. }, Some(Exact::Ready(exact))) => exact.whole.is_empty(),
        // Only a preview is below, with its own state and its own way to try again.
        (ContentView::Blob { .. }, _) => return Some(caption(why.to_owned()).into()),
    };
    let write = client_present::tool_kind(&call.tool) == ToolKind::Write;
    let text = caption(new_text_instead(why, write && empty));
    if !proposed {
        return Some(text.into());
    }
    let again = Action::new(
        "Try again",
        ActionKind::Ghost,
        ActionState::Enabled(msg(ApprovalMsg::ReadExact(key))),
    );
    Some(
        row![text, again.view(l)]
            .spacing(l.space(Spacing::Sm))
            .align_y(Center)
            .wrap()
            .into(),
    )
}
